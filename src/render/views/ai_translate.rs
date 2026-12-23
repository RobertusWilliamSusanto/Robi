use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
};
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;

use super::{draw_text, rgba, DipRect};
use crate::modules::ai_translate::{AiMode, AiProvider, AiTranslateState, StatusTone};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiAction {
    Mode(AiMode),
    CycleLang,
    ToggleSettings,
    FocusInput,
    Send,
    CopyResponse,
    OpenAiStudio,
    SaveKey,
    SwitchToOllama,
    SetProvider(AiProvider),
    ToggleModel,
    ClearKey,
}

pub struct AiHitZones {
    // Normal view
    pub mode_translate: DipRect,
    pub mode_ask: DipRect,
    pub lang_btn: DipRect,
    pub settings_btn: DipRect,
    pub input_well: DipRect,
    pub send_btn: DipRect,
    pub copy_btn: DipRect,
    pub response_pane: DipRect,
    // Onboarding view
    pub open_studio_btn: DipRect,
    pub onboard_key_well: DipRect,
    pub onboard_save_btn: DipRect,
    pub onboard_ollama_btn: DipRect,
    // Settings view
    pub prov_gemini: DipRect,
    pub prov_ollama: DipRect,
    pub model_btn: DipRect,
    pub settings_key_well: DipRect,
    pub settings_save_btn: DipRect,
    pub settings_clear_btn: DipRect,
}

impl AiHitZones {
    pub fn compute() -> Self {
        Self {
            mode_translate: DipRect::new(20.0, 64.0, 72.0, 26.0),
            mode_ask: DipRect::new(96.0, 64.0, 56.0, 26.0),
            lang_btn: DipRect::new(160.0, 64.0, 84.0, 26.0),
            settings_btn: DipRect::new(352.0, 64.0, 48.0, 26.0),
            input_well: DipRect::new(20.0, 98.0, 318.0, 32.0),
            send_btn: DipRect::new(344.0, 98.0, 56.0, 32.0),
            copy_btn: DipRect::new(342.0, 142.0, 50.0, 22.0),
            response_pane: DipRect::new(20.0, 138.0, 380.0, 114.0),

            open_studio_btn: DipRect::new(268.0, 78.0, 126.0, 26.0),
            onboard_key_well: DipRect::new(20.0, 166.0, 286.0, 32.0),
            onboard_save_btn: DipRect::new(314.0, 166.0, 86.0, 32.0),
            onboard_ollama_btn: DipRect::new(20.0, 212.0, 182.0, 26.0),

            prov_gemini: DipRect::new(20.0, 98.0, 108.0, 26.0),
            prov_ollama: DipRect::new(134.0, 98.0, 92.0, 26.0),
            model_btn: DipRect::new(234.0, 98.0, 166.0, 26.0),
            settings_key_well: DipRect::new(20.0, 164.0, 250.0, 32.0),
            settings_save_btn: DipRect::new(276.0, 164.0, 60.0, 32.0),
            settings_clear_btn: DipRect::new(342.0, 164.0, 58.0, 32.0),
        }
    }

    pub fn active_edit_well(&self, state: &AiTranslateState) -> DipRect {
        if state.needs_onboarding() {
            self.onboard_key_well
        } else if state.settings_open {
            self.settings_key_well
        } else {
            self.input_well
        }
    }

