use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ELLIPSE,
};
use windows::Win32::Graphics::DirectWrite::{IDWriteFactory, IDWriteTextFormat, IDWriteTypography};

use super::{draw_tabular_text, draw_text, rgba, DipRect};
use crate::modules::brightness::BrightnessState;
use crate::modules::quick_controls::QuickControlsState;
use crate::win32::display::BrightnessBackend;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickAction {
    ToggleWifi,
    OpenWifiSettings,
    ToggleBluetooth,
    OpenBluetoothSettings,
    OpenAirplaneSettings,
    OpenEnergySaverSettings,
    OpenAccessibilitySettings,
    OpenStudioEffectsSettings,
    CycleMonitor,
    BrightnessSlider,
    ToggleMute,
    VolumeSlider,
    OpenVolumeMixer,
    OpenSystemSettings,
}

pub struct QuickHitZones {
    pub wifi_toggle: DipRect,
    pub wifi_more: DipRect,
    pub bt_toggle: DipRect,
    pub bt_more: DipRect,
    pub airplane: DipRect,
    pub energy_saver: DipRect,
    pub accessibility: DipRect,
    pub studio_effects: DipRect,
    pub bright_icon: DipRect,
    pub bright_track: DipRect,
    pub bright_hit: DipRect,
    pub mute_btn: DipRect,
    pub vol_track: DipRect,
    pub vol_hit: DipRect,
    pub mixer_btn: DipRect,
    pub settings_btn: DipRect,
}

impl QuickHitZones {
    pub fn compute() -> Self {
        // 3x2 horizontal compact tiles inside x = 14..406, y = 57..153.
        let col_x = [14.0_f32, 148.0, 282.0];
        let tile_w = 124.0_f32;
        let tile_h = 44.0_f32;
        let row1_y = 57.0_f32;
        let row2_y = 109.0_f32;

        Self {
            wifi_toggle: DipRect::new(col_x[0], row1_y, 94.0, tile_h),
            wifi_more: DipRect::new(col_x[0] + 94.0, row1_y, 30.0, tile_h),
            bt_toggle: DipRect::new(col_x[1], row1_y, 94.0, tile_h),
            bt_more: DipRect::new(col_x[1] + 94.0, row1_y, 30.0, tile_h),
            airplane: DipRect::new(col_x[2], row1_y, tile_w, tile_h),
            energy_saver: DipRect::new(col_x[0], row2_y, tile_w, tile_h),
            accessibility: DipRect::new(col_x[1], row2_y, tile_w, tile_h),
            studio_effects: DipRect::new(col_x[2], row2_y, tile_w, tile_h),
            // Brightness row (y = 161..193, 32 DIP height).
            bright_icon: DipRect::new(14.0, 163.0, 36.0, 28.0),
            bright_track: DipRect::new(58.0, 174.0, 278.0, 6.0),
            bright_hit: DipRect::new(54.0, 161.0, 286.0, 32.0),
            // Volume row (y = 200..232, 32 DIP height).
            mute_btn: DipRect::new(14.0, 202.0, 28.0, 28.0),
            vol_track: DipRect::new(58.0, 213.0, 260.0, 6.0),
            vol_hit: DipRect::new(54.0, 200.0, 268.0, 32.0),
            mixer_btn: DipRect::new(378.0, 202.0, 28.0, 28.0),
            // Footer settings gear (y = 254..282).
            settings_btn: DipRect::new(378.0, 254.0, 28.0, 28.0),
        }
    }

    pub fn brightness_pct_from_x(&self, x_dip: f32) -> u8 {
        pct_from_track(self.bright_track, x_dip)
    }

    pub fn volume_pct_from_x(&self, x_dip: f32) -> u8 {
        pct_from_track(self.vol_track, x_dip)
    }

