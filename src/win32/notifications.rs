use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus,
};
use windows::UI::Notifications::{
    KnownNotificationBindings, NotificationKinds, UserNotification,
    UserNotificationChangedEventArgs, UserNotificationChangedKind,
};

use super::guards::ComGuard;
use crate::modules::{UiNotifier, WorkerEvent, WorkerEventQueue};

const HRESULT_ELEMENT_NOT_FOUND: i32 = 0x8007_0490_u32 as i32;
const FALLBACK_POLL_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotifyStatus {
    ActiveEvent,
    ActiveFallbackDiff,
    AccessDenied,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SenderToast {
    pub id: u32,
    pub creation_time: i64,
    pub app_name: String,
    pub sender: String,
}

/// RAII guard that detaches `UserNotificationListener::NotificationChanged` on drop.
struct NotificationListenerGuard {
    listener: UserNotificationListener,
    token: i64,
}

impl Drop for NotificationListenerGuard {
    fn drop(&mut self) {
        let _ = self.listener.RemoveNotificationChanged(self.token);
    }
}

/// Handle owning the isolated Gaming Mode notification MTA worker thread.
/// Dropping this handle signals shutdown immediately without waiting for the 1s fallback timeout.
pub struct NotificationWorkerHandle {
    stop: Arc<AtomicBool>,
    wake_tx: Option<Sender<()>>,
}

impl Drop for NotificationWorkerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.wake_tx = None;
    }
}

fn sanitize_single_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_whitespace() || ch.is_control() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Strict privacy fallback: discards toast if both app display name and title/sender are empty.
pub fn build_sender_toast(
    id: u32,
    creation_time: i64,
    raw_app: Option<&str>,
    raw_title: Option<&str>,
) -> Option<SenderToast> {
    let app_name = raw_app.map(sanitize_single_line).unwrap_or_default();
    let sender = raw_title.map(sanitize_single_line).unwrap_or_default();
    if app_name.is_empty() && sender.is_empty() {
        return None;
    }
    Some(SenderToast {
        id,
        creation_time,
        app_name,
        sender,
    })
}

/// Empty allowlist (or blank-only entries) allows all apps; otherwise matches case-insensitively.
pub fn matches_allowlist(app_name: &str, allowlist: &[String]) -> bool {
    let mut has_active_filter = false;
    let app_lower = app_name.to_ascii_lowercase();
    for entry in allowlist {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        has_active_filter = true;
        if !app_lower.is_empty() && app_lower.contains(&trimmed.to_ascii_lowercase()) {
            return true;
        }
    }
    !has_active_filter
}

/// Diffs `current` against `seen_ids`, prunes dismissed IDs, and returns only the single newest
/// allowed unseen toast plus the total count of allowed unseen toasts in this burst.
pub fn coalesce_new_toasts(
    seen_ids: &mut HashSet<u32>,
    current: Vec<SenderToast>,
    allowlist: &[String],
) -> Option<(SenderToast, usize)> {
    let mut alive_ids = HashSet::with_capacity(current.len());
    let mut count = 0usize;
    let mut newest: Option<SenderToast> = None;

    for toast in current {
        alive_ids.insert(toast.id);
        if seen_ids.contains(&toast.id) || !matches_allowlist(&toast.app_name, allowlist) {
            continue;
        }
        count += 1;
        let replace = newest
            .as_ref()
            .is_none_or(|cur| (toast.creation_time, toast.id) > (cur.creation_time, cur.id));
        if replace {
            newest = Some(toast);
        }
    }

    *seen_ids = alive_ids;
    newest.map(|t| (t, count))
}

/// Extracts ONLY `AppDisplayInfo::DisplayName` and `GetTextElements()[0].Text()`.
/// Never reads index `>= 1` so message body content never enters Robi memory.
fn extract_sender_only(notif: &UserNotification) -> Option<SenderToast> {
    let id = notif.Id().ok()?;
    let creation_time = notif
        .CreationTime()
        .map(|dt| dt.universal_time)
        .unwrap_or(0);

    let raw_app = notif
        .AppInfo()
        .ok()
        .and_then(|info| info.DisplayInfo().ok())
        .and_then(|disp| disp.DisplayName().ok())
        .map(|h| h.to_string_lossy());

    let raw_title = notif
        .Notification()
        .ok()
        .and_then(|n| n.Visual().ok())
        .and_then(|v| {
            let key = KnownNotificationBindings::ToastGeneric().ok()?;
            v.GetBinding(&key).ok()
        })
        .and_then(|binding| binding.GetTextElements().ok())
        .and_then(|elems| {
            if elems.Size().unwrap_or(0) > 0 {
                elems
                    .GetAt(0)
                    .ok()
                    .and_then(|first| first.Text().ok())
                    .map(|h| h.to_string_lossy())
            } else {
                None
            }
        });

    build_sender_toast(id, creation_time, raw_app.as_deref(), raw_title.as_deref())
}

