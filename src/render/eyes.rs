use std::time::Instant;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1Factory1, ID2D1SolidColorBrush, ID2D1StrokeStyle,
    D2D1_QUADRATIC_BEZIER_SEGMENT, D2D1_ROUNDED_RECT,
};

use crate::modules::pomodoro::PomodoroEyeCue;

pub const EYE_W_DIP: f32 = 5.0;
pub const EYE_H_DIP: f32 = 8.0;
pub const EYE_R_DIP: f32 = 2.5;
pub const EYE_GAP_DIP: f32 = 5.0;
pub const BLINK_MIN_H_DIP: f32 = 1.5;

pub const EYE_BLINK_DELAY_MS: u32 = 4_000;
pub const EYE_SLEEP_DELAY_MS: u32 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleStyle {
    Compact,
    Hairline,
    AutoHide,
}

impl IdleStyle {
    pub fn from_config_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "hairline" => Self::Hairline,
            "auto_hide" | "autohide" | "auto-hide" => Self::AutoHide,
            _ => Self::Compact,
        }
    }

    pub fn as_config_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Hairline => "hairline",
            Self::AutoHide => "auto_hide",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CollapsedVisualState {
    #[default]
    Compact,
    Hairline,
    AutoHidden,
}

/// Deterministic discrete OLED pixel shift (-2, 0, +2 px) with zero periodic timers.
#[derive(Clone, Copy, Debug, Default)]
pub struct PixelShift {
    step: u8,
}

impl PixelShift {
    pub fn next_offset_px(&mut self, enabled: bool) -> i32 {
        if !enabled {
            return 0;
        }
        let offset = match self.step % 3 {
            0 => -2,
            1 => 0,
            _ => 2,
        };
        self.step = (self.step + 1) % 3;
        offset
    }
}

/// Pure helper governing one-shot IDT_IDLE_STYLE transitions.
pub fn should_arm_oled_idle(style: IdleStyle, hovered: bool, pomo: PomodoroEyeCue) -> bool {
    style != IdleStyle::Compact && !hovered && pomo == PomodoroEyeCue::None
}

