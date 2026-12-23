use windows::Win32::Graphics::Direct2D::{ID2D1DeviceContext, ID2D1SolidColorBrush};
use windows::Win32::Graphics::DirectWrite::{IDWriteFactory, IDWriteTextFormat, IDWriteTypography};

use super::{draw_tabular_text, draw_text, rgba, DipRect};
use crate::modules::currency::CurrencyState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurrencyAction {
    FocusAmount,
    CycleBase,
    Swap,
    CycleQuote,
    CopyResult,
    Refresh,
}

pub struct CurrencyHitZones {
    pub amount_well: DipRect,
    pub base_btn: DipRect,
    pub swap_btn: DipRect,
    pub quote_btn: DipRect,
    pub copy_btn: DipRect,
    pub refresh_btn: DipRect,
}

impl CurrencyHitZones {
    pub fn compute() -> Self {
        Self {
            amount_well: DipRect::new(20.0, 72.0, 140.0, 34.0),
            base_btn: DipRect::new(168.0, 72.0, 68.0, 34.0),
            swap_btn: DipRect::new(242.0, 72.0, 36.0, 34.0),
            quote_btn: DipRect::new(284.0, 72.0, 68.0, 34.0),
            copy_btn: DipRect::new(344.0, 126.0, 56.0, 28.0),
            refresh_btn: DipRect::new(330.0, 246.0, 70.0, 26.0),
        }
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<CurrencyAction> {
        if self.amount_well.contains(x, y) {
            return Some(CurrencyAction::FocusAmount);
        }
        if self.base_btn.contains(x, y) {
            return Some(CurrencyAction::CycleBase);
        }
        if self.swap_btn.contains(x, y) {
            return Some(CurrencyAction::Swap);
        }
        if self.quote_btn.contains(x, y) {
            return Some(CurrencyAction::CycleQuote);
        }
        if self.copy_btn.contains(x, y) {
            return Some(CurrencyAction::CopyResult);
        }
        if self.refresh_btn.contains(x, y) {
            return Some(CurrencyAction::Refresh);
        }
        None
    }
}

/// Renders Tab 4 (Frankfurter v2 Currency Converter).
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
    tab_fmt: &IDWriteTextFormat,
    caption_fmt: &IDWriteTextFormat,
    caption_center_fmt: &IDWriteTextFormat,
    state: &CurrencyState,
    zones: &CurrencyHitZones,
    hovered: Option<CurrencyAction>,
    alpha: f32,
) {
    // Input well backing the owned popup EDIT control.
    brush.SetColor(&rgba(0x1C, 0x1C, 0x22, alpha));
    ctx.FillRoundedRectangle(&zones.amount_well.to_rounded(9.0), brush);
    brush.SetColor(&rgba(255, 255, 255, 0.14 * alpha));
    ctx.DrawRoundedRectangle(&zones.amount_well.to_rounded(9.0), brush, 1.0, None);

    draw_chip(
        ctx,
        brush,
        tab_fmt,
        zones.base_btn,
        &state.base,
        hovered == Some(CurrencyAction::CycleBase),
        alpha,
    );
    draw_chip(
        ctx,
        brush,
        tab_fmt,
        zones.swap_btn,
        "⇄",
        hovered == Some(CurrencyAction::Swap),
        alpha,
    );
    draw_chip(
        ctx,
        brush,
        tab_fmt,
        zones.quote_btn,
        &state.quote,
        hovered == Some(CurrencyAction::CycleQuote),
        alpha,
    );

    // Converted result well.
    let result_well = DipRect::new(20.0, 118.0, 380.0, 48.0);
    brush.SetColor(&rgba(255, 255, 255, 0.05 * alpha));
    ctx.FillRoundedRectangle(&result_well.to_rounded(11.0), brush);

    let converted = state.converted_display();
    brush.SetColor(&rgba(244, 244, 246, alpha));
    draw_tabular_text(
        ctx,
        dwrite,
        typography,
        brush,
        &converted,
        DipRect::new(34.0, 128.0, 300.0, 28.0),
        heading_fmt,
    );

    draw_chip(
        ctx,
        brush,
        caption_center_fmt,
        zones.copy_btn,
        "Copy",
        hovered == Some(CurrencyAction::CopyResult),
        alpha,
    );

    // Compact 3-pill multi-quote strip from cached /v2/rates.
    let previews = state.quote_previews();
    for (i, (code, formatted)) in previews.iter().enumerate() {
        let pill = DipRect::new(20.0 + i as f32 * 129.0, 180.0, 122.0, 46.0);
        brush.SetColor(&rgba(255, 255, 255, 0.05 * alpha));
        ctx.FillRoundedRectangle(&pill.to_rounded(9.0), brush);
        brush.SetColor(&rgba(168, 168, 179, alpha));
        draw_text(
            ctx,
            brush,
            code,
            DipRect::new(pill.left + 10.0, pill.top + 6.0, 60.0, 14.0),
            caption_fmt,
        );
        let short_val = formatted.trim_end_matches(code).trim();
        brush.SetColor(&rgba(244, 244, 246, alpha));
        draw_tabular_text(
            ctx,
            dwrite,
            typography,
            brush,
            short_val,
            DipRect::new(pill.left + 10.0, pill.top + 22.0, pill.width() - 18.0, 18.0),
            caption_fmt,
        );
    }

    // Footer: fixing date, offline/error badge, manual Refresh button.
    let date_text = if state.loading {
        "Updating rates...".to_string()
    } else if let Some(d) = state.cache.as_ref().and_then(|c| c.fixing_date()) {
        format!("Rate date: {d}")
    } else {
        "Frankfurter v2 (no key)".to_string()
    };
    brush.SetColor(&rgba(168, 168, 179, alpha));
    draw_text(
        ctx,
        brush,
        &date_text,
        DipRect::new(20.0, 250.0, 180.0, 18.0),
        caption_fmt,
    );

    if state.offline_cached {
        let badge = DipRect::new(196.0, 248.0, 120.0, 22.0);
        brush.SetColor(&rgba(0xEA, 0xB3, 0x08, 0.14 * alpha));
        ctx.FillRoundedRectangle(&badge.to_rounded(6.0), brush);
        brush.SetColor(&rgba(0xEA, 0xB3, 0x08, alpha));
        draw_text(ctx, brush, "Offline (cached)", badge, caption_center_fmt);
    } else if let Some(msg) = &state.status_msg {
        brush.SetColor(&rgba(0xEA, 0xB3, 0x08, alpha));
        draw_text(
            ctx,
            brush,
            msg,
            DipRect::new(196.0, 250.0, 130.0, 18.0),
            caption_fmt,
        );
    }

    draw_chip(
        ctx,
        brush,
        caption_center_fmt,
        zones.refresh_btn,
        if state.loading { "..." } else { "Refresh" },
        hovered == Some(CurrencyAction::Refresh),
        alpha,
    );
}

unsafe fn draw_chip(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    fmt: &IDWriteTextFormat,
    rect: DipRect,
    label: &str,
    hovered: bool,
    alpha: f32,
) {
    brush.SetColor(&rgba(
        255,
        255,
        255,
        if hovered { 0.14 * alpha } else { 0.08 * alpha },
    ));
    ctx.FillRoundedRectangle(&rect.to_rounded(8.0), brush);
    brush.SetColor(&rgba(244, 244, 246, alpha));
    draw_text(ctx, brush, label, rect, fmt);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn currency_hit_zones_do_not_overlap() {
        let z = CurrencyHitZones::compute();
        assert!(z.amount_well.right <= z.base_btn.left);
        assert!(z.base_btn.right <= z.swap_btn.left);
        assert!(z.swap_btn.right <= z.quote_btn.left);
        assert_eq!(
            z.hit_test(z.swap_btn.left + 8.0, z.swap_btn.top + 8.0),
            Some(CurrencyAction::Swap)
        );
        assert_eq!(
            z.hit_test(z.refresh_btn.left + 8.0, z.refresh_btn.top + 8.0),
            Some(CurrencyAction::Refresh)
        );
    }
}
