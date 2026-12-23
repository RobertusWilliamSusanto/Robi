use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::{ID2D1DeviceContext, ID2D1SolidColorBrush, D2D1_ELLIPSE};
use windows::Win32::Graphics::DirectWrite::{IDWriteFactory, IDWriteTextFormat, IDWriteTypography};

use super::{draw_tabular_text, draw_text, rgba, DipRect};
use crate::modules::brightness::BrightnessState;
use crate::win32::display::BrightnessBackend;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrightnessAction {
    CycleMonitor,
    Slider,
    Preset(u8),
}

pub struct BrightnessHitZones {
    pub cycle_btn: DipRect,
    pub slider_track: DipRect,
    pub slider_hit: DipRect,
    pub presets: [(u8, DipRect); 4],
}

impl BrightnessHitZones {
    pub fn compute() -> Self {
        let cycle_btn = DipRect::new(330.0, 82.0, 68.0, 26.0);
        let slider_track = DipRect::new(26.0, 148.0, 294.0, 6.0);
        let slider_hit = DipRect::new(20.0, 134.0, 306.0, 34.0);
        let values = [20u8, 50, 80, 100];
        let mut presets = [(0u8, DipRect::new(0.0, 0.0, 0.0, 0.0)); 4];
        for (i, &v) in values.iter().enumerate() {
            presets[i] = (v, DipRect::new(26.0 + i as f32 * 94.0, 198.0, 84.0, 28.0));
        }
        Self {
            cycle_btn,
            slider_track,
            slider_hit,
            presets,
        }
    }

    pub fn pct_from_x(&self, x_dip: f32) -> u8 {
        let t = ((x_dip - self.slider_track.left) / self.slider_track.width()).clamp(0.0, 1.0);
        (t * 100.0).round() as u8
    }

    pub fn hit_test(&self, x: f32, y: f32, can_cycle: bool) -> Option<BrightnessAction> {
        if can_cycle && self.cycle_btn.contains(x, y) {
            return Some(BrightnessAction::CycleMonitor);
        }
        if self.slider_hit.contains(x, y) {
            return Some(BrightnessAction::Slider);
        }
        for (pct, rect) in self.presets {
            if rect.contains(x, y) {
                return Some(BrightnessAction::Preset(pct));
            }
        }
        None
    }
}

