use std::time::Instant;

use windows::Win32::Graphics::Direct2D::{ID2D1DeviceContext, ID2D1SolidColorBrush};
use windows::Win32::Graphics::DirectWrite::{IDWriteFactory, IDWriteTextFormat, IDWriteTypography};

use super::{draw_tabular_text, draw_text, rgba, DipRect};
use crate::modules::hardware::{HardwareState, ProcessSort, TOP_PROCESS_COUNT};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardwareAction {
    ToggleGaming,
    OpenNotifySettings,
    Sort(ProcessSort),
    EndRow(usize),
}

pub struct HardwareHitZones {
    pub gaming_toggle: DipRect,
    pub sort_cpu: DipRect,
    pub sort_ram: DipRect,
    pub notify_hint: DipRect,
    pub end_buttons: [DipRect; TOP_PROCESS_COUNT],
}

impl HardwareHitZones {
    pub fn compute() -> Self {
        let gaming_toggle = DipRect::new(238.0, 124.0, 70.0, 20.0);
        let sort_cpu = DipRect::new(314.0, 124.0, 44.0, 20.0);
        let sort_ram = DipRect::new(360.0, 124.0, 44.0, 20.0);
        let notify_hint = DipRect::new(16.0, 271.0, 388.0, 18.0);

        let mut end_buttons = [DipRect::new(0.0, 0.0, 0.0, 0.0); TOP_PROCESS_COUNT];
        for (i, slot) in end_buttons.iter_mut().enumerate() {
            *slot = DipRect::new(346.0, 151.0 + i as f32 * 24.0, 58.0, 20.0);
        }

        Self {
            gaming_toggle,
            sort_cpu,
            sort_ram,
            notify_hint,
            end_buttons,
        }
    }

    pub fn hit_test(
        &self,
        x: f32,
        y: f32,
        row_count: usize,
        show_notify_hint: bool,
    ) -> Option<HardwareAction> {
        if self.gaming_toggle.contains(x, y) {
            return Some(HardwareAction::ToggleGaming);
        }
        if self.sort_cpu.contains(x, y) {
            return Some(HardwareAction::Sort(ProcessSort::Cpu));
        }
        if self.sort_ram.contains(x, y) {
            return Some(HardwareAction::Sort(ProcessSort::Ram));
        }
        if show_notify_hint && self.notify_hint.contains(x, y) {
            return Some(HardwareAction::OpenNotifySettings);
        }
        for (i, rect) in self.end_buttons.iter().enumerate().take(row_count) {
            if rect.contains(x, y) {
                return Some(HardwareAction::EndRow(i));
            }
        }
        None
    }
}

