pub mod ai_translate;
pub mod collapsed;
pub mod currency;
pub mod gaming_hud;
pub mod hardware;
pub mod notes;
pub mod pomodoro;
pub mod quick_controls;

use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1SolidColorBrush, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, IDWriteTypography, DWRITE_MEASURING_MODE_NATURAL,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DipRect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl DipRect {
    pub const fn new(left: f32, top: f32, w: f32, h: f32) -> Self {
        Self {
            left,
            top,
            right: left + w,
            bottom: top + h,
        }
    }

    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }

    pub fn width(self) -> f32 {
        self.right - self.left
    }

    pub fn height(self) -> f32 {
        self.bottom - self.top
    }

    pub fn to_d2d(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.left,
            top: self.top,
            right: self.right,
            bottom: self.bottom,
        }
    }

    pub fn to_rounded(self, r: f32) -> D2D1_ROUNDED_RECT {
        D2D1_ROUNDED_RECT {
            rect: self.to_d2d(),
            radiusX: r,
            radiusY: r,
        }
    }
}

pub fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

/// Draws plain text clipped inside `rect`.
///
/// # Safety
/// Must be called between `BeginDraw` and `EndDraw` on the UI thread.
pub unsafe fn draw_text(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    text: &str,
    rect: DipRect,
    fmt: &IDWriteTextFormat,
) {
    let utf16: Vec<u16> = text.encode_utf16().collect();
    ctx.DrawText(
        &utf16,
        fmt,
        &rect.to_d2d(),
        brush,
        D2D1_DRAW_TEXT_OPTIONS_CLIP,
        DWRITE_MEASURING_MODE_NATURAL,
    );
}

/// Draws tabular-numeral text using OpenType `tnum` typography so digits never jitter.
///
/// # Safety
/// Must be called between `BeginDraw` and `EndDraw` on the UI thread.
pub unsafe fn draw_tabular_text(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    typography: &IDWriteTypography,
    brush: &ID2D1SolidColorBrush,
    text: &str,
    rect: DipRect,
    fmt: &IDWriteTextFormat,
) {
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let Ok(layout) = dwrite.CreateTextLayout(&utf16, fmt, rect.width(), rect.bottom - rect.top)
    else {
        draw_text(ctx, brush, text, rect, fmt);
        return;
    };
    let range = windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_RANGE {
        startPosition: 0,
        length: utf16.len() as u32,
    };
    let _ = layout.SetTypography(typography, range);
    ctx.DrawTextLayout(
        windows::Foundation::Numerics::Vector2 {
            x: rect.left,
            y: rect.top,
        },
        &layout,
        brush,
        D2D1_DRAW_TEXT_OPTIONS_CLIP,
    );
}