/// Renders Tab 3 (Dual-Backend Display Brightness).
///
/// # Safety
/// Must be called between `BeginDraw` and `EndDraw` on the UI thread.
#[allow(clippy::too_many_arguments)]
pub unsafe fn draw(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    typography: &IDWriteTypography,
    brush: &ID2D1SolidColorBrush,
    heading_fmt: &IDWriteTextFormat,
    body_fmt: &IDWriteTextFormat,
    tab_fmt: &IDWriteTextFormat,
    caption_fmt: &IDWriteTextFormat,
    state: &BrightnessState,
    zones: &BrightnessHitZones,
    hovered: Option<BrightnessAction>,
    alpha: f32,
) {
    let mon = state.current_monitor();
    let can_cycle = state.monitors.len() > 1;
    let supported =
        mon.is_some_and(|m| m.backend != BrightnessBackend::Unsupported && m.percent.is_some());

    // Monitor header label + backend badge.
    let name = mon
        .map(|m| m.friendly_name.as_str())
        .unwrap_or(if state.loading {
            "Detecting display..."
        } else {
            "No display detected"
        });
    let badge_text = mon.map(|m| m.backend.badge()).unwrap_or("...");

    brush.SetColor(&rgba(244, 244, 246, alpha));
    draw_text(
        ctx,
        brush,
        name,
        DipRect::new(26.0, 82.0, 232.0, 26.0),
        body_fmt,
    );

    let badge = DipRect::new(266.0, 84.0, 48.0, 22.0);
    brush.SetColor(&rgba(255, 255, 255, 0.08 * alpha));
    ctx.FillRoundedRectangle(&badge.to_rounded(6.0), brush);
    brush.SetColor(&rgba(168, 168, 179, alpha));
    draw_text(ctx, brush, badge_text, badge, caption_fmt);

    if can_cycle {
        let is_hover = hovered == Some(BrightnessAction::CycleMonitor);
        brush.SetColor(&rgba(
            255,
            255,
            255,
            if is_hover { 0.14 * alpha } else { 0.08 * alpha },
        ));
        ctx.FillRoundedRectangle(&zones.cycle_btn.to_rounded(7.0), brush);
        brush.SetColor(&rgba(244, 244, 246, alpha));
        draw_text(ctx, brush, "Switch", zones.cycle_btn, caption_fmt);
    }

    // Slider track and thumb.
    let pct = mon.and_then(|m| m.percent).unwrap_or(0);
    let track = zones.slider_track;
    brush.SetColor(&rgba(
        255,
        255,
        255,
        if supported {
            0.12 * alpha
        } else {
            0.06 * alpha
        },
    ));
    ctx.FillRoundedRectangle(&track.to_rounded(3.0), brush);

    if supported {
        let frac = (pct.min(100) as f32) / 100.0;
        let fill_w = (track.width() * frac).max(6.0);
        brush.SetColor(&rgba(0x4F, 0x9C, 0xF9, alpha));
        ctx.FillRoundedRectangle(
            &DipRect::new(track.left, track.top, fill_w, 6.0).to_rounded(3.0),
            brush,
        );

        let thumb_x = track.left + track.width() * frac;
        let thumb_y = track.top + 3.0;
        let thumb_r = if state.dragging || hovered == Some(BrightnessAction::Slider) {
            9.0
        } else {
            8.0
        };
        brush.SetColor(&rgba(244, 244, 246, alpha));
        ctx.FillEllipse(
            &D2D1_ELLIPSE {
                point: Vector2 {
                    x: thumb_x,
                    y: thumb_y,
                },
                radiusX: thumb_r,
                radiusY: thumb_r,
            },
            brush,
        );
    }

    // Right-aligned tabular percentage.
    let pct_text = if mon.and_then(|m| m.percent).is_some() {
        format!("{pct}%")
    } else {
        "--%".to_string()
    };
    brush.SetColor(&if supported {
        rgba(244, 244, 246, alpha)
    } else {
        rgba(110, 110, 120, alpha)
    });
    draw_tabular_text(
        ctx,
        dwrite,
        typography,
        brush,
        &pct_text,
        DipRect::new(334.0, 134.0, 68.0, 30.0),
        heading_fmt,
    );

    // Quick preset chips.
    for (val, rect) in zones.presets {
        let is_hover = hovered == Some(BrightnessAction::Preset(val));
        let active = supported && pct == val;
        brush.SetColor(&rgba(
            255,
            255,
            255,
            if !supported {
                0.03 * alpha
            } else if active {
                0.15 * alpha
            } else if is_hover {
                0.10 * alpha
            } else {
                0.06 * alpha
            },
        ));
        ctx.FillRoundedRectangle(&rect.to_rounded(8.0), brush);
        brush.SetColor(&if supported {
            rgba(244, 244, 246, alpha)
        } else {
            rgba(110, 110, 120, alpha)
        });
        draw_text(ctx, brush, &format!("{val}%"), rect, tab_fmt);
    }

    // Status or error banner footer.
    if let Some(msg) = &state.status_msg {
        let banner = DipRect::new(26.0, 246.0, 368.0, 28.0);
        brush.SetColor(&rgba(0xEA, 0xB3, 0x08, 0.14 * alpha));
        ctx.FillRoundedRectangle(&banner.to_rounded(8.0), brush);
        brush.SetColor(&rgba(0xEA, 0xB3, 0x08, alpha));
        draw_text(
            ctx,
            brush,
            msg,
            DipRect::new(36.0, 250.0, 348.0, 20.0),
            caption_fmt,
        );
    } else if state.pending_commit.is_some() {
        brush.SetColor(&rgba(168, 168, 179, alpha));
        draw_text(
            ctx,
            brush,
            "Applying...",
            DipRect::new(26.0, 252.0, 200.0, 18.0),
            caption_fmt,
        );
    } else {
        brush.SetColor(&rgba(110, 110, 120, alpha));
        draw_text(
            ctx,
            brush,
            "Debounced 65 ms off UI thread.",
            DipRect::new(26.0, 252.0, 300.0, 18.0),
            caption_fmt,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_pct_clamps_to_0_100() {
        let z = BrightnessHitZones::compute();
        assert_eq!(z.pct_from_x(0.0), 0);
        assert_eq!(z.pct_from_x(z.slider_track.left), 0);
        assert_eq!(
            z.pct_from_x(z.slider_track.left + z.slider_track.width() * 0.5),
            50
        );
        assert_eq!(z.pct_from_x(z.slider_track.right + 50.0), 100);
    }
}