fn snapshot_toast_ids(listener: &UserNotificationListener) -> HashSet<u32> {
    let mut ids = HashSet::new();
    let Ok(op) = listener.GetNotificationsAsync(NotificationKinds::Toast) else {
        return ids;
    };
    let Ok(list) = op.join() else {
        return ids;
    };
    let len = list.Size().unwrap_or(0);
    for i in 0..len {
        if let Ok(n) = list.GetAt(i) {
            if let Ok(id) = n.Id() {
                ids.insert(id);
            }
        }
    }
    ids
}

fn collect_toasts_for_diff(
    listener: &UserNotificationListener,
    seen_ids: &HashSet<u32>,
) -> Option<(HashSet<u32>, Vec<SenderToast>)> {
    let list = listener
        .GetNotificationsAsync(NotificationKinds::Toast)
        .ok()?
        .join()
        .ok()?;
    let len = list.Size().unwrap_or(0);
    let mut alive_ids = HashSet::with_capacity(len as usize);
    let mut unseen = Vec::new();
    for i in 0..len {
        let Ok(n) = list.GetAt(i) else {
            continue;
        };
        let Ok(id) = n.Id() else {
            continue;
        };
        alive_ids.insert(id);
        if seen_ids.contains(&id) {
            continue;
        }
        if let Some(toast) = extract_sender_only(&n) {
            unseen.push(toast);
        }
    }
    Some((alive_ids, unseen))
}

fn emit_status(
    queue: &WorkerEventQueue,
    notifier: UiNotifier,
    generation: u64,
    status: NotifyStatus,
) {
    queue.push(WorkerEvent::GamingNotifyStatus { generation, status });
    notifier.notify_worker_event();
}

pub fn spawn_notification_worker(
    generation: u64,
    allowlist: Vec<String>,
    notifier: UiNotifier,
    queue: WorkerEventQueue,
) -> NotificationWorkerHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_worker = Arc::clone(&stop);
    let (wake_tx, wake_rx) = mpsc::channel::<()>();

    thread::spawn(move || {
        notification_worker_loop(generation, allowlist, notifier, queue, stop_worker, wake_rx);
    });

    NotificationWorkerHandle {
        stop,
        wake_tx: Some(wake_tx),
    }
}

