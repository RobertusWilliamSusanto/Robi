use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    CurrentSessionChangedEventArgs, GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus, MediaPropertiesChangedEventArgs,
    PlaybackInfoChangedEventArgs, TimelinePropertiesChangedEventArgs,
};

use super::guards::ComGuard;
use crate::modules::{UiNotifier, WorkerEvent, WorkerEventQueue};

const EPOCH_DIFF_100NS: i64 = 116_444_736_000_000_000;
const MAX_INTERPOLATION_WINDOW_MS: u64 = 3_600_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaPlaybackStatus {
    Playing,
    Paused,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaSnapshot {
    pub title: String,
    pub artist: String,
    pub duration_ms: u64,
    pub status: MediaPlaybackStatus,
    pub position_ms: u64,
    pub last_updated_unix_ms: Option<u64>,
}

/// Converts WinRT `DateTime.universal_time` (100ns ticks since 1601-01-01) to Unix ms.
pub fn filetime_100ns_to_unix_ms(universal_time: i64) -> Option<u64> {
    if universal_time <= EPOCH_DIFF_100NS {
        return None;
    }
    Some(((universal_time - EPOCH_DIFF_100NS) / 10_000) as u64)
}

pub fn timespan_100ns_to_ms(duration: i64) -> u64 {
    if duration > 0 {
        (duration / 10_000) as u64
    } else {
        0
    }
}

/// Anchors a reported SMTC position to `now_unix_ms` when actively playing.
pub fn anchor_position_ms(
    position_ms: u64,
    last_updated_unix_ms: Option<u64>,
    now_unix_ms: u64,
    duration_ms: u64,
    is_playing: bool,
) -> u64 {
    let mut pos = position_ms;
    if is_playing {
        if let Some(ts) = last_updated_unix_ms {
            if now_unix_ms >= ts && (now_unix_ms - ts) < MAX_INTERPOLATION_WINDOW_MS {
                pos = pos.saturating_add(now_unix_ms - ts);
            }
        }
    }
    if duration_ms > 0 {
        pos.min(duration_ms)
    } else {
        pos
    }
}

enum SmtcCmd {
    SessionChanged,
    Refresh,
}

/// RAII guard that removes `CurrentSessionChanged` handler on drop.
struct ManagerSessionGuard {
    manager: GlobalSystemMediaTransportControlsSessionManager,
    token: i64,
}

impl Drop for ManagerSessionGuard {
    fn drop(&mut self) {
        let _ = self.manager.RemoveCurrentSessionChanged(self.token);
    }
}

/// RAII guard that removes per-session SMTC event handlers on drop.
struct SessionEventsGuard {
    session: GlobalSystemMediaTransportControlsSession,
    media_token: Option<i64>,
    playback_token: Option<i64>,
    timeline_token: Option<i64>,
}

impl Drop for SessionEventsGuard {
    fn drop(&mut self) {
        if let Some(t) = self.media_token.take() {
            let _ = self.session.RemoveMediaPropertiesChanged(t);
        }
        if let Some(t) = self.playback_token.take() {
            let _ = self.session.RemovePlaybackInfoChanged(t);
        }
        if let Some(t) = self.timeline_token.take() {
            let _ = self.session.RemoveTimelinePropertiesChanged(t);
        }
    }
}

/// Owns the isolated SMTC COM MTA worker thread.
/// Dropping signals shutdown immediately and unsubscribes all WinRT handlers.
pub struct SmtcWorkerHandle {
    stop: Arc<AtomicBool>,
    wake_tx: Option<Sender<SmtcCmd>>,
}

impl Drop for SmtcWorkerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.wake_tx = None;
    }
}

pub fn spawn_smtc_worker(
    generation: u64,
    notifier: UiNotifier,
    queue: WorkerEventQueue,
) -> SmtcWorkerHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_worker = Arc::clone(&stop);
    let (wake_tx, wake_rx) = mpsc::channel::<SmtcCmd>();
    let cb_tx = wake_tx.clone();

    thread::spawn(move || {
        smtc_worker_loop(generation, notifier, queue, stop_worker, cb_tx, wake_rx);
    });

    SmtcWorkerHandle {
        stop,
        wake_tx: Some(wake_tx),
    }
}

fn emit_media(
    queue: &WorkerEventQueue,
    notifier: UiNotifier,
    generation: u64,
    snapshot: Option<MediaSnapshot>,
) {
    queue.push(WorkerEvent::MediaUpdate {
        generation,
        snapshot,
    });
    notifier.notify_worker_event();
}

fn read_session_snapshot(session: &GlobalSystemMediaTransportControlsSession) -> MediaSnapshot {
    let (title, artist) = session
        .TryGetMediaPropertiesAsync()
        .and_then(|op| op.join())
        .map(|props| {
            let t = props
                .Title()
                .map(|h| h.to_string_lossy().trim().to_string())
                .unwrap_or_default();
            let a = props
                .Artist()
                .map(|h| h.to_string_lossy().trim().to_string())
                .unwrap_or_default();
            (t, a)
        })
        .unwrap_or_default();

    let status = session
        .GetPlaybackInfo()
        .and_then(|info| info.PlaybackStatus())
        .map(|s| match s {
            GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing => {
                MediaPlaybackStatus::Playing
            }
            GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused => {
                MediaPlaybackStatus::Paused
            }
            _ => MediaPlaybackStatus::Stopped,
        })
        .unwrap_or(MediaPlaybackStatus::Stopped);

    let (position_ms, duration_ms, last_updated_unix_ms) = session
        .GetTimelineProperties()
        .map(|tl| {
            let pos = tl
                .Position()
                .map(|ts| timespan_100ns_to_ms(ts.duration))
                .unwrap_or(0);
            let dur = tl
                .EndTime()
                .map(|ts| timespan_100ns_to_ms(ts.duration))
                .unwrap_or(0);
            let updated = tl
                .LastUpdatedTime()
                .ok()
                .and_then(|dt| filetime_100ns_to_unix_ms(dt.universal_time));
            (pos, dur, updated)
        })
        .unwrap_or((0, 0, None));

    MediaSnapshot {
        title,
        artist,
        duration_ms,
        status,
        position_ms,
        last_updated_unix_ms,
    }
}