    pub fn hit_test(&self, state: &AiTranslateState, x: f32, y: f32) -> Option<AiAction> {
        if state.needs_onboarding() {
            if self.open_studio_btn.contains(x, y) {
                return Some(AiAction::OpenAiStudio);
            }
            if self.onboard_key_well.contains(x, y) {
                return Some(AiAction::FocusInput);
            }
            if self.onboard_save_btn.contains(x, y) {
                return Some(AiAction::SaveKey);
            }
            if self.onboard_ollama_btn.contains(x, y) {
                return Some(AiAction::SwitchToOllama);
            }
            return None;
        }

        if self.settings_btn.contains(x, y) {
            return Some(AiAction::ToggleSettings);
        }

        if state.settings_open {
            if self.prov_gemini.contains(x, y) {
                return Some(AiAction::SetProvider(AiProvider::Gemini));
            }
            if self.prov_ollama.contains(x, y) {
                return Some(AiAction::SetProvider(AiProvider::Ollama));
            }
            if self.model_btn.contains(x, y) {
                return Some(AiAction::ToggleModel);
            }
            if self.settings_key_well.contains(x, y) {
                return Some(AiAction::FocusInput);
            }
            if self.settings_save_btn.contains(x, y) {
                return Some(AiAction::SaveKey);
            }
            if self.settings_clear_btn.contains(x, y) {
                return Some(AiAction::ClearKey);
            }
            return None;
        }

        if self.mode_translate.contains(x, y) {
            return Some(AiAction::Mode(AiMode::Translate));
        }
        if self.mode_ask.contains(x, y) {
            return Some(AiAction::Mode(AiMode::Ask));
        }
        if state.mode == AiMode::Translate && self.lang_btn.contains(x, y) {
            return Some(AiAction::CycleLang);
        }
        if self.input_well.contains(x, y) {
            return Some(AiAction::FocusInput);
        }
        if self.send_btn.contains(x, y) {
            return Some(AiAction::Send);
        }
        if !state.response_text.is_empty() && self.copy_btn.contains(x, y) {
            return Some(AiAction::CopyResponse);
        }
        None
    }
}

