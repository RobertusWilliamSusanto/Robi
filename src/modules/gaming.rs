use crate::storage::config::GamingConfig;
use crate::win32::notifications::{
    spawn_notification_worker, NotificationWorkerHandle, NotifyStatus,
};

use super::{UiNotifier, WorkerEvent, WorkerEventQueue};

const NOTIF_PEEK_MAX_CHARS: usize = 40;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HudPosition {
    #[default]
    TopCenter,
    TopRight,
}

impl HudPosition {
    pub fn from_config_str(s: &str) -> Self {
        match s {
            "top_right" => Self::TopRight,
            _ => Self::TopCenter,
        }
    }

    pub fn as_config_str(self) -> &'static str {
        match self {
            Self::TopCenter => "top_center",
            Self::TopRight => "top_right",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::TopCenter => Self::TopRight,
            Self::TopRight => Self::TopCenter,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GamingMetrics {
    pub cpu_pct: Option<f32>,
    pub gpu_pct: Option<f32>,
    pub vram_used_bytes: Option<u64>,
    pub ram_load_pct: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamingEventOutcome {
    Ignored,
    Repaint,
    ShowPeek,
    StatusChanged,
}

pub struct GamingState {
    pub enabled: bool,
    pub hud_position: HudPosition,
    pub notify_peek_enabled: bool,
    pub notify_app_allowlist: Vec<String>,
    pub metrics: GamingMetrics,
    pub active_peek: Option<String>,
    pub notify_denied: bool,
    pub notify_gen: u64,
    notify_worker: Option<NotificationWorkerHandle>,
}

impl GamingState {
    pub fn from_config(cfg: &GamingConfig) -> Self {
        Self {
            // Startup safety: always launch in Collapsed mode (0.0% idle CPU).
            enabled: false,
            hud_position: HudPosition::from_config_str(&cfg.hud_position),
            notify_peek_enabled: cfg.notify_peek_enabled,
            notify_app_allowlist: cfg.notify_app_allowlist.clone(),
            metrics: GamingMetrics::default(),
            active_peek: None,
            notify_denied: false,
            notify_gen: 0,
            notify_worker: None,
        }
    }

    pub fn reset_metrics(&mut self) {
        self.metrics = GamingMetrics::default();
    }

    pub fn start_notifications(&mut self, notifier: UiNotifier, queue: WorkerEventQueue) {
        self.stop_notifications();
        if !self.notify_peek_enabled {
            return;
        }
        self.notify_gen = self.notify_gen.wrapping_add(1);
        let gen = self.notify_gen;
        let allowlist = self.notify_app_allowlist.clone();
        self.notify_worker = Some(spawn_notification_worker(gen, allowlist, notifier, queue));
    }

    pub fn stop_notifications(&mut self) {
        self.notify_gen = self.notify_gen.wrapping_add(1);
        self.notify_worker = None;
        self.active_peek = None;
    }

    pub fn clear_peek(&mut self) -> bool {
        self.active_peek.take().is_some()
    }

    pub fn apply_event(&mut self, event: WorkerEvent, hw_gen: u64) -> GamingEventOutcome {
        match event {
            WorkerEvent::GamingMetrics {
                generation,
                cpu_pct,
                gpu_pct,
                vram_used_bytes,
                ram_load_pct,
            } if generation == hw_gen => {
                self.metrics = GamingMetrics {
                    cpu_pct,
                    gpu_pct,
                    vram_used_bytes,
                    ram_load_pct: Some(ram_load_pct),
                };
                GamingEventOutcome::Repaint
            }
            WorkerEvent::GamingNotification {
                generation,
                app_name,
                sender,
                extra_count,
            } if generation == self.notify_gen => {
                if let Some(line) = format_notif_peek(&app_name, &sender, extra_count) {
                    self.active_peek = Some(line);
                    GamingEventOutcome::ShowPeek
                } else {
                    GamingEventOutcome::Ignored
                }
            }
            WorkerEvent::GamingNotifyStatus { generation, status }
                if generation == self.notify_gen =>
            {
                let denied = matches!(status, NotifyStatus::AccessDenied);
                let changed = self.notify_denied != denied;
                self.notify_denied = denied;
                if changed {
                    GamingEventOutcome::StatusChanged
                } else {
                    GamingEventOutcome::Ignored
                }
            }
            _ => GamingEventOutcome::Ignored,
        }
    }

    pub fn format_hud_line(&self) -> String {
        let cpu = self
            .metrics
            .cpu_pct
            .map(|v| format!("{:.0}%", v.round()))
            .unwrap_or_else(|| "--%".to_string());
        let gpu = self
            .metrics
            .gpu_pct
            .map(|v| format!("{:.0}%", v.round()))
            .unwrap_or_else(|| "--%".to_string());
        let vram = self
            .metrics
            .vram_used_bytes
            .map(|b| format!("{:.1}G", b as f64 / (1024.0 * 1024.0 * 1024.0)))
            .unwrap_or_else(|| "--".to_string());
        let ram = self
            .metrics
            .ram_load_pct
            .map(|v| format!("{v}%"))
            .unwrap_or_else(|| "--%".to_string());
        format!("CPU {cpu} \u{2022} GPU {gpu} \u{2022} VRAM {vram} \u{2022} RAM {ram}")
    }
}

/// Formats a single truncated sender-only notification peek line (`● <App> • <Sender>`),
/// preserving any burst suffix (` (+N)`) inside the pill character budget.
pub fn format_notif_peek(app_name: &str, sender: &str, extra_count: usize) -> Option<String> {
    let app = app_name.trim();
    let title = sender.trim();
    if app.is_empty() && title.is_empty() {
        return None;
    }
    let body = if !app.is_empty() && !title.is_empty() {
        format!("\u{25CF} {app} \u{2022} {title}")
    } else if !app.is_empty() {
        format!("\u{25CF} {app}")
    } else {
        format!("\u{25CF} {title}")
    };
    let suffix = if extra_count > 0 {
        format!(" (+{extra_count})")
    } else {
        String::new()
    };
    let max_body = NOTIF_PEEK_MAX_CHARS.saturating_sub(suffix.chars().count());
    let truncated = if body.chars().count() > max_body {
        let mut s: String = body.chars().take(max_body.saturating_sub(1)).collect();
        s.push('\u{2026}');
        s
    } else {
        body
    };
    Some(format!("{truncated}{suffix}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hud_position_round_trips_and_toggles() {
        assert_eq!(
            HudPosition::from_config_str("top_right"),
            HudPosition::TopRight
        );
        assert_eq!(
            HudPosition::from_config_str("top_center"),
            HudPosition::TopCenter
        );
        assert_eq!(
            HudPosition::from_config_str("unknown"),
            HudPosition::TopCenter
        );
        assert_eq!(HudPosition::TopCenter.as_config_str(), "top_center");
        assert_eq!(HudPosition::TopRight.as_config_str(), "top_right");
        assert_eq!(HudPosition::TopCenter.toggle(), HudPosition::TopRight);
        assert_eq!(HudPosition::TopRight.toggle(), HudPosition::TopCenter);
    }

    #[test]
    fn formats_hud_line_for_warmup_zero_and_values() {
        let cfg = GamingConfig {
            enabled: true,
            ..Default::default()
        };
        let mut st = GamingState::from_config(&cfg);
        assert!(!st.enabled); // Startup safety: never auto-enters GamingHud.
        assert_eq!(
            st.format_hud_line(),
            "CPU --% \u{2022} GPU --% \u{2022} VRAM -- \u{2022} RAM --%"
        );

        st.metrics = GamingMetrics {
            cpu_pct: Some(0.0),
            gpu_pct: Some(0.0),
            vram_used_bytes: Some(0),
            ram_load_pct: Some(42),
        };
        assert_eq!(
            st.format_hud_line(),
            "CPU 0% \u{2022} GPU 0% \u{2022} VRAM 0.0G \u{2022} RAM 42%"
        );

        let gib_2_5 = (2.5 * 1024.0 * 1024.0 * 1024.0) as u64;
        st.metrics = GamingMetrics {
            cpu_pct: Some(38.4),
            gpu_pct: Some(73.6),
            vram_used_bytes: Some(gib_2_5),
            ram_load_pct: Some(61),
        };
        assert_eq!(
            st.format_hud_line(),
            "CPU 38% \u{2022} GPU 74% \u{2022} VRAM 2.5G \u{2022} RAM 61%"
        );
    }

    #[test]
    fn formats_notif_peek_with_privacy_fallback_and_burst_truncation() {
        assert_eq!(format_notif_peek("", "", 0), None);
        assert_eq!(format_notif_peek("  ", " ", 3), None);
        assert_eq!(
            format_notif_peek("WhatsApp", "Budi", 0).as_deref(),
            Some("\u{25CF} WhatsApp \u{2022} Budi")
        );
        assert_eq!(
            format_notif_peek("Discord", "", 0).as_deref(),
            Some("\u{25CF} Discord")
        );
        assert_eq!(
            format_notif_peek("", "Alice", 2).as_deref(),
            Some("\u{25CF} Alice (+2)")
        );

        let long =
            format_notif_peek("WhatsApp Desktop", "Alexander Bartholomew Hamilton Jr.", 2).unwrap();
        assert!(long.ends_with(" (+2)"));
        assert!(long.contains('\u{2026}'));
        assert!(long.chars().count() <= NOTIF_PEEK_MAX_CHARS);
    }
}
