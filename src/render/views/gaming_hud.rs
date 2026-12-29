use windows::Win32::Graphics::Direct2D::{ID2D1DeviceContext, ID2D1SolidColorBrush};
use windows::Win32::Graphics::DirectWrite::{IDWriteFactory, IDWriteTextFormat, IDWriteTypography};

use super::{draw_tabular_text, draw_text, rgba, DipRect};
use crate::modules::gaming::GamingState;

pub const GAMING_HUD_W_DIP: f32 = 304.0;
pub const GAMING_HUD_H_DIP: f32 = 26.0;
pub const GAMING_HUD_R_DIP: f32 = 13.0;
pub const GAMING_HUD_TOP_DIP: f32 = 6.0;

/// Renders the static click-through `GamingHud` pill (`CPU xx% • GPU xx% • VRAM x.xG • RAM xx%`),
/// temporarily morphing to the sender-only peek line when `gaming.active_peek` is set.
///
/// # Safety
/// Must be called between `BeginDraw` and `EndDraw` on the UI thread.
pub unsafe fn draw(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    typography: &IDWriteTypography,
    brush: &ID2D1SolidColorBrush,
    fmt: &IDWriteTextFormat,
    gaming: &GamingState,
) {
    let outer = DipRect::new(0.0, 0.0, GAMING_HUD_W_DIP, GAMING_HUD_H_DIP);
    let stroke = DipRect::new(0.5, 0.5, GAMING_HUD_W_DIP - 1.0, GAMING_HUD_H_DIP - 1.0);
    let text_rect = DipRect::new(10.0, 0.0, GAMING_HUD_W_DIP - 20.0, GAMING_HUD_H_DIP);

    if let Some(peek) = &gaming.active_peek {
        brush.SetColor(&rgba(16, 16, 20, 0.92));
        ctx.FillRoundedRectangle(&outer.to_rounded(GAMING_HUD_R_DIP), brush);

        brush.SetColor(&rgba(0x4F, 0x9C, 0xF9, 0.35));
        ctx.DrawRoundedRectangle(&stroke.to_rounded(GAMING_HUD_R_DIP), brush, 1.0, None);

        brush.SetColor(&rgba(244, 244, 246, 0.96));
        draw_text(ctx, brush, peek, text_rect, fmt);
        return;
    }

    brush.SetColor(&rgba(16, 16, 20, 0.88));
    ctx.FillRoundedRectangle(&outer.to_rounded(GAMING_HUD_R_DIP), brush);

    brush.SetColor(&rgba(255, 255, 255, 0.14));
    ctx.DrawRoundedRectangle(&stroke.to_rounded(GAMING_HUD_R_DIP), brush, 1.0, None);

    let line = gaming.format_hud_line();
    brush.SetColor(&rgba(244, 244, 246, 0.96));
    draw_tabular_text(ctx, dwrite, typography, brush, &line, text_rect, fmt);
}