/// Renders Tab 5 (Lazy Onboarding, Inline Settings, or Quick Translate & AI Q&A).
///
/// # Safety
/// Must be called between `BeginDraw` and `EndDraw` on the UI thread.
#[allow(clippy::too_many_arguments)]
pub unsafe fn draw(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    tab_fmt: &IDWriteTextFormat,
    body_fmt: &IDWriteTextFormat,
    caption_fmt: &IDWriteTextFormat,
    caption_center_fmt: &IDWriteTextFormat,
    state: &AiTranslateState,
    zones: &AiHitZones,
    hovered: Option<AiAction>,
    alpha: f32,
) {
    if state.needs_onboarding() {
        draw_onboarding(
            ctx,
            brush,
            tab_fmt,
            caption_fmt,
            caption_center_fmt,
            state,
            zones,
            hovered,
            alpha,
        );
        return;
    }

    if state.settings_open {
        draw_settings(
            ctx,
            brush,
            tab_fmt,
            caption_fmt,
            caption_center_fmt,
            state,
            zones,
            hovered,
            alpha,
        );
        return;
    }

    // Header row: Translate | Ask AI + optional target lang + provider badge + Key toggle.
    draw_toggle_chip(
        ctx,
        brush,
        caption_center_fmt,
        zones.mode_translate,
        "Translate",
        state.mode == AiMode::Translate,
        hovered == Some(AiAction::Mode(AiMode::Translate)),
        alpha,
    );
    draw_toggle_chip(
        ctx,
        brush,
        caption_center_fmt,
        zones.mode_ask,
        "Ask AI",
        state.mode == AiMode::Ask,
        hovered == Some(AiAction::Mode(AiMode::Ask)),
        alpha,
    );

    if state.mode == AiMode::Translate {
        draw_toggle_chip(
            ctx,
            brush,
            caption_center_fmt,
            zones.lang_btn,
            state.target_lang(),
            false,
            hovered == Some(AiAction::CycleLang),
            alpha,
        );
    }

    let badge = DipRect::new(252.0, 66.0, 94.0, 22.0);
    brush.SetColor(&rgba(255, 255, 255, 0.05 * alpha));
    ctx.FillRoundedRectangle(&badge.to_rounded(6.0), brush);
    brush.SetColor(&rgba(168, 168, 179, alpha));
    draw_text(
        ctx,
        brush,
        state.provider.badge(),
        badge,
        caption_center_fmt,
    );

    draw_toggle_chip(
        ctx,
        brush,
        caption_center_fmt,
        zones.settings_btn,
        "Key",
        false,
        hovered == Some(AiAction::ToggleSettings),
        alpha,
    );

    // Input well backing owned popup EDIT + Send button.
    brush.SetColor(&rgba(0x1C, 0x1C, 0x22, alpha));
    ctx.FillRoundedRectangle(&zones.input_well.to_rounded(9.0), brush);
    brush.SetColor(&rgba(255, 255, 255, 0.14 * alpha));
    ctx.DrawRoundedRectangle(&zones.input_well.to_rounded(9.0), brush, 1.0, None);

    let send_hover = hovered == Some(AiAction::Send);
    brush.SetColor(&rgba(
        0x4F,
        0x9C,
        0xF9,
        if send_hover {
            1.0 * alpha
        } else {
            0.88 * alpha
        },
    ));
    ctx.FillRoundedRectangle(&zones.send_btn.to_rounded(9.0), brush);
    brush.SetColor(&rgba(16, 16, 20, alpha));
    draw_text(
        ctx,
        brush,
        if state.loading { "..." } else { "Send" },
        zones.send_btn,
        tab_fmt,
    );

    // Crisp dark well with subtle border so response text stays legible over bright apps.
    brush.SetColor(&rgba(24, 24, 30, 0.96 * alpha));
    ctx.FillRoundedRectangle(&zones.response_pane.to_rounded(10.0), brush);
    brush.SetColor(&rgba(255, 255, 255, 0.08 * alpha));
    ctx.DrawRoundedRectangle(&zones.response_pane.to_rounded(10.0), brush, 1.0, None);

    let clip_rect = zones.response_pane.to_d2d();
    ctx.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    if state.loading {
        brush.SetColor(&rgba(168, 168, 179, alpha));
        draw_text(
            ctx,
            brush,
            "Thinking...",
            DipRect::new(32.0, 150.0, 300.0, 22.0),
            body_fmt,
        );
    } else if !state.response_text.is_empty() {
        brush.SetColor(&rgba(244, 244, 246, alpha));
        let text_w = 304.0;
        let text_h = ((state.response_text.len() / 42 + 4) as f32 * 18.0).max(96.0);
        draw_text(
            ctx,
            brush,
            &state.response_text,
            DipRect::new(32.0, 148.0 - state.scroll_y_dip, text_w, text_h),
            body_fmt,
        );
    } else {
        brush.SetColor(&rgba(110, 110, 120, alpha));
        let hint = match state.mode {
            AiMode::Translate => "Enter text above and press Enter to translate.",
            AiMode::Ask => "Quick Q&A (max 300 chars, no code blocks).",
        };
        draw_text(
            ctx,
            brush,
            hint,
            DipRect::new(32.0, 150.0, 320.0, 24.0),
            caption_fmt,
        );
    }
    ctx.PopAxisAlignedClip();

    if !state.response_text.is_empty() && !state.loading {
        draw_toggle_chip(
            ctx,
            brush,
            caption_center_fmt,
            zones.copy_btn,
            "Copy",
            false,
            hovered == Some(AiAction::CopyResponse),
            alpha,
        );
    }

    // Inline status banner colored by semantic StatusTone.
    if let Some(msg) = &state.status_msg {
        let banner = DipRect::new(20.0, 258.0, 380.0, 24.0);
        draw_status_banner(
            ctx,
            brush,
            caption_fmt,
            banner,
            msg,
            state.status_tone,
            alpha,
        );
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_status_banner(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    caption_fmt: &IDWriteTextFormat,
    rect: DipRect,
    msg: &str,
    tone: StatusTone,
    alpha: f32,
) {
    let (text_color, bg_color) = match tone {
        StatusTone::Success => (
            rgba(0x22, 0xC5, 0x5E, alpha),
            rgba(0x22, 0xC5, 0x5E, 0.14 * alpha),
        ),
        StatusTone::Warning => (
            rgba(0xEA, 0xB3, 0x08, alpha),
            rgba(0xEA, 0xB3, 0x08, 0.14 * alpha),
        ),
        StatusTone::Error => (
            rgba(0xEF, 0x44, 0x44, alpha),
            rgba(0xEF, 0x44, 0x44, 0.14 * alpha),
        ),
        StatusTone::Info => (
            rgba(0xA8, 0xA8, 0xB3, alpha),
            rgba(255, 255, 255, 0.08 * alpha),
        ),
    };
    brush.SetColor(&bg_color);
    ctx.FillRoundedRectangle(&rect.to_rounded(7.0), brush);
    brush.SetColor(&text_color);
    draw_text(
        ctx,
        brush,
        msg,
        DipRect::new(rect.left + 8.0, rect.top + 2.0, rect.width() - 16.0, 20.0),
        caption_fmt,
    );
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_onboarding(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    tab_fmt: &IDWriteTextFormat,
    caption_fmt: &IDWriteTextFormat,
    caption_center_fmt: &IDWriteTextFormat,
    state: &AiTranslateState,
    zones: &AiHitZones,
    hovered: Option<AiAction>,
    alpha: f32,
) {
    let card = DipRect::new(20.0, 66.0, 380.0, 88.0);
    brush.SetColor(&rgba(255, 255, 255, 0.05 * alpha));
    ctx.FillRoundedRectangle(&card.to_rounded(10.0), brush);

    brush.SetColor(&rgba(244, 244, 246, alpha));
    draw_text(
        ctx,
        brush,
        "1. Get a free Gemini API key ($0, no card)",
        DipRect::new(32.0, 80.0, 234.0, 20.0),
        caption_fmt,
    );
    draw_toggle_chip(
        ctx,
        brush,
        caption_center_fmt,
        zones.open_studio_btn,
        "Open AI Studio ↗",
        true,
        hovered == Some(AiAction::OpenAiStudio),
        alpha,
    );
    brush.SetColor(&rgba(168, 168, 179, alpha));
    draw_text(
        ctx,
        brush,
        "2. Click Create API key (AQ. or AIza format).",
        DipRect::new(32.0, 108.0, 356.0, 18.0),
        caption_fmt,
    );
    draw_text(
        ctx,
        brush,
        "3. Paste below (encrypted via Windows DPAPI).",
        DipRect::new(32.0, 128.0, 356.0, 18.0),
        caption_fmt,
    );

    brush.SetColor(&rgba(0x1C, 0x1C, 0x22, alpha));
    ctx.FillRoundedRectangle(&zones.onboard_key_well.to_rounded(9.0), brush);
    brush.SetColor(&rgba(255, 255, 255, 0.14 * alpha));
    ctx.DrawRoundedRectangle(&zones.onboard_key_well.to_rounded(9.0), brush, 1.0, None);

    let save_hover = hovered == Some(AiAction::SaveKey);
    brush.SetColor(&rgba(
        0x4F,
        0x9C,
        0xF9,
        if save_hover {
            1.0 * alpha
        } else {
            0.88 * alpha
        },
    ));
    ctx.FillRoundedRectangle(&zones.onboard_save_btn.to_rounded(9.0), brush);
    brush.SetColor(&rgba(16, 16, 20, alpha));
    draw_text(ctx, brush, "Save key", zones.onboard_save_btn, tab_fmt);

    draw_toggle_chip(
        ctx,
        brush,
        caption_center_fmt,
        zones.onboard_ollama_btn,
        "Use local Ollama (offline)",
        false,
        hovered == Some(AiAction::SwitchToOllama),
        alpha,
    );

    if let Some(msg) = &state.status_msg {
        let banner = DipRect::new(20.0, 250.0, 380.0, 24.0);
        draw_status_banner(
            ctx,
            brush,
            caption_fmt,
            banner,
            msg,
            state.status_tone,
            alpha,
        );
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_settings(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    tab_fmt: &IDWriteTextFormat,
    caption_fmt: &IDWriteTextFormat,
    caption_center_fmt: &IDWriteTextFormat,
    state: &AiTranslateState,
    zones: &AiHitZones,
    hovered: Option<AiAction>,
    alpha: f32,
) {
    brush.SetColor(&rgba(244, 244, 246, alpha));
    draw_text(
        ctx,
        brush,
        "Backend & DPAPI key",
        DipRect::new(20.0, 66.0, 240.0, 22.0),
        tab_fmt,
    );
    draw_toggle_chip(
        ctx,
        brush,
        caption_center_fmt,
        zones.settings_btn,
        "Done",
        true,
        hovered == Some(AiAction::ToggleSettings),
        alpha,
    );

    draw_toggle_chip(
        ctx,
        brush,
        caption_center_fmt,
        zones.prov_gemini,
        "Gemini Free",
        state.provider == AiProvider::Gemini,
        hovered == Some(AiAction::SetProvider(AiProvider::Gemini)),
        alpha,
    );
    draw_toggle_chip(
        ctx,
        brush,
        caption_center_fmt,
        zones.prov_ollama,
        "Ollama",
        state.provider == AiProvider::Ollama,
        hovered == Some(AiAction::SetProvider(AiProvider::Ollama)),
        alpha,
    );
    draw_toggle_chip(
        ctx,
        brush,
        caption_center_fmt,
        zones.model_btn,
        &state.gemini_model,
        false,
        hovered == Some(AiAction::ToggleModel),
        alpha,
    );

    brush.SetColor(&rgba(110, 110, 120, alpha));
    draw_text(
        ctx,
        brush,
        "Avoid paid models (gemini-4-argon, carbon, neon). Paste new key:",
        DipRect::new(20.0, 136.0, 380.0, 20.0),
        caption_fmt,
    );

    brush.SetColor(&rgba(0x1C, 0x1C, 0x22, alpha));
    ctx.FillRoundedRectangle(&zones.settings_key_well.to_rounded(9.0), brush);
    brush.SetColor(&rgba(255, 255, 255, 0.14 * alpha));
    ctx.DrawRoundedRectangle(&zones.settings_key_well.to_rounded(9.0), brush, 1.0, None);

    draw_toggle_chip(
        ctx,
        brush,
        caption_center_fmt,
        zones.settings_save_btn,
        "Save",
        true,
        hovered == Some(AiAction::SaveKey),
        alpha,
    );
    draw_toggle_chip(
        ctx,
        brush,
        caption_center_fmt,
        zones.settings_clear_btn,
        "Clear",
        false,
        hovered == Some(AiAction::ClearKey),
        alpha,
    );

    if let Some(msg) = &state.status_msg {
        let banner = DipRect::new(20.0, 212.0, 380.0, 24.0);
        draw_status_banner(
            ctx,
            brush,
            caption_fmt,
            banner,
            msg,
            state.status_tone,
            alpha,
        );
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_toggle_chip(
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
            0.16 * alpha
        } else if hovered {
            0.10 * alpha
        } else {
            0.05 * alpha
        },
    ));
    ctx.FillRoundedRectangle(&rect.to_rounded(7.0), brush);
    brush.SetColor(&if active {
        rgba(244, 244, 246, alpha)
    } else {
        rgba(168, 168, 179, alpha)
    });
    draw_text(ctx, brush, label, rect, fmt);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_hit_zones_switch_cleanly_by_state() {
        let z = AiHitZones::compute();
        assert!(z.input_well.right <= z.send_btn.left);
        assert!(z.onboard_key_well.right <= z.onboard_save_btn.left);

        let mut st = AiTranslateState::default();
        assert!(st.needs_onboarding());
        assert_eq!(
            z.hit_test(
                &st,
                z.open_studio_btn.left + 8.0,
                z.open_studio_btn.top + 8.0
            ),
            Some(AiAction::OpenAiStudio)
        );
        assert_eq!(
            z.hit_test(
                &st,
                z.onboard_ollama_btn.left + 8.0,
                z.onboard_ollama_btn.top + 8.0
            ),
            Some(AiAction::SwitchToOllama)
        );

        st.provider = AiProvider::Ollama;
        assert!(!st.needs_onboarding());
        assert_eq!(
            z.hit_test(&st, z.send_btn.left + 8.0, z.send_btn.top + 8.0),
            Some(AiAction::Send)
        );
    }
}