    pub fn hit_test(&self, x: f32, y: f32, can_cycle_monitor: bool) -> Option<QuickAction> {
        if self.wifi_toggle.contains(x, y) {
            return Some(QuickAction::ToggleWifi);
        }
        if self.wifi_more.contains(x, y) {
            return Some(QuickAction::OpenWifiSettings);
        }
        if self.bt_toggle.contains(x, y) {
            return Some(QuickAction::ToggleBluetooth);
        }
        if self.bt_more.contains(x, y) {
            return Some(QuickAction::OpenBluetoothSettings);
        }
        if self.airplane.contains(x, y) {
            return Some(QuickAction::OpenAirplaneSettings);
        }
        if self.energy_saver.contains(x, y) {
            return Some(QuickAction::OpenEnergySaverSettings);
        }
        if self.accessibility.contains(x, y) {
            return Some(QuickAction::OpenAccessibilitySettings);
        }
        if self.studio_effects.contains(x, y) {
            return Some(QuickAction::OpenStudioEffectsSettings);
        }
        if can_cycle_monitor && self.bright_icon.contains(x, y) {
            return Some(QuickAction::CycleMonitor);
        }
        if self.bright_hit.contains(x, y) {
            return Some(QuickAction::BrightnessSlider);
        }
        if self.mute_btn.contains(x, y) {
            return Some(QuickAction::ToggleMute);
        }
        if self.vol_hit.contains(x, y) {
            return Some(QuickAction::VolumeSlider);
        }
        if self.mixer_btn.contains(x, y) {
            return Some(QuickAction::OpenVolumeMixer);
        }
        if self.settings_btn.contains(x, y) {
            return Some(QuickAction::OpenSystemSettings);
        }
        None
    }
}

fn pct_from_track(track: DipRect, x_dip: f32) -> u8 {
    let t = ((x_dip - track.left) / track.width()).clamp(0.0, 1.0);
    (t * 100.0).round() as u8
}

