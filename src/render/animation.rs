use std::time::Instant;

pub const SWAP_W_DIP: f32 = 444.0;
pub const SWAP_H_DIP: f32 = 316.0;

pub const COLLAPSED_IDLE_W_DIP: f32 = 56.0;
pub const COLLAPSED_POMO_W_DIP: f32 = 88.0;
pub const COLLAPSED_LYRICS_W_DIP: f32 = 420.0;
pub const HOVER_PEEK_W_DIP: f32 = 180.0;
pub const HOVER_PEEK_WIN_W_DIP: f32 = 196.0;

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

pub const PEEK_EXPAND_MS: f32 = 135.0;
pub const PEEK_SHRINK_MS: f32 = 160.0;
pub const CARD_EXPAND_MS: f32 = 185.0;
pub const CARD_COLLAPSE_MS: f32 = 160.0;
pub const HOVER_LEAVE_DEBOUNCE_MS: u32 = 120;
pub const ANIM_TICK_MS: u32 = 10;
pub const SETTLE_EPSILON_DIP: f32 = 0.5;
pub const PEEK_LABEL_REVEAL_W_DIP: f32 = 110.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimKind {
    PeekExpand,
    PeekShrink,
    CardExpand,
    CardCollapse,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimFrame {
    pub width_dip: f32,
    pub height_dip: f32,
    pub radius_dip: f32,
    pub content_opacity: f32,
    pub peek_label_opacity: f32,
}

impl AnimFrame {
    pub const fn idle_collapsed(show_pomo_badge: bool) -> Self {
        Self {
            width_dip: if show_pomo_badge {
                COLLAPSED_POMO_W_DIP
            } else {
                COLLAPSED_IDLE_W_DIP
            },
            height_dip: COLLAPSED_H_DIP,
            radius_dip: COLLAPSED_R_DIP,
            content_opacity: 0.0,
            peek_label_opacity: 0.0,
        }
    }

    pub const fn lyrics_collapsed() -> Self {
        Self {
            width_dip: COLLAPSED_LYRICS_W_DIP,
            height_dip: COLLAPSED_H_DIP,
            radius_dip: COLLAPSED_R_DIP,
            content_opacity: 0.0,
            peek_label_opacity: 0.0,
        }
    }

    pub const HOVER_PEEK: Self = Self {
        width_dip: HOVER_PEEK_W_DIP,
        height_dip: COLLAPSED_H_DIP,
        radius_dip: COLLAPSED_R_DIP,
        content_opacity: 0.0,
        peek_label_opacity: 1.0,
    };

    pub const EXPANDED: Self = Self {
        width_dip: EXPANDED_W_DIP,
        height_dip: EXPANDED_H_DIP,
        radius_dip: EXPANDED_R_DIP,
        content_opacity: 1.0,
        peek_label_opacity: 0.0,
    };
}

pub struct MorphAnim {
    start: Instant,
    kind: AnimKind,
    duration_ms: f32,
    from: AnimFrame,
    to: AnimFrame,
    current: AnimFrame,
}

impl MorphAnim {
    pub fn start(now: Instant, kind: AnimKind, from: AnimFrame, to: AnimFrame) -> Self {
        let duration_ms = match kind {
            AnimKind::PeekExpand => PEEK_EXPAND_MS,
            AnimKind::PeekShrink => PEEK_SHRINK_MS,
            AnimKind::CardExpand => CARD_EXPAND_MS,
            AnimKind::CardCollapse => CARD_COLLAPSE_MS,
        };
        Self {
            start: now,
            kind,
            duration_ms,
            from,
            to,
            current: from,
        }
    }

    pub fn kind(&self) -> AnimKind {
        self.kind
    }

    pub fn current(&self) -> AnimFrame {
        self.current
    }

    /// Returns `(frame, settled)`. When `settled == true`, caller MUST stop IDT_ANIMATION if no blink runs.
    pub fn sample(&mut self, now: Instant) -> (AnimFrame, bool) {
        let elapsed_ms = now.duration_since(self.start).as_secs_f32() * 1000.0;
        let t_secs = (elapsed_ms / 1000.0).max(0.0);
        let t_norm = (elapsed_ms / self.duration_ms).clamp(0.0, 1.0);

        let progress = match self.kind {
            // Subtle crisp overshoot <= 2.0% (stays safely inside 196 DIP peek / 444 DIP swap chain).
            AnimKind::PeekExpand => underdamped_spring(t_secs, 34.0, 0.78),
            AnimKind::CardExpand => underdamped_spring(t_secs, 28.0, 0.80),
            // Critically damped shrink: zero bounce.
            AnimKind::PeekShrink | AnimKind::CardCollapse => critically_damped_spring(t_secs, 32.0),
        };

        let w = lerp(self.from.width_dip, self.to.width_dip, progress);
        let h = lerp(self.from.height_dip, self.to.height_dip, progress);
        let r = lerp(self.from.radius_dip, self.to.radius_dip, progress).max(0.0);

        let (content_opacity, peek_label_opacity) = match self.kind {
            AnimKind::PeekExpand => {
                let reveal = ((w - PEEK_LABEL_REVEAL_W_DIP)
                    / (HOVER_PEEK_W_DIP - PEEK_LABEL_REVEAL_W_DIP))
                    .clamp(0.0, 1.0);
                (0.0, reveal)
            }
            AnimKind::PeekShrink => {
                let fade = (1.0 - elapsed_ms / (PEEK_SHRINK_MS * 0.35)).clamp(0.0, 1.0);
                (0.0, fade)
            }
            AnimKind::CardExpand => {
                let content = ((t_norm - 0.25) / 0.75).clamp(0.0, 1.0);
                let peek = (1.0 - content * 2.5).clamp(0.0, 1.0) * self.from.peek_label_opacity;
                (content, peek)
            }
            AnimKind::CardCollapse => {
                let content = (1.0 - t_norm / 0.38).clamp(0.0, 1.0);
                (content, 0.0)
            }
        };

        let past_initial = elapsed_ms >= 32.0;
        let close_enough = past_initial
            && (w - self.to.width_dip).abs() < SETTLE_EPSILON_DIP
            && (h - self.to.height_dip).abs() < SETTLE_EPSILON_DIP;
        if t_norm >= 1.0 || close_enough {
            self.current = self.to;
            (self.to, true)
        } else {
            let frame = AnimFrame {
                width_dip: w.max(COLLAPSED_IDLE_W_DIP * 0.8),
                height_dip: h.max(COLLAPSED_H_DIP),
                radius_dip: r,
                content_opacity,
                peek_label_opacity,
            };
            self.current = frame;
            (frame, false)
        }
    }
}

/// Analytical underdamped step response from 0 to 1.
pub fn underdamped_spring(t: f32, omega: f32, zeta: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    let wd = omega * (1.0 - zeta * zeta).sqrt();
    let decay = (-zeta * omega * t).exp();
    let cos_part = (wd * t).cos();
    let sin_part = (zeta * omega / wd) * (wd * t).sin();
    1.0 - decay * (cos_part + sin_part)
}

/// Analytical critically damped step response from 0 to 1 (zero overshoot).
pub fn critically_damped_spring(t: f32, omega: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    let wt = omega * t;
    1.0 - (-wt).exp() * (1.0 + wt)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn peek_expand_stagger_and_overshoot_bounds() {
        let t0 = Instant::now();
        let idle = AnimFrame::idle_collapsed(false);
        let mut anim = MorphAnim::start(t0, AnimKind::PeekExpand, idle, AnimFrame::HOVER_PEEK);

        let (f0, s0) = anim.sample(t0);
        assert!(!s0);
        assert!((f0.width_dip - COLLAPSED_IDLE_W_DIP).abs() < 0.01);
        assert_eq!(f0.peek_label_opacity, 0.0);

        let mut max_w = 0.0_f32;
        for ms in (5..=135).step_by(5) {
            let (f, _) = anim.sample(t0 + Duration::from_millis(ms));
            if f.width_dip < PEEK_LABEL_REVEAL_W_DIP {
                assert_eq!(f.peek_label_opacity, 0.0);
            }
            max_w = max_w.max(f.width_dip);
        }
        assert!(max_w <= HOVER_PEEK_WIN_W_DIP);
        assert!((max_w - HOVER_PEEK_W_DIP) / (HOVER_PEEK_W_DIP - COLLAPSED_IDLE_W_DIP) <= 0.025);

        let (fend, settled) = anim.sample(t0 + Duration::from_millis(135));
        assert!(settled);
        assert_eq!(fend, AnimFrame::HOVER_PEEK);
    }

    #[test]
    fn peek_shrink_fades_label_early_with_zero_bounce() {
        let t0 = Instant::now();
        let idle = AnimFrame::idle_collapsed(false);
        let mut anim = MorphAnim::start(t0, AnimKind::PeekShrink, AnimFrame::HOVER_PEEK, idle);

        let (f_after_35, _) = anim.sample(t0 + Duration::from_millis(60));
        assert_eq!(f_after_35.peek_label_opacity, 0.0);

        for ms in (10..=160).step_by(10) {
            let (f, _) = anim.sample(t0 + Duration::from_millis(ms));
            assert!(f.width_dip >= COLLAPSED_IDLE_W_DIP - 0.01);
        }

        let (fend, settled) = anim.sample(t0 + Duration::from_millis(160));
        assert!(settled);
        assert_eq!(fend, idle);
    }

    #[test]
    fn card_expand_fits_swap_chain_and_settles() {
        let t0 = Instant::now();
        let mut anim = MorphAnim::start(
            t0,
            AnimKind::CardExpand,
            AnimFrame::HOVER_PEEK,
            AnimFrame::EXPANDED,
        );
        let mut max_w = 0.0_f32;
        let mut max_h = 0.0_f32;
        for ms in (10..=185).step_by(10) {
            let (f, _) = anim.sample(t0 + Duration::from_millis(ms));
            max_w = max_w.max(f.width_dip);
            max_h = max_h.max(f.height_dip);
        }
        assert!(max_w <= SWAP_W_DIP && max_h <= SWAP_H_DIP);
        let (fend, settled) = anim.sample(t0 + Duration::from_millis(185));
        assert!(settled);
        assert_eq!(fend, AnimFrame::EXPANDED);
    }

    #[test]
    fn lyrics_pill_width_matches_card_and_fits_swap_chain() {
        const { assert!(COLLAPSED_LYRICS_W_DIP <= SWAP_W_DIP) };
        assert_eq!(COLLAPSED_LYRICS_W_DIP, 420.0);
        assert_eq!(AnimFrame::lyrics_collapsed().width_dip, 420.0);
    }
}
