use std::time::Instant;

pub const COLLAPSED_W_DIP: f32 = 180.0;
pub const COLLAPSED_H_DIP: f32 = 28.0;
pub const COLLAPSED_R_DIP: f32 = 14.0;
pub const COLLAPSED_TOP_DIP: f32 = 6.0;

pub const HAIRLINE_W_DIP: f32 = 120.0;
pub const HAIRLINE_H_DIP: f32 = 3.0;
pub const HAIRLINE_R_DIP: f32 = 1.5;
pub const HAIRLINE_TOP_DIP: f32 = 2.0;

pub const AUTOHIDE_HOTZONE_W_DIP: f32 = 180.0;
pub const AUTOHIDE_HOTZONE_H_DIP: f32 = 4.0;
pub const AUTOHIDE_TOP_DIP: f32 = 0.0;

pub const EXPANDED_W_DIP: f32 = 420.0;
pub const EXPANDED_H_DIP: f32 = 296.0;
pub const EXPANDED_R_DIP: f32 = 18.0;
pub const EXPANDED_TOP_DIP: f32 = 8.0;

pub const EXPAND_DURATION_MS: f32 = 200.0;
pub const COLLAPSE_DURATION_MS: f32 = 160.0;
pub const SETTLE_EPSILON_DIP: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimFrame {
    pub width_dip: f32,
    pub height_dip: f32,
    pub radius_dip: f32,
    pub content_opacity: f32,
}

impl AnimFrame {
    pub const COLLAPSED: Self = Self {
        width_dip: COLLAPSED_W_DIP,
        height_dip: COLLAPSED_H_DIP,
        radius_dip: COLLAPSED_R_DIP,
        content_opacity: 0.0,
    };

    pub const EXPANDED: Self = Self {
        width_dip: EXPANDED_W_DIP,
        height_dip: EXPANDED_H_DIP,
        radius_dip: EXPANDED_R_DIP,
        content_opacity: 1.0,
    };
}

pub struct MorphAnim {
    start: Instant,
    duration_ms: f32,
    from: AnimFrame,
    to: AnimFrame,
    current: AnimFrame,
}

impl MorphAnim {
    pub fn start(now: Instant, from: AnimFrame, to: AnimFrame, expanding: bool) -> Self {
        Self {
            start: now,
            duration_ms: if expanding {
                EXPAND_DURATION_MS
            } else {
                COLLAPSE_DURATION_MS
            },
            from,
            to,
            current: from,
        }
    }

    pub fn current(&self) -> AnimFrame {
        self.current
    }

    /// Returns `(frame, settled)`. When `settled == true`, caller MUST call KillTimer immediately.
    pub fn sample(&mut self, now: Instant) -> (AnimFrame, bool) {
        let elapsed_ms = now.duration_since(self.start).as_secs_f32() * 1000.0;
        let t = (elapsed_ms / self.duration_ms).clamp(0.0, 1.0);
        let eased = cubic_out(t);

        let w = lerp(self.from.width_dip, self.to.width_dip, eased);
        let h = lerp(self.from.height_dip, self.to.height_dip, eased);
        let r = lerp(self.from.radius_dip, self.to.radius_dip, eased);

        let expanding = self.to.width_dip > self.from.width_dip;
        let opacity = if expanding {
            ((t - 0.25) / 0.75).clamp(0.0, 1.0)
        } else {
            (1.0 - t / 0.38).clamp(0.0, 1.0)
        };

        let close_enough = (w - self.to.width_dip).abs() < SETTLE_EPSILON_DIP
            && (h - self.to.height_dip).abs() < SETTLE_EPSILON_DIP;
        if t >= 1.0 || close_enough {
            self.current = self.to;
            (self.to, true)
        } else {
            let frame = AnimFrame {
                width_dip: w,
                height_dip: h,
                radius_dip: r,
                content_opacity: opacity,
            };
            self.current = frame;
            (frame, false)
        }
    }
}

pub fn cubic_out(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn expand_curve_progresses_and_settles() {
        let t0 = Instant::now();
        let mut anim = MorphAnim::start(t0, AnimFrame::COLLAPSED, AnimFrame::EXPANDED, true);

        let (f0, settled0) = anim.sample(t0);
        assert!(!settled0);
        assert!((f0.width_dip - COLLAPSED_W_DIP).abs() < 0.01);

        let (fmid, settled_mid) = anim.sample(t0 + Duration::from_millis(80));
        assert!(!settled_mid);
        assert!(fmid.width_dip > COLLAPSED_W_DIP && fmid.width_dip < EXPANDED_W_DIP);

        let (fend, settled_end) = anim.sample(t0 + Duration::from_millis(200));
        assert!(settled_end);
        assert_eq!(fend, AnimFrame::EXPANDED);
    }

    #[test]
    fn collapse_curve_fades_content_and_settles_early_within_epsilon() {
        let t0 = Instant::now();
        let mut anim = MorphAnim::start(t0, AnimFrame::EXPANDED, AnimFrame::COLLAPSED, false);
        let (f_early, _) = anim.sample(t0 + Duration::from_millis(70));
        assert_eq!(f_early.content_opacity, 0.0);

        let (f_end, settled) = anim.sample(t0 + Duration::from_millis(160));
        assert!(settled);
        assert_eq!(f_end, AnimFrame::COLLAPSED);
    }
}