/// Renders Tab 3 (Quick Control Center) strictly inside y = 57..282.
///
/// # Safety
/// Must be called between `BeginDraw` and `EndDraw` on the UI thread.
#[allow(clippy::too_many_arguments)]
pub unsafe fn draw(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    typography: &IDWriteTypography,
    brush: &ID2D1SolidColorBrush,
    round_stroke: &ID2D1StrokeStyle,
    tab_fmt: &IDWriteTextFormat,
    body_fmt: &IDWriteTextFormat,
    caption_fmt: &IDWriteTextFormat,
    caption_center_fmt: &IDWriteTextFormat,
    quick: &QuickControlsState,
    bright: &BrightnessState,
    zones: &QuickHitZones,
    hovered: Option<QuickAction>,
    alpha: f32,
) {
    // 1. Wi-Fi split tile.
    let wifi_sub = if quick.is_wifi_busy() {
        "Updating..."
    } else if quick.radios_loading && !quick.wifi.available {
        "Checking..."
    } else if !quick.wifi.available {
        "Unavailable"
    } else if quick.wifi.on {
        quick.wifi.detail.as_deref().unwrap_or("Connected")
    } else {
        "Off"
    };
    draw_split_tile(
        ctx,
        brush,
        round_stroke,
        body_fmt,
        caption_fmt,
        caption_center_fmt,
        zones.wifi_toggle,
        zones.wifi_more,
        "W",
        "Wi-Fi",
        wifi_sub,
        quick.wifi.available && quick.wifi.on,
        quick.is_wifi_busy(),
        hovered == Some(QuickAction::ToggleWifi),
        hovered == Some(QuickAction::OpenWifiSettings),
        alpha,
    );

    // 2. Bluetooth split tile.
    let bt_sub = if quick.is_bt_busy() {
        "Updating..."
    } else if quick.radios_loading && !quick.bluetooth.available {
        "Checking..."
    } else if !quick.bluetooth.available {
        "Unavailable"
    } else if quick.bluetooth.on {
        quick.bluetooth.detail.as_deref().unwrap_or("On")
    } else {
        "Off"
    };
    draw_split_tile(
        ctx,
        brush,
        round_stroke,
        body_fmt,
        caption_fmt,
        caption_center_fmt,
        zones.bt_toggle,
        zones.bt_more,
        "B",
        "Bluetooth",
        bt_sub,
        quick.bluetooth.available && quick.bluetooth.on,
        quick.is_bt_busy(),
        hovered == Some(QuickAction::ToggleBluetooth),
        hovered == Some(QuickAction::OpenBluetoothSettings),
        alpha,
    );

    // 3. Airplane launcher.
    draw_launcher_tile(
        ctx,
        brush,
        body_fmt,
        caption_fmt,
        caption_center_fmt,
        zones.airplane,
        "A",
        "Airplane",
        "Settings",
        false,
        hovered == Some(QuickAction::OpenAirplaneSettings),
        alpha,
    );

    // 4. Energy Saver status + launcher.
    draw_launcher_tile(
        ctx,
        brush,
        body_fmt,
        caption_fmt,
        caption_center_fmt,
        zones.energy_saver,
        "E",
        "Energy",
        if quick.energy_saver { "On" } else { "Off" },
        quick.energy_saver,
        hovered == Some(QuickAction::OpenEnergySaverSettings),
        alpha,
    );

    // 5. Accessibility launcher.
    draw_launcher_tile(
        ctx,
        brush,
        body_fmt,
        caption_fmt,
        caption_center_fmt,
        zones.accessibility,
        "C",
        "Access",
        "Settings",
        false,
        hovered == Some(QuickAction::OpenAccessibilitySettings),
        alpha,
    );

    // 6. Studio Effects launcher.
    draw_launcher_tile(
        ctx,
        brush,
        body_fmt,
        caption_fmt,
        caption_center_fmt,
        zones.studio_effects,
        "S",
        "Studio",
        "Camera",
        false,
        hovered == Some(QuickAction::OpenStudioEffectsSettings),
        alpha,
    );

    // Brightness slider row.
    let mon = bright.current_monitor();
    let bright_supported =
        mon.is_some_and(|m| m.backend != BrightnessBackend::Unsupported && m.percent.is_some());
    let bright_pct = mon.and_then(|m| m.percent).unwrap_or(0);
    let can_cycle = bright.monitors.len() > 1;
    let icon_hover = can_cycle && hovered == Some(QuickAction::CycleMonitor);
    brush.SetColor(&rgba(
        255,
        255,
        255,
        if icon_hover {
            0.14 * alpha
        } else if can_cycle {
            0.08 * alpha
        } else {
            0.0
        },
    ));
    ctx.FillRoundedRectangle(&zones.bright_icon.to_rounded(7.0), brush);
    brush.SetColor(&if bright_supported {
        rgba(244, 244, 246, alpha)
    } else {
        rgba(110, 110, 120, alpha)
    });
    let mon_label = if can_cycle {
        format!("D{}", bright.selected_idx + 1)
    } else {
        "Br".to_string()
    };
    draw_text(
        ctx,
        brush,
        &mon_label,
        zones.bright_icon,
        caption_center_fmt,
    );

    draw_slider(
        ctx,
        brush,
        zones.bright_track,
        bright_pct,
        bright_supported,
        bright.dragging || hovered == Some(QuickAction::BrightnessSlider),
        rgba(0x4F, 0x9C, 0xF9, alpha),
        alpha,
    );

    let bright_text = if mon.and_then(|m| m.percent).is_some() {
        format!("{bright_pct}%")
    } else {
        "--%".to_string()
    };
    brush.SetColor(&if bright_supported {
        rgba(244, 244, 246, alpha)
    } else {
        rgba(110, 110, 120, alpha)
    });
    draw_tabular_text(
        ctx,
        dwrite,
        typography,
        brush,
        &bright_text,
        DipRect::new(344.0, 163.0, 60.0, 28.0),
        tab_fmt,
    );

    // Volume slider row.
    let vol_supported = quick.volume_pct.is_some();
    let vol_pct = quick.volume_pct.unwrap_or(0);
    let mute_hover = hovered == Some(QuickAction::ToggleMute);
    brush.SetColor(&rgba(
        255,
        255,
        255,
        if mute_hover {
            0.14 * alpha
        } else if quick.muted {
            0.10 * alpha
        } else {
            0.0
        },
    ));
    ctx.FillRoundedRectangle(&zones.mute_btn.to_rounded(7.0), brush);
    brush.SetColor(&if quick.muted {
        rgba(0xEF, 0x44, 0x44, alpha)
    } else {
        rgba(244, 244, 246, alpha)
    });
    draw_text(
        ctx,
        brush,
        if quick.muted { "M" } else { "V" },
        zones.mute_btn,
        caption_center_fmt,
    );

    let vol_accent = if quick.muted {
        rgba(110, 110, 120, alpha)
    } else {
        rgba(0x4F, 0x9C, 0xF9, alpha)
    };
    draw_slider(
        ctx,
        brush,
        zones.vol_track,
        vol_pct,
        vol_supported,
        quick.volume_dragging || hovered == Some(QuickAction::VolumeSlider),
        vol_accent,
        alpha,
    );

    let vol_text = if vol_supported {
        format!("{vol_pct}%")
    } else {
        "--%".to_string()
    };
    brush.SetColor(&if vol_supported && !quick.muted {
        rgba(244, 244, 246, alpha)
    } else {
        rgba(110, 110, 120, alpha)
    });
    draw_tabular_text(
        ctx,
        dwrite,
        typography,
        brush,
        &vol_text,
        DipRect::new(324.0, 202.0, 48.0, 28.0),
        tab_fmt,
    );

    let mixer_hover = hovered == Some(QuickAction::OpenVolumeMixer);
    brush.SetColor(&rgba(
        255,
        255,
        255,
        if mixer_hover {
            0.14 * alpha
        } else {
            0.06 * alpha
        },
    ));
    ctx.FillRoundedRectangle(&zones.mixer_btn.to_rounded(7.0), brush);
    brush.SetColor(&rgba(244, 244, 246, alpha));
    draw_text(ctx, brush, ">", zones.mixer_btn, caption_center_fmt);

    // Hairline divider before footer.
    brush.SetColor(&rgba(255, 255, 255, 0.08 * alpha));
    ctx.DrawLine(
        Vector2 { x: 14.0, y: 244.0 },
        Vector2 { x: 406.0, y: 244.0 },
        brush,
        1.0,
        None,
    );

    // Footer: transient inline notice replaces battery chip briefly to prevent overflow.
    if let Some(msg) = quick.status_msg.as_deref().or(bright.status_msg.as_deref()) {
        brush.SetColor(&rgba(0xEA, 0xB3, 0x08, alpha));
        draw_text(
            ctx,
            brush,
            msg,
            DipRect::new(14.0, 254.0, 354.0, 28.0),
            caption_fmt,
        );
    } else if let Some(bat) = quick.battery {
        let chip = DipRect::new(14.0, 256.0, 96.0, 24.0);
        brush.SetColor(&rgba(255, 255, 255, 0.07 * alpha));
        ctx.FillRoundedRectangle(&chip.to_rounded(7.0), brush);
        brush.SetColor(&if bat.energy_saver {
            rgba(0xEA, 0xB3, 0x08, alpha)
        } else {
            rgba(244, 244, 246, alpha)
        });
        let label = if bat.on_ac {
            format!("AC {}%", bat.percent)
        } else {
            format!("BAT {}%", bat.percent)
        };
        draw_text(ctx, brush, &label, chip, caption_center_fmt);
    }

    // Footer Settings gear button.
    let gear_hover = hovered == Some(QuickAction::OpenSystemSettings);
    brush.SetColor(&rgba(
        255,
        255,
        255,
        if gear_hover {
            0.14 * alpha
        } else {
            0.06 * alpha
        },
    ));
    ctx.FillRoundedRectangle(&zones.settings_btn.to_rounded(7.0), brush);
    brush.SetColor(&rgba(200, 200, 210, alpha));
    draw_text(ctx, brush, "*", zones.settings_btn, caption_center_fmt);
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_split_tile(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    round_stroke: &ID2D1StrokeStyle,
    body_fmt: &IDWriteTextFormat,
    caption_fmt: &IDWriteTextFormat,
    caption_center_fmt: &IDWriteTextFormat,
    left: DipRect,
    right: DipRect,
    icon: &str,
    title: &str,
    subtitle: &str,
    active: bool,
    busy: bool,
    left_hover: bool,
    right_hover: bool,
    alpha: f32,
) {
    let full = DipRect::new(left.left, left.top, left.width() + right.width(), 44.0);
    let base_fill = if active {
        rgba(
            0x4F,
            0x9C,
            0xF9,
            if busy { 0.18 * alpha } else { 0.28 * alpha },
        )
    } else {
        rgba(255, 255, 255, 0.07 * alpha)
    };
    brush.SetColor(&base_fill);
    ctx.FillRoundedRectangle(&full.to_rounded(10.0), brush);

    if left_hover {
        brush.SetColor(&rgba(255, 255, 255, 0.08 * alpha));
        ctx.FillRoundedRectangle(&left.to_rounded(10.0), brush);
    }
    if right_hover {
        brush.SetColor(&rgba(255, 255, 255, 0.12 * alpha));
        ctx.FillRoundedRectangle(&right.to_rounded(10.0), brush);
    }

    // Subtle divider between toggle and chevron.
    brush.SetColor(&rgba(255, 255, 255, 0.12 * alpha));
    ctx.DrawLine(
        Vector2 {
            x: right.left,
            y: left.top + 8.0,
        },
        Vector2 {
            x: right.left,
            y: left.bottom - 8.0,
        },
        brush,
        1.0,
        round_stroke,
    );

    // Compact icon badge + stacked label/sublabel.
    let badge = DipRect::new(left.left + 8.0, left.top + 11.0, 22.0, 22.0);
    brush.SetColor(&if active {
        rgba(0x4F, 0x9C, 0xF9, alpha)
    } else {
        rgba(255, 255, 255, 0.10 * alpha)
    });
    ctx.FillRoundedRectangle(&badge.to_rounded(6.0), brush);
    brush.SetColor(&rgba(244, 244, 246, alpha));
    draw_text(ctx, brush, icon, badge, caption_center_fmt);

    brush.SetColor(&rgba(244, 244, 246, alpha));
    draw_text(
        ctx,
        brush,
        title,
        DipRect::new(left.left + 35.0, left.top + 5.0, 56.0, 18.0),
        body_fmt,
    );
    brush.SetColor(&if active {
        rgba(220, 232, 250, alpha)
    } else {
        rgba(150, 150, 162, alpha)
    });
    draw_text(
        ctx,
        brush,
        subtitle,
        DipRect::new(left.left + 35.0, left.top + 22.0, 56.0, 16.0),
        caption_fmt,
    );

    brush.SetColor(&rgba(220, 220, 230, alpha));
    draw_text(ctx, brush, ">", right, caption_center_fmt);
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_launcher_tile(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    body_fmt: &IDWriteTextFormat,
    caption_fmt: &IDWriteTextFormat,
    caption_center_fmt: &IDWriteTextFormat,
    rect: DipRect,
    icon: &str,
    title: &str,
    subtitle: &str,
    active: bool,
    hovered: bool,
    alpha: f32,
) {
    let bg = if active {
        rgba(
            0xEA,
            0xB3,
            0x08,
            if hovered { 0.30 * alpha } else { 0.22 * alpha },
        )
    } else {
        rgba(
            255,
            255,
            255,
            if hovered { 0.12 * alpha } else { 0.07 * alpha },
        )
    };
    brush.SetColor(&bg);
    ctx.FillRoundedRectangle(&rect.to_rounded(10.0), brush);

    let badge = DipRect::new(rect.left + 8.0, rect.top + 11.0, 22.0, 22.0);
    brush.SetColor(&if active {
        rgba(0xEA, 0xB3, 0x08, alpha)
    } else {
        rgba(255, 255, 255, 0.10 * alpha)
    });
    ctx.FillRoundedRectangle(&badge.to_rounded(6.0), brush);
    brush.SetColor(&if active {
        rgba(16, 16, 20, alpha)
    } else {
        rgba(244, 244, 246, alpha)
    });
    draw_text(ctx, brush, icon, badge, caption_center_fmt);

    brush.SetColor(&rgba(244, 244, 246, alpha));
    draw_text(
        ctx,
        brush,
        title,
        DipRect::new(rect.left + 36.0, rect.top + 5.0, 80.0, 18.0),
        body_fmt,
    );
    brush.SetColor(&rgba(150, 150, 162, alpha));
    draw_text(
        ctx,
        brush,
        subtitle,
        DipRect::new(rect.left + 36.0, rect.top + 22.0, 80.0, 16.0),
        caption_fmt,
    );
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_slider(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    track: DipRect,
    pct: u8,
    supported: bool,
    active_thumb: bool,
    accent: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
    alpha: f32,
) {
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
    if !supported {
        return;
    }
    let frac = (pct.min(100) as f32) / 100.0;
    let fill_w = (track.width() * frac).max(6.0);
    brush.SetColor(&accent);
    ctx.FillRoundedRectangle(
        &DipRect::new(track.left, track.top, fill_w, 6.0).to_rounded(3.0),
        brush,
    );
    let thumb_x = track.left + track.width() * frac;
    let thumb_y = track.top + 3.0;
    let r = if active_thumb { 8.5 } else { 7.0 };
    brush.SetColor(&rgba(244, 244, 246, alpha));
    ctx.FillEllipse(
        &D2D1_ELLIPSE {
            point: Vector2 {
                x: thumb_x,
                y: thumb_y,
            },
            radiusX: r,
            radiusY: r,
        },
        brush,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rects_overlap(a: DipRect, b: DipRect) -> bool {
        a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
    }

    #[test]
    fn quick_hit_zones_fit_and_do_not_overlap() {
        let z = QuickHitZones::compute();
        let all = [
            z.wifi_toggle,
            z.wifi_more,
            z.bt_toggle,
            z.bt_more,
            z.airplane,
            z.energy_saver,
            z.accessibility,
            z.studio_effects,
            z.bright_icon,
            z.bright_hit,
            z.mute_btn,
            z.vol_hit,
            z.mixer_btn,
            z.settings_btn,
        ];
        for (i, &r) in all.iter().enumerate() {
            assert!(r.left >= 14.0 && r.right <= 406.0, "x bounds: {r:?}");
            assert!(r.top >= 57.0 && r.bottom <= 282.0, "y bounds: {r:?}");
            for &other in all.iter().skip(i + 1) {
                assert!(!rects_overlap(r, other), "overlap: {r:?} vs {other:?}");
            }
        }
        assert_eq!(
            z.hit_test(z.wifi_toggle.left + 10.0, z.wifi_toggle.top + 10.0, false),
            Some(QuickAction::ToggleWifi)
        );
        assert_eq!(
            z.hit_test(z.wifi_more.left + 10.0, z.wifi_more.top + 10.0, false),
            Some(QuickAction::OpenWifiSettings)
        );
        assert_eq!(z.volume_pct_from_x(0.0), 0);
        assert_eq!(z.volume_pct_from_x(z.vol_track.right + 40.0), 100);
    }
}