pub fn oled_idle_target(
    style: IdleStyle,
    hovered: bool,
    pomo: PomodoroEyeCue,
) -> Option<CollapsedVisualState> {
    if !should_arm_oled_idle(style, hovered, pomo) {
        return None;
    }
    match style {
        IdleStyle::Compact => None,
        IdleStyle::Hairline => Some(CollapsedVisualState::Hairline),
        IdleStyle::AutoHide => Some(CollapsedVisualState::AutoHidden),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EyeVisual {
    /// Default awake state: 5x8 DIP capsules in text.primary (#F4F4F6).
    Open,
    /// Animated vertical blink preserving active mood color (Focus keeps #F97316).
    Blink { openness: f32, focus_mood: bool },
    /// Two upward quadratic arcs (^ ^) in status.break (#22C55E).
    Happy,
    /// Steady awake capsules in status.focus (#F97316); suppresses Sleepy.
    Focus,
    /// Drooped ~5.5 DIP lines (~6 deg inward) in text.muted (#6E6E78).
    Sleepy,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EyeTimerOps {
    pub arm_blink_delay_4s: bool,
    pub arm_sleep_10s: bool,
    pub cancel_idle_timers: bool,
    pub start_blink_anim: bool,
    pub stop_blink_anim: bool,
    pub repaint: bool,
}

/// Pure Instant-based 200 ms blink curve:
/// 0..70 ms close (1.0 -> 0.0), 70..110 ms hold (0.0), 110..200 ms open (0.0 -> 1.0).
pub fn blink_openness_ms(elapsed_ms: f32) -> (f32, bool) {
    if elapsed_ms <= 0.0 {
        return (1.0, false);
    }
    if elapsed_ms < 70.0 {
        let t = (elapsed_ms / 70.0).clamp(0.0, 1.0);
        return ((1.0 - smoothstep(t)).clamp(0.0, 1.0), false);
    }
    if elapsed_ms < 110.0 {
        return (0.0, false);
    }
    if elapsed_ms < 200.0 {
        let t = ((elapsed_ms - 110.0) / 90.0).clamp(0.0, 1.0);
        return (smoothstep(t).clamp(0.0, 1.0), false);
    }
    (1.0, true)
}

fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

#[derive(Default)]
pub struct EyeController {
    sleepy: bool,
    hovered: bool,
    blink_start: Option<Instant>,
}

impl EyeController {
    pub fn is_blinking(&self) -> bool {
        self.blink_start.is_some()
    }

    #[cfg(test)]
    pub fn is_sleepy(&self) -> bool {
        self.sleepy
    }

    /// Advances active blink state; deterministically clears `blink_start` once elapsed >= 200 ms.
    pub fn tick_blink(&mut self, now: Instant) -> bool {
        let Some(start) = self.blink_start else {
            return false;
        };
        let elapsed_ms = now.duration_since(start).as_secs_f32() * 1000.0;
        let (_, done) = blink_openness_ms(elapsed_ms);
        if done {
            self.blink_start = None;
            false
        } else {
            true
        }
    }

    /// Resolves the current eye expression; returns `None` in hairline/auto_hide modes.
    pub fn visual(
        &self,
        now: Instant,
        idle_style: IdleStyle,
        pomo: PomodoroEyeCue,
    ) -> Option<EyeVisual> {
        if idle_style != IdleStyle::Compact {
            return None;
        }
        // Happy arcs during Break/Complete are never overridden by vertical capsule blink frames.
        if pomo == PomodoroEyeCue::BreakOrComplete {
            return Some(EyeVisual::Happy);
        }
        let focus_mood = pomo == PomodoroEyeCue::FocusRunning;
        if let Some(start) = self.blink_start {
            let elapsed_ms = now.duration_since(start).as_secs_f32() * 1000.0;
            let (openness, done) = blink_openness_ms(elapsed_ms);
            if !done {
                return Some(EyeVisual::Blink {
                    openness,
                    focus_mood,
                });
            }
        }
        if focus_mood {
            Some(EyeVisual::Focus)
        } else if self.sleepy {
            Some(EyeVisual::Sleepy)
        } else {
            Some(EyeVisual::Open)
        }
    }

    /// Fires on pointer entry transition (`!hovered -> hovered`): wakes Sleepy -> Open,
    /// cancels idle timers, and triggers one blink (preserving Focus color, skipping Happy arcs).
    pub fn on_hover_enter(
        &mut self,
        now: Instant,
        anim_enabled: bool,
        idle_style: IdleStyle,
        pomo: PomodoroEyeCue,
    ) -> EyeTimerOps {
        if self.hovered || idle_style != IdleStyle::Compact {
            return EyeTimerOps::default();
        }
        self.hovered = true;
        self.sleepy = false;

        if anim_enabled && pomo != PomodoroEyeCue::BreakOrComplete {
            self.blink_start = Some(now);
            EyeTimerOps {
                cancel_idle_timers: true,
                start_blink_anim: true,
                repaint: true,
                ..Default::default()
            }
        } else {
            self.blink_start = None;
            EyeTimerOps {
                cancel_idle_timers: true,
                repaint: true,
                ..Default::default()
            }
        }
    }

    /// Called on startup in Collapsed, hover-leave, collapse-settle, and when Pomodoro returns to None.
    pub fn on_collapsed_idle(
        &mut self,
        idle_style: IdleStyle,
        pomo: PomodoroEyeCue,
        anim_enabled: bool,
    ) -> EyeTimerOps {
        self.hovered = false;
        if idle_style != IdleStyle::Compact || pomo != PomodoroEyeCue::None {
            self.sleepy = false;
            return EyeTimerOps {
                cancel_idle_timers: true,
                repaint: true,
                ..Default::default()
            };
        }
        EyeTimerOps {
            arm_blink_delay_4s: anim_enabled,
            arm_sleep_10s: true,
            ..Default::default()
        }
    }

    /// One-shot handler for IDT_EYE_BLINK_DELAY (caller MUST KillTimer immediately on first tick).
    pub fn on_blink_delay_fired(
        &mut self,
        now: Instant,
        anim_enabled: bool,
        idle_style: IdleStyle,
        pomo: PomodoroEyeCue,
    ) -> EyeTimerOps {
        if self.hovered
            || self.sleepy
            || !anim_enabled
            || idle_style != IdleStyle::Compact
            || pomo != PomodoroEyeCue::None
        {
            return EyeTimerOps::default();
        }
        self.blink_start = Some(now);
        EyeTimerOps {
            start_blink_anim: true,
            repaint: true,
            ..Default::default()
        }
    }

    /// One-shot handler for IDT_EYE_SLEEP (caller MUST KillTimer immediately on first tick).
    pub fn on_sleep_fired(&mut self, idle_style: IdleStyle, pomo: PomodoroEyeCue) -> EyeTimerOps {
        if self.hovered || idle_style != IdleStyle::Compact || pomo != PomodoroEyeCue::None {
            return EyeTimerOps::default();
        }
        self.blink_start = None;
        self.sleepy = true;
        EyeTimerOps {
            stop_blink_anim: true,
            repaint: true,
            ..Default::default()
        }
    }

    /// Mandatory teardown on Expanded, Disabled, FullscreenHidden, and WM_DESTROY.
    pub fn cancel_all(&mut self) -> EyeTimerOps {
        self.hovered = false;
        self.blink_start = None;
        EyeTimerOps {
            cancel_idle_timers: true,
            stop_blink_anim: true,
            ..Default::default()
        }
    }
}

/// Renders the 15x8 DIP eye cluster vertically centered inside the collapsed pill.
///
/// # Safety
/// Must be called between `BeginDraw` and `EndDraw` on the UI thread.
#[allow(clippy::too_many_arguments)]
pub unsafe fn draw_eyes(
    ctx: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    brush: &ID2D1SolidColorBrush,
    round_stroke: &ID2D1StrokeStyle,
    visual: EyeVisual,
    left_edge_dip: f32,
    center_y_dip: f32,
    opacity: f32,
) {
    let left_cx = left_edge_dip + EYE_W_DIP * 0.5;
    let right_cx = left_edge_dip + EYE_W_DIP + EYE_GAP_DIP + EYE_W_DIP * 0.5;

    match visual {
        EyeVisual::Open => {
            brush.SetColor(&rgba_f(0xF4, 0xF4, 0xF6, opacity));
            draw_capsule(ctx, brush, left_cx, center_y_dip, EYE_H_DIP);
            draw_capsule(ctx, brush, right_cx, center_y_dip, EYE_H_DIP);
        }
        EyeVisual::Focus => {
            brush.SetColor(&rgba_f(0xF9, 0x73, 0x16, opacity));
            draw_capsule(ctx, brush, left_cx, center_y_dip, EYE_H_DIP);
            draw_capsule(ctx, brush, right_cx, center_y_dip, EYE_H_DIP);
        }
        EyeVisual::Blink {
            openness,
            focus_mood,
        } => {
            if focus_mood {
                brush.SetColor(&rgba_f(0xF9, 0x73, 0x16, opacity));
            } else {
                brush.SetColor(&rgba_f(0xF4, 0xF4, 0xF6, opacity));
            }
            let h = BLINK_MIN_H_DIP + (EYE_H_DIP - BLINK_MIN_H_DIP) * openness.clamp(0.0, 1.0);
            draw_capsule(ctx, brush, left_cx, center_y_dip, h);
            draw_capsule(ctx, brush, right_cx, center_y_dip, h);
        }
        EyeVisual::Happy => {
            brush.SetColor(&rgba_f(0x22, 0xC5, 0x5E, opacity));
            draw_happy_arc(ctx, factory, brush, round_stroke, left_cx, center_y_dip);
            draw_happy_arc(ctx, factory, brush, round_stroke, right_cx, center_y_dip);
        }
        EyeVisual::Sleepy => {
            // ~5.5 DIP wide lines tilted ~6 deg inward-down (half-width 2.75, dy = +/-0.29 DIP).
            brush.SetColor(&rgba_f(0x6E, 0x6E, 0x78, opacity));
            ctx.DrawLine(
                Vector2 {
                    x: left_cx - 2.75,
                    y: center_y_dip - 0.29,
                },
                Vector2 {
                    x: left_cx + 2.75,
                    y: center_y_dip + 0.29,
                },
                brush,
                1.5,
                round_stroke,
            );
            ctx.DrawLine(
                Vector2 {
                    x: right_cx - 2.75,
                    y: center_y_dip + 0.29,
                },
                Vector2 {
                    x: right_cx + 2.75,
                    y: center_y_dip - 0.29,
                },
                brush,
                1.5,
                round_stroke,
            );
        }
    }
}

unsafe fn draw_capsule(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    height_dip: f32,
) {
    let hw = EYE_W_DIP * 0.5;
    let hh = height_dip * 0.5;
    let r = EYE_R_DIP.min(hh);
    let rect = D2D1_ROUNDED_RECT {
        rect: windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
            left: cx - hw,
            top: cy - hh,
            right: cx + hw,
            bottom: cy + hh,
        },
        radiusX: r,
        radiusY: r,
    };
    ctx.FillRoundedRectangle(&rect, brush);
}

unsafe fn draw_happy_arc(
    ctx: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    brush: &ID2D1SolidColorBrush,
    round_stroke: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
) {
    let Ok(geo) = factory.CreatePathGeometry() else {
        return;
    };
    let Ok(sink) = geo.Open() else {
        return;
    };
    sink.BeginFigure(
        Vector2 {
            x: cx - 2.8,
            y: cy + 1.6,
        },
        D2D1_FIGURE_BEGIN_HOLLOW,
    );
    sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
        point1: Vector2 { x: cx, y: cy - 3.6 },
        point2: Vector2 {
            x: cx + 2.8,
            y: cy + 1.6,
        },
    });
    sink.EndFigure(D2D1_FIGURE_END_OPEN);
    if sink.Close().is_ok() {
        ctx.DrawGeometry(&geo, brush, 1.8, round_stroke);
    }
}

