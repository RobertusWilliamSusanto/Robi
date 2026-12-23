use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const ALERT_DURATION_SECS: u64 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PomodoroPhase {
    Focus,
    ShortBreak,
    LongBreak,
}

impl PomodoroPhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Focus => "Focus",
            Self::ShortBreak => "Short",
            Self::LongBreak => "Long",
        }
    }

    pub fn next_after_complete(self) -> Self {
        match self {
            Self::Focus => Self::ShortBreak,
            Self::ShortBreak | Self::LongBreak => Self::Focus,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PomodoroPreset {
    pub label: &'static str,
    pub focus_mins: u32,
    pub short_mins: u32,
    pub long_mins: u32,
}

pub const PRESETS: [PomodoroPreset; 3] = [
    PomodoroPreset {
        label: "25/5",
        focus_mins: 25,
        short_mins: 5,
        long_mins: 15,
    },
    PomodoroPreset {
        label: "50/10",
        focus_mins: 50,
        short_mins: 10,
        long_mins: 20,
    },
    PomodoroPreset {
        label: "15/3",
        focus_mins: 15,
        short_mins: 3,
        long_mins: 10,
    },
];

impl PomodoroPreset {
    pub fn duration_secs(self, phase: PomodoroPhase) -> u32 {
        let mins = match phase {
            PomodoroPhase::Focus => self.focus_mins,
            PomodoroPhase::ShortBreak => self.short_mins,
            PomodoroPhase::LongBreak => self.long_mins,
        };
        mins * 60
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PomodoroEyeCue {
    None,
    FocusRunning,
    BreakOrComplete,
}

#[derive(Clone, Copy, Debug)]
pub enum PomodoroRun {
    Idle,
    Running {
        target_instant: Instant,
        target_utc_secs: u64,
        last_remaining_secs: u32,
    },
    Paused {
        remaining_secs: u32,
    },
    Completed {
        alert_until: Instant,
    },
}

pub struct PomodoroState {
    pub phase: PomodoroPhase,
    pub preset_idx: usize,
    pub run: PomodoroRun,
}

impl Default for PomodoroState {
    fn default() -> Self {
        Self {
            phase: PomodoroPhase::Focus,
            preset_idx: 0,
            run: PomodoroRun::Idle,
        }
    }
}

pub fn now_utc_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl PomodoroState {
    pub fn preset(&self) -> PomodoroPreset {
        PRESETS[self.preset_idx.min(PRESETS.len() - 1)]
    }

    pub fn total_secs(&self) -> u32 {
        self.preset().duration_secs(self.phase)
    }

    pub fn is_running(&self) -> bool {
        matches!(self.run, PomodoroRun::Running { .. })
    }

    pub fn is_completed(&self) -> bool {
        matches!(self.run, PomodoroRun::Completed { .. })
    }

    pub fn remaining_secs(&self, now: Instant) -> u32 {
        match self.run {
            PomodoroRun::Idle => self.total_secs(),
            PomodoroRun::Running { target_instant, .. } => {
                target_instant.saturating_duration_since(now).as_secs() as u32
            }
            PomodoroRun::Paused { remaining_secs } => remaining_secs,
            PomodoroRun::Completed { .. } => 0,
        }
    }

    pub fn remaining_ms(&self, now: Instant) -> u64 {
        match self.run {
            PomodoroRun::Running { target_instant, .. } => {
                target_instant.saturating_duration_since(now).as_millis() as u64
            }
            _ => 0,
        }
    }

    pub fn progress(&self, now: Instant) -> f32 {
        let total = self.total_secs().max(1) as f32;
        let rem = self.remaining_secs(now) as f32;
        (1.0 - rem / total).clamp(0.0, 1.0)
    }

    pub fn eye_cue(&self, now: Instant) -> PomodoroEyeCue {
        match self.run {
            PomodoroRun::Running { .. } => match self.phase {
                PomodoroPhase::Focus => PomodoroEyeCue::FocusRunning,
                PomodoroPhase::ShortBreak | PomodoroPhase::LongBreak => {
                    PomodoroEyeCue::BreakOrComplete
                }
            },
            PomodoroRun::Completed { alert_until, .. } if now < alert_until => {
                PomodoroEyeCue::BreakOrComplete
            }
            _ => PomodoroEyeCue::None,
        }
    }

    pub fn start_or_pause(&mut self, now: Instant, utc_secs: u64) {
        match self.run {
            PomodoroRun::Running { .. } => self.pause(now),
            PomodoroRun::Paused { remaining_secs } => {
                let secs = remaining_secs.max(1);
                self.run = PomodoroRun::Running {
                    target_instant: now + Duration::from_secs(secs as u64),
                    target_utc_secs: utc_secs.saturating_add(secs as u64),
                    last_remaining_secs: secs,
                };
            }
            PomodoroRun::Idle => {
                let secs = self.total_secs();
                self.run = PomodoroRun::Running {
                    target_instant: now + Duration::from_secs(secs as u64),
                    target_utc_secs: utc_secs.saturating_add(secs as u64),
                    last_remaining_secs: secs,
                };
            }
            PomodoroRun::Completed { .. } => self.start_next_phase(now, utc_secs),
        }
    }

    pub fn pause(&mut self, now: Instant) {
        if let PomodoroRun::Running { target_instant, .. } = self.run {
            let rem = target_instant.saturating_duration_since(now).as_secs() as u32;
            self.run = PomodoroRun::Paused {
                remaining_secs: rem.max(1),
            };
        }
    }

    pub fn reset(&mut self) {
        self.run = PomodoroRun::Idle;
    }

    pub fn select_phase(&mut self, phase: PomodoroPhase) {
        if self.phase != phase {
            self.phase = phase;
            self.run = PomodoroRun::Idle;
        }
    }

    pub fn select_preset(&mut self, idx: usize) {
        let clamped = idx.min(PRESETS.len() - 1);
        if self.preset_idx != clamped {
            self.preset_idx = clamped;
            self.run = PomodoroRun::Idle;
        }
    }

    pub fn start_next_phase(&mut self, now: Instant, utc_secs: u64) {
        self.phase = self.phase.next_after_complete();
        let secs = self.total_secs();
        self.run = PomodoroRun::Running {
            target_instant: now + Duration::from_secs(secs as u64),
            target_utc_secs: utc_secs.saturating_add(secs as u64),
            last_remaining_secs: secs,
        };
    }

    pub fn check_completed(&mut self, now: Instant) -> bool {
        if let PomodoroRun::Running { target_instant, .. } = self.run {
            if now >= target_instant {
                self.run = PomodoroRun::Completed {
                    alert_until: now + Duration::from_secs(ALERT_DURATION_SECS),
                };
                return true;
            }
        }
        false
    }

    pub fn clear_expired_alert(&mut self, now: Instant) -> bool {
        if let PomodoroRun::Completed { alert_until, .. } = self.run {
            if now >= alert_until {
                self.phase = self.phase.next_after_complete();
                self.run = PomodoroRun::Idle;
                return true;
            }
        }
        false
    }

    /// Reconciles remaining time across OS sleep/resume, clamping backward NTP/clock jumps.
    pub fn reconcile_after_resume(&mut self, now: Instant, now_utc_secs: u64) -> bool {
        let PomodoroRun::Running {
            target_instant,
            target_utc_secs,
            last_remaining_secs,
        } = self.run
        else {
            return false;
        };

        let prev_rem = target_instant
            .saturating_duration_since(now)
            .as_secs()
            .min(last_remaining_secs as u64);
        let utc_rem = target_utc_secs.saturating_sub(now_utc_secs);
        // Clamp so a backward system clock jump never inflates the countdown.
        let clamped = utc_rem.min(prev_rem);

        if clamped == 0 {
            self.run = PomodoroRun::Completed {
                alert_until: now + Duration::from_secs(ALERT_DURATION_SECS),
            };
            true
        } else {
            self.run = PomodoroRun::Running {
                target_instant: now + Duration::from_secs(clamped),
                target_utc_secs: now_utc_secs.saturating_add(clamped),
                last_remaining_secs: clamped as u32,
            };
            false
        }
    }

    pub fn format_mm_ss(&self, now: Instant) -> String {
        let secs = self.remaining_secs(now);
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_pause_reset_and_presets() {
        let t0 = Instant::now();
        let mut p = PomodoroState::default();
        assert_eq!(p.remaining_secs(t0), 25 * 60);
        assert_eq!(p.eye_cue(t0), PomodoroEyeCue::None);

        p.start_or_pause(t0, 1000);
        assert!(p.is_running());
        assert_eq!(p.eye_cue(t0), PomodoroEyeCue::FocusRunning);

        p.pause(t0 + Duration::from_secs(10));
        assert!(!p.is_running());
        assert_eq!(p.remaining_secs(t0 + Duration::from_secs(10)), 25 * 60 - 10);
        assert_eq!(p.eye_cue(t0), PomodoroEyeCue::None);

        p.select_preset(1);
        assert_eq!(p.total_secs(), 50 * 60);
        p.reset();
        assert_eq!(p.remaining_secs(t0), 50 * 60);
    }

    #[test]
    fn forward_sleep_reconciles_partial_and_expired() {
        let t0 = Instant::now();
        let mut p = PomodoroState::default();
        p.select_phase(PomodoroPhase::ShortBreak); // 300s
        p.start_or_pause(t0, 1_000);
        assert_eq!(p.eye_cue(t0), PomodoroEyeCue::BreakOrComplete);

        // Laptop slept 120s (monotonic barely advanced, UTC advanced 120s).
        let completed = p.reconcile_after_resume(t0 + Duration::from_secs(1), 1_120);
        assert!(!completed);
        assert_eq!(p.remaining_secs(t0 + Duration::from_secs(1)), 180);

        // Laptop slept past target UTC.
        let completed2 = p.reconcile_after_resume(t0 + Duration::from_secs(2), 2_000);
        assert!(completed2);
        assert!(p.is_completed());
        assert_eq!(
            p.eye_cue(t0 + Duration::from_secs(3)),
            PomodoroEyeCue::BreakOrComplete
        );
    }

    #[test]
    fn backward_clock_jump_is_clamped() {
        let t0 = Instant::now();
        let mut p = PomodoroState::default();
        p.select_phase(PomodoroPhase::ShortBreak); // 300s
        p.start_or_pause(t0, 10_000);

        // Advance 40s monotonically while system clock jumps backward by 1 hour.
        let t_now = t0 + Duration::from_secs(40);
        let completed = p.reconcile_after_resume(t_now, 6_400);
        assert!(!completed);
        // Remaining must stay clamped to <= 260s, never inflated to 3600s+.
        assert_eq!(p.remaining_secs(t_now), 260);
    }
}
