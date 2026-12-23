use std::time::Instant;

use windows::Win32::Graphics::Direct2D::{ID2D1DeviceContext, ID2D1SolidColorBrush};
use windows::Win32::Graphics::DirectWrite::{IDWriteFactory, IDWriteTextFormat, IDWriteTypography};

use super::{draw_tabular_text, draw_text, rgba, DipRect};
use crate::modules::pomodoro::{PomodoroPhase, PomodoroState, PRESETS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PomodoroAction {
    Phase(PomodoroPhase),
    StartPause,
    Reset,
    Preset(usize),
}

pub struct PomodoroHitZones {
    pub phases: [(PomodoroPhase, DipRect); 3],
    pub start_pause: DipRect,
    pub reset: DipRect,
    pub presets: [(usize, DipRect); 3],
}

impl PomodoroHitZones {
    pub fn compute() -> Self {
        let phase_w = 72.0;
        let phase_gap = 6.0;
        let phase_start = (420.0 - (phase_w * 3.0 + phase_gap * 2.0)) * 0.5;
        let phases = [
            (
                PomodoroPhase::Focus,
                DipRect::new(phase_start, 72.0, phase_w, 28.0),
            ),
            (
                PomodoroPhase::ShortBreak,
                DipRect::new(phase_start + phase_w + phase_gap, 72.0, phase_w, 28.0),
            ),
            (
                PomodoroPhase::LongBreak,
                DipRect::new(
                    phase_start + (phase_w + phase_gap) * 2.0,
                    72.0,
                    phase_w,
                    28.0,
                ),
            ),
        ];

        let start_pause = DipRect::new(112.0, 194.0, 114.0, 32.0);
        let reset = DipRect::new(236.0, 194.0, 72.0, 32.0);

        let pw = 56.0;
        let pgap = 8.0;
        let pstart = (420.0 - (pw * 3.0 + pgap * 2.0)) * 0.5;
        let presets = [
            (0, DipRect::new(pstart, 244.0, pw, 26.0)),
            (1, DipRect::new(pstart + pw + pgap, 244.0, pw, 26.0)),
            (2, DipRect::new(pstart + (pw + pgap) * 2.0, 244.0, pw, 26.0)),
        ];

        Self {
            phases,
            start_pause,
            reset,
            presets,
        }
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<PomodoroAction> {
        for (phase, rect) in self.phases {
            if rect.contains(x, y) {
                return Some(PomodoroAction::Phase(phase));
            }
        }
        if self.start_pause.contains(x, y) {
            return Some(PomodoroAction::StartPause);
        }
        if self.reset.contains(x, y) {
            return Some(PomodoroAction::Reset);
        }
        for (idx, rect) in self.presets {
            if rect.contains(x, y) {
                return Some(PomodoroAction::Preset(idx));
            }
        }
        None
    }
}

/// Renders Tab 1 (Pomodoro Focus Timer).
///
/// # Safety
/// Must be called between `BeginDraw` and `EndDraw` on the UI thread.
#[allow(clippy::too_many_arguments)]
pub unsafe fn draw(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    typography: &IDWriteTypography,
    brush: &ID2D1SolidColorBrush,
    display_fmt: &IDWriteTextFormat,
    tab_fmt: &IDWriteTextFormat,
    caption_fmt: &IDWriteTextFormat,
    state: &PomodoroState,
    zones: &PomodoroHitZones,
    hovered: Option<PomodoroAction>,
    now: Instant,
    alpha: f32,
) {
    let accent = match state.phase {
        PomodoroPhase::Focus => rgba(0xF9, 0x73, 0x16, alpha),
        PomodoroPhase::ShortBreak | PomodoroPhase::LongBreak => rgba(0x22, 0xC5, 0x5E, alpha),
    };

    // Phase selector chips.
    for (phase, rect) in zones.phases {
        let active = phase == state.phase;
        let is_hover = hovered == Some(PomodoroAction::Phase(phase));
        if active {
            brush.SetColor(&rgba(255, 255, 255, 0.14 * alpha));
            ctx.FillRoundedRectangle(&rect.to_rounded(8.0), brush);
        } else if is_hover {
            brush.SetColor(&rgba(255, 255, 255, 0.08 * alpha));
            ctx.FillRoundedRectangle(&rect.to_rounded(8.0), brush);
        }
        brush.SetColor(&if active {
            rgba(244, 244, 246, alpha)
        } else {
            rgba(168, 168, 179, alpha)
        });
        draw_text(ctx, brush, phase.label(), rect, tab_fmt);
    }

    // Countdown display (40 DIP tabular numerals).
    let timer_rect = DipRect::new(60.0, 112.0, 300.0, 50.0);
    if state.is_completed() {
        brush.SetColor(&rgba(0x22, 0xC5, 0x5E, alpha));
        draw_text(ctx, brush, "Done", timer_rect, display_fmt);
    } else {
        brush.SetColor(&rgba(244, 244, 246, alpha));
        let label = state.format_mm_ss(now);
        draw_tabular_text(
            ctx,
            dwrite,
            typography,
            brush,
            &label,
            timer_rect,
            display_fmt,
        );
    }

    // Crisp horizontal progress track.
    let track = DipRect::new(86.0, 172.0, 248.0, 5.0);
    brush.SetColor(&rgba(255, 255, 255, 0.10 * alpha));
    ctx.FillRoundedRectangle(&track.to_rounded(2.5), brush);

    let progress = if state.is_completed() {
        1.0
    } else {
        state.progress(now)
    };
    if progress > 0.005 {
        let fill_w = (track.width() * progress).max(5.0);
        let fill = DipRect::new(track.left, track.top, fill_w, 5.0);
        brush.SetColor(&accent);
        ctx.FillRoundedRectangle(&fill.to_rounded(2.5), brush);
    }

    // Primary Start/Pause/Next button.
    let primary_label = if state.is_completed() {
        "Start next"
    } else if state.is_running() {
        "Pause"
    } else {
        "Start"
    };
    let sp_hover = hovered == Some(PomodoroAction::StartPause);
    brush.SetColor(&if state.is_completed() {
        rgba(
            0x22,
            0xC5,
            0x5E,
            if sp_hover { 1.0 * alpha } else { 0.88 * alpha },
        )
    } else if state.phase == PomodoroPhase::Focus {
        rgba(
            0xF9,
            0x73,
            0x16,
            if sp_hover { 1.0 * alpha } else { 0.88 * alpha },
        )
    } else {
        rgba(
            0x22,
            0xC5,
            0x5E,
            if sp_hover { 1.0 * alpha } else { 0.88 * alpha },
        )
    });
    ctx.FillRoundedRectangle(&zones.start_pause.to_rounded(9.0), brush);
    brush.SetColor(&rgba(16, 16, 20, alpha));
    draw_text(ctx, brush, primary_label, zones.start_pause, tab_fmt);

    // Secondary Reset button.
    let rst_hover = hovered == Some(PomodoroAction::Reset);
    brush.SetColor(&rgba(
        255,
        255,
        255,
        if rst_hover {
            0.12 * alpha
        } else {
            0.07 * alpha
        },
    ));
    ctx.FillRoundedRectangle(&zones.reset.to_rounded(9.0), brush);
    brush.SetColor(&rgba(244, 244, 246, alpha));
    draw_text(ctx, brush, "Reset", zones.reset, tab_fmt);

    // Bottom preset chips.
    for (idx, rect) in zones.presets {
        let active = idx == state.preset_idx;
        let is_hover = hovered == Some(PomodoroAction::Preset(idx));
        brush.SetColor(&rgba(
            255,
            255,
            255,
            if active {
                0.14 * alpha
            } else if is_hover {
                0.08 * alpha
            } else {
                0.04 * alpha
            },
        ));
        ctx.FillRoundedRectangle(&rect.to_rounded(7.0), brush);
        brush.SetColor(&if active {
            rgba(244, 244, 246, alpha)
        } else {
            rgba(168, 168, 179, alpha)
        });
        draw_text(ctx, brush, PRESETS[idx].label, rect, caption_fmt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_zones_map_actions_cleanly() {
        let z = PomodoroHitZones::compute();
        assert_eq!(
            z.hit_test(z.start_pause.left + 10.0, z.start_pause.top + 10.0),
            Some(PomodoroAction::StartPause)
        );
        assert_eq!(
            z.hit_test(z.reset.left + 10.0, z.reset.top + 10.0),
            Some(PomodoroAction::Reset)
        );
        assert_eq!(
            z.hit_test(z.presets[1].1.left + 10.0, z.presets[1].1.top + 10.0),
            Some(PomodoroAction::Preset(1))
        );
    }
}