fn notification_worker_loop(
    generation: u64,
    allowlist: Vec<String>,
    notifier: UiNotifier,
    queue: WorkerEventQueue,
    stop: Arc<AtomicBool>,
    wake_rx: Receiver<()>,
) {
    // ComGuard is declared FIRST so all WinRT objects and listener guards drop before CoUninitialize.
    let Ok(_com) = ComGuard::init_mta() else {
        emit_status(&queue, notifier, generation, NotifyStatus::Unavailable);
        return;
    };
    if stop.load(Ordering::Acquire) {
        return;
    }

    let Ok(listener) = UserNotificationListener::Current() else {
        emit_status(&queue, notifier, generation, NotifyStatus::Unavailable);
        return;
    };

    let access = listener.RequestAccessAsync().and_then(|op| op.join()).ok();
    if stop.load(Ordering::Acquire) {
        return;
    }
    if access != Some(UserNotificationListenerAccessStatus::Allowed) {
        emit_status(&queue, notifier, generation, NotifyStatus::AccessDenied);
        return;
    }

    // Option A: try event-driven NotificationChanged first.
    let cb_stop = Arc::clone(&stop);
    let cb_allowlist = allowlist.clone();
    let cb_queue = queue.clone();
    let handler =
        TypedEventHandler::<UserNotificationListener, UserNotificationChangedEventArgs>::new(
            move |sender_ref, args_ref| {
                if cb_stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                let (Some(src), Some(args)) = (sender_ref.as_ref(), args_ref.as_ref()) else {
                    return Ok(());
                };
                if args.ChangeKind().ok() != Some(UserNotificationChangedKind::Added) {
                    return Ok(());
                }
                let Ok(id) = args.UserNotificationId() else {
                    return Ok(());
                };
                let Ok(notif) = src.GetNotification(id) else {
                    return Ok(());
                };
                let Some(toast) = extract_sender_only(&notif) else {
                    return Ok(());
                };
                if !matches_allowlist(&toast.app_name, &cb_allowlist) {
                    return Ok(());
                }
                cb_queue.push(WorkerEvent::GamingNotification {
                    generation,
                    app_name: toast.app_name,
                    sender: toast.sender,
                    extra_count: 0,
                });
                notifier.notify_worker_event();
                Ok(())
            },
        );

    match listener.NotificationChanged(&handler) {
        Ok(token) => {
            let _guard = NotificationListenerGuard { listener, token };
            emit_status(&queue, notifier, generation, NotifyStatus::ActiveEvent);
            // Zero-CPU wait until NotificationWorkerHandle drops.
            let _ = wake_rx.recv();
        }
        Err(err) if err.code().0 == HRESULT_ELEMENT_NOT_FOUND => {
            // Unpackaged Win32 fallback (0x80070490): active-GamingHud-only 1s Toast ID-diff.
            emit_status(
                &queue,
                notifier,
                generation,
                NotifyStatus::ActiveFallbackDiff,
            );
            let mut seen_ids = snapshot_toast_ids(&listener);
            loop {
                match wake_rx.recv_timeout(FALLBACK_POLL_INTERVAL) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let Some((alive_ids, unseen)) = collect_toasts_for_diff(&listener, &seen_ids)
                else {
                    continue;
                };
                if let Some((newest, count)) =
                    coalesce_new_toasts(&mut seen_ids, unseen, &allowlist)
                {
                    queue.push(WorkerEvent::GamingNotification {
                        generation,
                        app_name: newest.app_name,
                        sender: newest.sender,
                        extra_count: count.saturating_sub(1),
                    });
                    notifier.notify_worker_event();
                }
                // Keep all currently live IDs (including previously seen/skipped ones) so old toasts never fire.
                seen_ids = alive_ids;
            }
        }
        Err(_) => {
            emit_status(&queue, notifier, generation, NotifyStatus::Unavailable);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_fallback_skips_empty_app_and_title() {
        assert_eq!(build_sender_toast(1, 10, None, None), None);
        assert_eq!(build_sender_toast(1, 10, Some("  \n\t "), Some("")), None);

        let app_only = build_sender_toast(2, 10, Some("WhatsApp\r\nDesktop"), Some("  ")).unwrap();
        assert_eq!(app_only.app_name, "WhatsApp Desktop");
        assert_eq!(app_only.sender, "");

        let title_only = build_sender_toast(3, 10, None, Some("Budi\tSantoso\n")).unwrap();
        assert_eq!(title_only.app_name, "");
        assert_eq!(title_only.sender, "Budi Santoso");
    }

    #[test]
    fn allowlist_matches_case_insensitive_and_empty_allows_all() {
        assert!(matches_allowlist("WhatsApp", &[]));
        assert!(matches_allowlist("", &[]));
        assert!(matches_allowlist("Mail", &["  ".to_string()]));

        let filter = vec!["WhatsApp".to_string(), "discord".to_string()];
        assert!(matches_allowlist("whatsapp", &filter));
        assert!(matches_allowlist("Discord Canary", &filter));
        assert!(!matches_allowlist("Outlook", &filter));
        assert!(!matches_allowlist("", &filter));
    }

    #[test]
    fn burst_coalescing_picks_newest_ignores_seen_and_prunes_dismissed() {
        let mut seen: HashSet<u32> = [10, 99].into_iter().collect();
        let batch = vec![
            SenderToast {
                id: 10,
                creation_time: 100,
                app_name: "WhatsApp".into(),
                sender: "Old".into(),
            },
            SenderToast {
                id: 11,
                creation_time: 200,
                app_name: "WhatsApp".into(),
                sender: "First".into(),
            },
            SenderToast {
                id: 12,
                creation_time: 500,
                app_name: "Mail".into(), // Filtered out; must not win or inflate count.
                sender: "Spam".into(),
            },
            SenderToast {
                id: 13,
                creation_time: 350,
                app_name: "Discord".into(),
                sender: "Newest".into(),
            },
        ];
        let filter = vec!["WhatsApp".to_string(), "Discord".to_string()];
        let (winner, count) = coalesce_new_toasts(&mut seen, batch, &filter).unwrap();
        assert_eq!(winner.id, 13);
        assert_eq!(winner.sender, "Newest");
        assert_eq!(count, 2);

        // Dismissed ID 99 is pruned; IDs 10..=13 remain tracked.
        assert!(!seen.contains(&99));
        assert!(seen.contains(&10));
        assert!(seen.contains(&13));
    }
}
