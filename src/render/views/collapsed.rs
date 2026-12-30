use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::{ID2D1DeviceContext, ID2D1SolidColorBrush, D2D1_ELLIPSE};
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;

use super::{draw_text, rgba, DipRect};

/// Draws single-line synced lyric or track title inside the fixed `420 x 28` DIP collapsed pill.
///
/// # Safety
/// Must be called between `BeginDraw` and `EndDraw` on the UI thread.
#[allow(clippy::too_many_arguments)]
pub unsafe fn draw_lyrics_pill(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    lyrics_fmt: &IDWriteTextFormat,
    pill: DipRect,
    text_left: f32,
    line_text: &str,
    is_synced_lyric: bool,
    hovered: bool,
    opacity: f32,
) {
    let cy = (pill.top + pill.bottom) * 0.5;
    // Subtle playing indicator dot between Robi Eyes and lyric line.
    brush.SetColor(&rgba(0x22, 0xC5, 0x5E, 0.90 * opacity));
    ctx.FillEllipse(
        &D2D1_ELLIPSE {
            point: Vector2 {
                x: text_left,
                y: cy,
            },
            radiusX: 2.0,
            radiusY: 2.0,
        },
        brush,
    );

    let line_x = text_left + 7.0;
    let line_w = (pill.right - line_x - 10.0).max(24.0);
    let color = if hovered || is_synced_lyric {
        rgba(244, 244, 246, opacity)
    } else {
        rgba(186, 188, 200, opacity)
    };
    brush.SetColor(&color);
    draw_text(
        ctx,
        brush,
        line_text,
        DipRect::new(line_x, pill.top, line_w, 28.0),
        lyrics_fmt,
    );
}