/// Renders Tab 2 (Hybrid-GPU-Safe Hardware Monitor / Mini Task Manager).
///
/// # Safety
/// Must be called between `BeginDraw` and `EndDraw` on the UI thread.
#[allow(clippy::too_many_arguments)]
pub unsafe fn draw(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    typography: &IDWriteTypography,
    brush: &ID2D1SolidColorBrush,
    metric_fmt: &IDWriteTextFormat,
    body_fmt: &IDWriteTextFormat,
    caption_fmt: &IDWriteTextFormat,
    caption_center_fmt: &IDWriteTextFormat,
    state: &HardwareState,
    gaming_enabled: bool,
    notify_denied: bool,
    zones: &HardwareHitZones,
    hovered: Option<HardwareAction>,
    now: Instant,
    alpha: f32,
) {
    let snap = state.snapshot.as_ref();

    // 3 equal metric cards: CPU, RAM, GPU (PDH passive).
    let card_w = 124.0;
    let card_gap = 8.0;
    let card_y = 62.0;
    let card_h = 56.0;
    let x0 = 16.0;

    // Card 1: CPU
    let cpu_pct = snap.and_then(|s| s.cpu_pct);
    let cpu_text = cpu_pct
        .map(|v| format!("{:.0}%", v.round()))
        .unwrap_or_else(|| "--%".to_string());
    draw_metric_card(
        ctx,
        dwrite,
        typography,
        brush,
        metric_fmt,
        caption_fmt,
        DipRect::new(x0, card_y, card_w, card_h),
        "CPU",
        None,
        &cpu_text,
        cpu_pct.unwrap_or(0.0) / 100.0,
        alpha,
    );

    // Card 2: RAM
    let ram_pct = snap.map(|s| s.ram_load_pct as f32);
    let ram_text = ram_pct
        .map(|v| format!("{:.0}%", v.round()))
        .unwrap_or_else(|| "--%".to_string());
    let ram_sub = snap.map(|s| {
        let used_gb = s.ram_used_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let total_gb = s.ram_total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        format!("{used_gb:.1}/{total_gb:.0}G")
    });
    draw_metric_card(
        ctx,
        dwrite,
        typography,
        brush,
        metric_fmt,
        caption_fmt,
        DipRect::new(x0 + card_w + card_gap, card_y, card_w, card_h),
        "RAM",
        ram_sub.as_deref(),
        &ram_text,
        ram_pct.unwrap_or(0.0) / 100.0,
        alpha,
    );

    // Card 3: GPU (passive PDH % + dedicated VRAM when exposed).
    let gpu_pct = snap.and_then(|s| s.gpu_pct);
    let gpu_text = gpu_pct
        .map(|v| format!("{:.0}%", v.round()))
        .unwrap_or_else(|| "--%".to_string());
    let gpu_sub = snap
        .and_then(|s| s.vram_used_bytes)
        .map(|b| format!("{:.1}G", b as f64 / (1024.0 * 1024.0 * 1024.0)))
        .unwrap_or_else(|| "PDH".to_string());
    draw_metric_card(
        ctx,
        dwrite,
        typography,
        brush,
        metric_fmt,
        caption_fmt,
        DipRect::new(x0 + (card_w + card_gap) * 2.0, card_y, card_w, card_h),
        "GPU",
        Some(&gpu_sub),
        &gpu_text,
        gpu_pct.unwrap_or(0.0) / 100.0,
        alpha,
    );

    // Sub-header: Top 5 Processes + optional BAT/NPU chips + CPU|RAM sort toggle.
    brush.SetColor(&rgba(168, 168, 179, alpha));
    draw_text(
        ctx,
        brush,
        "Top 5",
        DipRect::new(16.0, 124.0, 42.0, 20.0),
        caption_fmt,
    );

    let mut chip_x = 58.0;
    if let Some(bat) = snap.and_then(|s| s.battery) {
        let label = if bat.on_ac {
            format!("AC {}%", bat.percent)
        } else {
            format!("BAT {}%", bat.percent)
        };
        let chip = DipRect::new(chip_x, 125.0, 62.0, 18.0);
        brush.SetColor(&rgba(255, 255, 255, 0.06 * alpha));
        ctx.FillRoundedRectangle(&chip.to_rounded(5.0), brush);
        brush.SetColor(&rgba(168, 168, 179, alpha));
        draw_text(ctx, brush, &label, chip, caption_center_fmt);
        chip_x += 66.0;
    }

    if let Some(npu) = snap.and_then(|s| s.npu_pct) {
        let label = format!("NPU {:.0}%", npu.round());
        let chip = DipRect::new(chip_x, 125.0, 64.0, 18.0);
        brush.SetColor(&rgba(255, 255, 255, 0.06 * alpha));
        ctx.FillRoundedRectangle(&chip.to_rounded(5.0), brush);
        brush.SetColor(&rgba(168, 168, 179, alpha));
        draw_text(ctx, brush, &label, chip, caption_center_fmt);
    }

    // Compact Gaming Mode toggle pill (between NPU chip and CPU|RAM sort chips).
    let g_rect = zones.gaming_toggle;
    let g_hov = hovered == Some(HardwareAction::ToggleGaming);
    brush.SetColor(&if gaming_enabled {
        rgba(
            0x22,
            0xC5,
            0x5E,
            if g_hov { 0.30 * alpha } else { 0.22 * alpha },
        )
    } else {
        rgba(
            255,
            255,
            255,
            if g_hov { 0.09 * alpha } else { 0.04 * alpha },
        )
    });
    ctx.FillRoundedRectangle(&g_rect.to_rounded(6.0), brush);
    brush.SetColor(&if gaming_enabled {
        rgba(244, 244, 246, alpha)
    } else {
        rgba(168, 168, 179, alpha)
    });
    draw_text(ctx, brush, "Gaming", g_rect, caption_center_fmt);

    draw_sort_chip(
        ctx,
        brush,
        caption_center_fmt,
        zones.sort_cpu,
        "CPU",
        state.sort == ProcessSort::Cpu,
        hovered == Some(HardwareAction::Sort(ProcessSort::Cpu)),
        alpha,
    );
    draw_sort_chip(
        ctx,
        brush,
        caption_center_fmt,
        zones.sort_ram,
        "RAM",
        state.sort == ProcessSort::Ram,
        hovered == Some(HardwareAction::Sort(ProcessSort::Ram)),
        alpha,
    );

    // 5-row process table (24 DIP height per row).
    if let Some(s) = snap {
        for (i, row) in s.top_processes.iter().enumerate().take(TOP_PROCESS_COUNT) {
            let y = 149.0 + i as f32 * 24.0;
            let row_rect = DipRect::new(16.0, y, 388.0, 22.0);
            if hovered == Some(HardwareAction::EndRow(i)) {
                brush.SetColor(&rgba(255, 255, 255, 0.04 * alpha));
                ctx.FillRoundedRectangle(&row_rect.to_rounded(6.0), brush);
            }

            let short_name = truncate_name(&row.name, 26);
            brush.SetColor(&rgba(244, 244, 246, alpha));
            draw_text(
                ctx,
                brush,
                &short_name,
                DipRect::new(20.0, y, 240.0, 22.0),
                body_fmt,
            );

            let metric = match state.sort {
                ProcessSort::Cpu => format!("{:.1}%", row.cpu_pct),
                ProcessSort::Ram => format_bytes_short(row.working_set_bytes),
            };
            brush.SetColor(&rgba(168, 168, 179, alpha));
            draw_tabular_text(
                ctx,
                dwrite,
                typography,
                brush,
                &metric,
                DipRect::new(266.0, y + 2.0, 72.0, 18.0),
                caption_center_fmt,
            );

            let btn = zones.end_buttons[i];
            let confirming = state.is_confirming(row, now);
            let btn_hover = hovered == Some(HardwareAction::EndRow(i));

            if !row.can_terminate {
                brush.SetColor(&rgba(255, 255, 255, 0.03 * alpha));
                ctx.FillRoundedRectangle(&btn.to_rounded(6.0), brush);
                brush.SetColor(&rgba(110, 110, 120, 0.7 * alpha));
                draw_text(ctx, brush, "End", btn, caption_center_fmt);
            } else if confirming {
                brush.SetColor(&rgba(
                    0xEF,
                    0x44,
                    0x44,
                    if btn_hover { 1.0 * alpha } else { 0.90 * alpha },
                ));
                ctx.FillRoundedRectangle(&btn.to_rounded(6.0), brush);
                brush.SetColor(&rgba(244, 244, 246, alpha));
                draw_text(ctx, brush, "Confirm?", btn, caption_center_fmt);
            } else {
                brush.SetColor(&rgba(
                    255,
                    255,
                    255,
                    if btn_hover {
                        0.14 * alpha
                    } else {
                        0.07 * alpha
                    },
                ));
                ctx.FillRoundedRectangle(&btn.to_rounded(6.0), brush);
                brush.SetColor(&rgba(244, 244, 246, alpha));
                draw_text(ctx, brush, "End", btn, caption_center_fmt);
            }
        }
    } else {
        brush.SetColor(&rgba(168, 168, 179, alpha));
        draw_text(
            ctx,
            brush,
            "Sampling hardware...",
            DipRect::new(20.0, 186.0, 380.0, 24.0),
            body_fmt,
        );
    }

    if let Some(msg) = &state.status_msg {
        brush.SetColor(&rgba(0xEA, 0xB3, 0x08, alpha));
        draw_text(
            ctx,
            brush,
            msg,
            DipRect::new(20.0, 271.0, 380.0, 18.0),
            caption_fmt,
        );
    } else if notify_denied {
        let hint_alpha = if hovered == Some(HardwareAction::OpenNotifySettings) {
            alpha
        } else {
            0.85 * alpha
        };
        brush.SetColor(&rgba(0xEA, 0xB3, 0x08, hint_alpha));
        draw_text(
            ctx,
            brush,
            "Notification peek denied (open Privacy Settings)",
            DipRect::new(20.0, 271.0, 380.0, 18.0),
            caption_fmt,
        );
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_metric_card(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    typography: &IDWriteTypography,
    brush: &ID2D1SolidColorBrush,
    metric_fmt: &IDWriteTextFormat,
    caption_fmt: &IDWriteTextFormat,
    card: DipRect,
    title: &str,
    sub_label: Option<&str>,
    value_text: &str,
    progress: f32,
    alpha: f32,
) {
    brush.SetColor(&rgba(255, 255, 255, 0.06 * alpha));
    ctx.FillRoundedRectangle(&card.to_rounded(10.0), brush);

    brush.SetColor(&rgba(168, 168, 179, alpha));
    draw_text(
        ctx,
        brush,
        title,
        DipRect::new(card.left + 10.0, card.top + 6.0, 44.0, 14.0),
        caption_fmt,
    );

    if let Some(sub) = sub_label {
        brush.SetColor(&rgba(110, 110, 120, alpha));
        draw_text(
            ctx,
            brush,
            sub,
            DipRect::new(card.left + 50.0, card.top + 6.0, card.width() - 56.0, 14.0),
            caption_fmt,
        );
    }

    brush.SetColor(&rgba(244, 244, 246, alpha));
    draw_tabular_text(
        ctx,
        dwrite,
        typography,
        brush,
        value_text,
        DipRect::new(card.left + 10.0, card.top + 20.0, card.width() - 20.0, 22.0),
        metric_fmt,
    );

    let bar = DipRect::new(
        card.left + 10.0,
        card.bottom - 9.0,
        card.width() - 20.0,
        4.0,
    );
    brush.SetColor(&rgba(255, 255, 255, 0.10 * alpha));
    ctx.FillRoundedRectangle(&bar.to_rounded(2.0), brush);

    let clamped = progress.clamp(0.0, 1.0);
    if clamped > 0.01 {
        let color = if clamped >= 0.85 {
            rgba(0xEF, 0x44, 0x44, alpha)
        } else {
            rgba(0x4F, 0x9C, 0xF9, alpha)
        };
        brush.SetColor(&color);
        let fill = DipRect::new(bar.left, bar.top, (bar.width() * clamped).max(4.0), 4.0);
        ctx.FillRoundedRectangle(&fill.to_rounded(2.0), brush);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_sort_chip(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    fmt: &IDWriteTextFormat,
    rect: DipRect,
    label: &str,
    active: bool,
    hovered: bool,
    alpha: f32,
) {
    brush.SetColor(&rgba(
        255,
        255,
        255,
        if active {
            0.14 * alpha
        } else if hovered {
            0.09 * alpha
        } else {
            0.04 * alpha
        },
    ));
    ctx.FillRoundedRectangle(&rect.to_rounded(6.0), brush);
    brush.SetColor(&if active {
        rgba(244, 244, 246, alpha)
    } else {
        rgba(168, 168, 179, alpha)
    });
    draw_text(ctx, brush, label, rect, fmt);
}

fn truncate_name(name: &str, max_chars: usize) -> String {
    if name.chars().count() <= max_chars {
        return name.to_string();
    }
    let mut s: String = name.chars().take(max_chars.saturating_sub(1)).collect();
    s.push('…');
    s
}

fn format_bytes_short(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1}G", mb / 1024.0)
    } else {
        format!("{mb:.0}M")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_zones_do_not_overlap_and_respect_row_count() {
        let z = HardwareHitZones::compute();
        assert!(z.gaming_toggle.right <= z.sort_cpu.left);
        assert!(z.sort_cpu.right <= z.sort_ram.left);
        assert_eq!(
            z.hit_test(
                z.gaming_toggle.left + 5.0,
                z.gaming_toggle.top + 5.0,
                5,
                false
            ),
            Some(HardwareAction::ToggleGaming)
        );
        assert_eq!(
            z.hit_test(z.sort_ram.left + 5.0, z.sort_ram.top + 5.0, 5, false),
            Some(HardwareAction::Sort(ProcessSort::Ram))
        );
        assert_eq!(
            z.hit_test(
                z.end_buttons[2].left + 5.0,
                z.end_buttons[2].top + 5.0,
                5,
                false
            ),
            Some(HardwareAction::EndRow(2))
        );
        // Row 4 is hidden when only 2 processes exist.
        assert_eq!(
            z.hit_test(
                z.end_buttons[4].left + 5.0,
                z.end_buttons[4].top + 5.0,
                2,
                false
            ),
            None
        );
        assert_eq!(
            z.hit_test(z.notify_hint.left + 5.0, z.notify_hint.top + 5.0, 5, false),
            None
        );
        assert_eq!(
            z.hit_test(z.notify_hint.left + 5.0, z.notify_hint.top + 5.0, 5, true),
            Some(HardwareAction::OpenNotifySettings)
        );
    }
}