fn attach_current_session(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
    generation: u64,
    notifier: UiNotifier,
    queue: &WorkerEventQueue,
    cb_tx: &Sender<SmtcCmd>,
) -> Option<SessionEventsGuard> {
    let Ok(session) = manager.GetCurrentSession() else {
        emit_media(queue, notifier, generation, None);
        return None;
    };

    let tx_media = cb_tx.clone();
    let media_handler = TypedEventHandler::<
        GlobalSystemMediaTransportControlsSession,
        MediaPropertiesChangedEventArgs,
    >::new(move |_, _| {
        let _ = tx_media.send(SmtcCmd::Refresh);
        Ok(())
    });
    let media_token = session.MediaPropertiesChanged(&media_handler).ok();

    let tx_play = cb_tx.clone();
    let playback_handler = TypedEventHandler::<
        GlobalSystemMediaTransportControlsSession,
        PlaybackInfoChangedEventArgs,
    >::new(move |_, _| {
        let _ = tx_play.send(SmtcCmd::Refresh);
        Ok(())
    });
    let playback_token = session.PlaybackInfoChanged(&playback_handler).ok();

    let tx_time = cb_tx.clone();
    let timeline_handler = TypedEventHandler::<
        GlobalSystemMediaTransportControlsSession,
        TimelinePropertiesChangedEventArgs,
    >::new(move |_, _| {
        let _ = tx_time.send(SmtcCmd::Refresh);
        Ok(())
    });
    let timeline_token = session.TimelinePropertiesChanged(&timeline_handler).ok();

    let snap = read_session_snapshot(&session);
    emit_media(queue, notifier, generation, Some(snap));

    Some(SessionEventsGuard {
        session,
        media_token,
        playback_token,
        timeline_token,
    })
}

fn smtc_worker_loop(
    generation: u64,
    notifier: UiNotifier,
    queue: WorkerEventQueue,
    stop: Arc<AtomicBool>,
    cb_tx: Sender<SmtcCmd>,
    wake_rx: Receiver<SmtcCmd>,
) {
    // ComGuard is declared FIRST so all WinRT objects and event guards drop before CoUninitialize.
    let Ok(_com) = ComGuard::init_mta() else {
        return;
    };
    if stop.load(Ordering::Acquire) {
        return;
    }

    let Ok(manager) =
        GlobalSystemMediaTransportControlsSessionManager::RequestAsync().and_then(|op| op.join())
    else {
        return;
    };
    if stop.load(Ordering::Acquire) {
        return;
    }

    let tx_sess = cb_tx.clone();
    let sess_handler = TypedEventHandler::<
        GlobalSystemMediaTransportControlsSessionManager,
        CurrentSessionChangedEventArgs,
    >::new(move |_, _| {
        let _ = tx_sess.send(SmtcCmd::SessionChanged);
        Ok(())
    });
    let _mgr_guard = manager
        .CurrentSessionChanged(&sess_handler)
        .ok()
        .map(|token| ManagerSessionGuard {
            manager: manager.clone(),
            token,
        });

    let mut session_guard = attach_current_session(&manager, generation, notifier, &queue, &cb_tx);

    // Zero-CPU wait: wakes strictly on WinRT SMTC events or handle drop.
    while let Ok(cmd) = wake_rx.recv() {
        if stop.load(Ordering::Acquire) {
            break;
        }
        match cmd {
            SmtcCmd::SessionChanged => {
                drop(session_guard.take());
                session_guard =
                    attach_current_session(&manager, generation, notifier, &queue, &cb_tx);
            }
            SmtcCmd::Refresh => {
                if let Some(ref g) = session_guard {
                    let snap = read_session_snapshot(&g.session);
                    emit_media(&queue, notifier, generation, Some(snap));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_filetime_and_timespan_safely() {
        assert_eq!(filetime_100ns_to_unix_ms(0), None);
        assert_eq!(filetime_100ns_to_unix_ms(EPOCH_DIFF_100NS), None);
        assert_eq!(
            filetime_100ns_to_unix_ms(EPOCH_DIFF_100NS + 1_500 * 10_000),
            Some(1_500)
        );
        assert_eq!(timespan_100ns_to_ms(-100), 0);
        assert_eq!(timespan_100ns_to_ms(125_000_000), 12_500);
    }

    #[test]
    fn anchors_position_only_while_playing_and_clamps_duration() {
        assert_eq!(
            anchor_position_ms(10_000, Some(100_000), 103_500, 180_000, true),
            13_500
        );
        assert_eq!(
            anchor_position_ms(10_000, Some(100_000), 103_500, 12_000, true),
            12_000
        );
        assert_eq!(
            anchor_position_ms(10_000, Some(100_000), 103_500, 180_000, false),
            10_000
        );
        // Backwards clock skew does not jump position.
        assert_eq!(
            anchor_position_ms(10_000, Some(105_000), 103_000, 180_000, true),
            10_000
        );
    }
}