fn rgba_f(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn blink_curve_matches_spec_timestamps() {
        let (o0, d0) = blink_openness_ms(0.0);
        assert!((o0 - 1.0).abs() < 1e-4 && !d0);

        let (o35, d35) = blink_openness_ms(35.0);
        assert!((o35 - 0.5).abs() < 0.01 && !d35);

        let (o70, d70) = blink_openness_ms(70.0);
        assert!((o70 - 0.0).abs() < 1e-4 && !d70);

        let (o90, d90) = blink_openness_ms(90.0);
        assert!((o90 - 0.0).abs() < 1e-4 && !d90);

        let (o110, d110) = blink_openness_ms(110.0);
        assert!((o110 - 0.0).abs() < 1e-4 && !d110);

        let (o155, d155) = blink_openness_ms(155.0);
        assert!((o155 - 0.5).abs() < 0.01 && !d155);

        let (o200, d200) = blink_openness_ms(200.0);
        assert!((o200 - 1.0).abs() < 1e-4 && d200);

        let (o250, d250) = blink_openness_ms(250.0);
        assert!((o250 - 1.0).abs() < 1e-4 && d250);
    }

    #[test]
    fn eye_lifecycle_idle_blink_sleep_and_hover_wake() {
        let t0 = Instant::now();
        let mut eyes = EyeController::default();

        // Startup collapsed idle arms both 4s blink and 10s sleep.
        let ops = eyes.on_collapsed_idle(IdleStyle::Compact, PomodoroEyeCue::None, true);
        assert!(ops.arm_blink_delay_4s && ops.arm_sleep_10s);
        assert_eq!(
            eyes.visual(t0, IdleStyle::Compact, PomodoroEyeCue::None),
            Some(EyeVisual::Open)
        );

        // 4s blink starts and clears at 200ms via tick_blink.
        let bops = eyes.on_blink_delay_fired(t0, true, IdleStyle::Compact, PomodoroEyeCue::None);
        assert!(bops.start_blink_anim && eyes.is_blinking());
        assert!(eyes.tick_blink(t0 + Duration::from_millis(80)));
        assert!(!eyes.tick_blink(t0 + Duration::from_millis(200)));
        assert!(!eyes.is_blinking());

        // 10s sleep enters Sleepy and cancels blink anim.
        let sops = eyes.on_sleep_fired(IdleStyle::Compact, PomodoroEyeCue::None);
        assert!(sops.stop_blink_anim && sops.repaint && eyes.is_sleepy());
        assert_eq!(
            eyes.visual(t0, IdleStyle::Compact, PomodoroEyeCue::None),
            Some(EyeVisual::Sleepy)
        );

        // Hover wakes Sleepy -> Open and triggers exactly 1 blink.
        let hops = eyes.on_hover_enter(t0, true, IdleStyle::Compact, PomodoroEyeCue::None);
        assert!(hops.cancel_idle_timers && hops.start_blink_anim && !eyes.is_sleepy());
        let hops2 = eyes.on_hover_enter(t0, true, IdleStyle::Compact, PomodoroEyeCue::None);
        assert!(!hops2.start_blink_anim);
    }

    #[test]
    fn pomodoro_moods_reduced_motion_and_suppression() {
        let t0 = Instant::now();
        let mut eyes = EyeController::default();

        // Focus keeps Focus mood color during hover blink and suppresses Sleepy.
        let fops = eyes.on_hover_enter(t0, true, IdleStyle::Compact, PomodoroEyeCue::FocusRunning);
        assert!(fops.start_blink_anim);
        assert!(matches!(
            eyes.visual(
                t0 + Duration::from_millis(80),
                IdleStyle::Compact,
                PomodoroEyeCue::FocusRunning
            ),
            Some(EyeVisual::Blink {
                focus_mood: true,
                ..
            })
        ));
        assert!(
            !eyes
                .on_sleep_fired(IdleStyle::Compact, PomodoroEyeCue::FocusRunning)
                .repaint
        );

        // Happy arcs never get overridden by capsule blink.
        let _ = eyes.cancel_all();
        let hops = eyes.on_hover_enter(
            t0,
            true,
            IdleStyle::Compact,
            PomodoroEyeCue::BreakOrComplete,
        );
        assert!(!hops.start_blink_anim);
        assert_eq!(
            eyes.visual(t0, IdleStyle::Compact, PomodoroEyeCue::BreakOrComplete),
            Some(EyeVisual::Happy)
        );

        // Hairline / AutoHide suppress eyes completely.
        assert_eq!(
            eyes.visual(t0, IdleStyle::Hairline, PomodoroEyeCue::None),
            None
        );
        assert_eq!(
            eyes.visual(t0, IdleStyle::AutoHide, PomodoroEyeCue::None),
            None
        );

        // Reduced motion skips blink delay but still arms 10s Sleepy.
        let rops = eyes.on_collapsed_idle(IdleStyle::Compact, PomodoroEyeCue::None, false);
        assert!(!rops.arm_blink_delay_4s && rops.arm_sleep_10s);

        // Cancel clears blink and idle timers.
        let cops = eyes.cancel_all();
        assert!(cops.cancel_idle_timers && cops.stop_blink_anim && !eyes.is_blinking());
    }

    #[test]
    fn oled_idle_modes_and_pixel_shift_cycle() {
        assert!(!should_arm_oled_idle(
            IdleStyle::Compact,
            false,
            PomodoroEyeCue::None
        ));
        assert!(should_arm_oled_idle(
            IdleStyle::Hairline,
            false,
            PomodoroEyeCue::None
        ));
        assert!(!should_arm_oled_idle(
            IdleStyle::Hairline,
            true,
            PomodoroEyeCue::None
        ));
        assert!(!should_arm_oled_idle(
            IdleStyle::AutoHide,
            false,
            PomodoroEyeCue::FocusRunning
        ));

        assert_eq!(
            oled_idle_target(IdleStyle::Hairline, false, PomodoroEyeCue::None),
            Some(CollapsedVisualState::Hairline)
        );
        assert_eq!(
            oled_idle_target(IdleStyle::AutoHide, false, PomodoroEyeCue::None),
            Some(CollapsedVisualState::AutoHidden)
        );
        assert_eq!(
            oled_idle_target(IdleStyle::Compact, false, PomodoroEyeCue::None),
            None
        );

        let mut shift = PixelShift::default();
        assert_eq!(shift.next_offset_px(false), 0);
        assert_eq!(shift.next_offset_px(true), -2);
        assert_eq!(shift.next_offset_px(true), 0);
        assert_eq!(shift.next_offset_px(true), 2);
        assert_eq!(shift.next_offset_px(true), -2);
    }
}
