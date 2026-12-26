pub mod animation;
pub mod dcomp;
pub mod eyes;
pub mod views;

use std::time::Instant;

use windows::core::PCWSTR;
use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::{
    ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_CAP_STYLE_ROUND, D2D1_LINE_JOIN_ROUND,
    D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, IDWriteTypography, DWRITE_FONT_FEATURE,
    DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET};

use self::animation::{
    AnimFrame, AUTOHIDE_HOTZONE_H_DIP, AUTOHIDE_HOTZONE_W_DIP, COLLAPSED_IDLE_W_DIP,
    EXPANDED_W_DIP, HAIRLINE_H_DIP, HAIRLINE_R_DIP, HAIRLINE_W_DIP, HOVER_PEEK_W_DIP,
};
use self::dcomp::DCompPipeline;
use self::eyes::{CollapsedVisualState, EyeVisual, EYE_GAP_DIP, EYE_W_DIP};
use self::views::ai_translate::AiHitZones;
use self::views::currency::CurrencyHitZones;
use self::views::hardware::HardwareHitZones;
use self::views::pomodoro::PomodoroHitZones;
use self::views::quick_controls::QuickHitZones;
use self::views::{draw_text, rgba, DipRect};
use crate::state::{AppMode, AppState, HoverTarget, Tab};
use crate::win32::{wide_null, RobiError};

pub struct ExpandedHitZones {
    pub tabs: [(Tab, DipRect); 5],
    pub sleep_btn: DipRect,
    pub collapse_btn: DipRect,
    pub pomodoro: PomodoroHitZones,
    pub hardware: HardwareHitZones,
    pub quick: QuickHitZones,
    pub currency: CurrencyHitZones,
    pub ai: AiHitZones,
}

impl ExpandedHitZones {
    pub fn compute() -> Self {
        let mut x = 14.0_f32;
        let top = 14.0_f32;
        let h = 32.0_f32;
        let tab_w = 60.0_f32;
        let tab_gap = 4.0_f32;

        let tabs = [
            (Tab::Focus, DipRect::new(x, top, tab_w, h)),
            (
                Tab::Hardware,
                DipRect::new(x + tab_w + tab_gap, top, 70.0, h),
            ),
            (
                Tab::Quick,
                DipRect::new(
                    {
                        x += tab_w + tab_gap + 70.0 + tab_gap;
                        x
                    },
                    top,
                    58.0,
                    h,
                ),
            ),
            (Tab::Fx, DipRect::new(x + 62.0, top, 44.0, h)),
            (Tab::Ask, DipRect::new(x + 110.0, top, 48.0, h)),
        ];

        let collapse_btn = DipRect::new(EXPANDED_W_DIP - 14.0 - 28.0, 16.0, 28.0, 28.0);
        let sleep_btn = DipRect::new(collapse_btn.left - 32.0, 16.0, 28.0, 28.0);

        Self {
            tabs,
            sleep_btn,
            collapse_btn,
            pomodoro: PomodoroHitZones::compute(),
            hardware: HardwareHitZones::compute(),
            quick: QuickHitZones::compute(),
            currency: CurrencyHitZones::compute(),
            ai: AiHitZones::compute(),
        }
    }

    pub fn hit_test(&self, state: &AppState, x_dip: f32, y_dip: f32) -> HoverTarget {
        for (tab, rect) in self.tabs {
            if rect.contains(x_dip, y_dip) {
                return HoverTarget::Tab(tab);
            }
        }
        if self.sleep_btn.contains(x_dip, y_dip) {
            return HoverTarget::SleepBtn;
        }
        if self.collapse_btn.contains(x_dip, y_dip) {
            return HoverTarget::CollapseBtn;
        }
        match state.active_tab {
            Tab::Focus => {
                if let Some(a) = self.pomodoro.hit_test(x_dip, y_dip) {
                    return HoverTarget::Pomodoro(a);
                }
            }
            Tab::Hardware => {
                let row_count = state
                    .hardware
                    .snapshot
                    .as_ref()
                    .map(|s| s.top_processes.len())
                    .unwrap_or(0);
                let show_hint = state.gaming.notify_denied && state.hardware.status_msg.is_none();
                if let Some(a) = self.hardware.hit_test(x_dip, y_dip, row_count, show_hint) {
                    return HoverTarget::Hardware(a);
                }
            }
            Tab::Quick => {
                let can_cycle = state.brightness.monitors.len() > 1;
                if let Some(a) = self.quick.hit_test(x_dip, y_dip, can_cycle) {
                    return HoverTarget::Quick(a);
                }
            }
            Tab::Fx => {
                if let Some(a) = self.currency.hit_test(x_dip, y_dip) {
                    return HoverTarget::Currency(a);
                }
            }
            Tab::Ask => {
                if let Some(a) = self.ai.hit_test(&state.ai, x_dip, y_dip) {
                    return HoverTarget::Ai(a);
                }
            }
        }
        HoverTarget::None
    }
}

struct TextFormats {
    wordmark: IDWriteTextFormat,
    tab: IDWriteTextFormat,
    display: IDWriteTextFormat,
    heading: IDWriteTextFormat,
    body: IDWriteTextFormat,
    caption: IDWriteTextFormat,
    caption_center: IDWriteTextFormat,
    glyph: IDWriteTextFormat,
    typography_tnum: IDWriteTypography,
}

impl TextFormats {
    fn new(factory: &IDWriteFactory) -> Result<Self, RobiError> {
        let family = pick_font_family(factory);
        let display_family = pick_font_family_or(factory, "Segoe UI Variable Display", family);

        // SAFETY: Creates DirectWrite typography enabling tabular numerals (tnum).
        let typography_tnum = unsafe { factory.CreateTypography() }
            .map_err(|e| RobiError::from_hr("CreateTypography", e))?;
        let feat = DWRITE_FONT_FEATURE {
            nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
            parameter: 1,
        };
        // SAFETY: Enables OpenType tabular figures feature on typography object.
        unsafe { typography_tnum.AddFontFeature(feat) }
            .map_err(|e| RobiError::from_hr("AddFontFeature(tnum)", e))?;

        Ok(Self {
            wordmark: make_format(
                factory,
                family,
                12.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            tab: make_format(
                factory,
                family,
                12.0,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            display: make_format(
                factory,
                display_family,
                40.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            heading: make_format(
                factory,
                display_family,
                19.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            body: make_format(
                factory,
                family,
                12.5,
                DWRITE_FONT_WEIGHT_REGULAR,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            caption: make_format(
                factory,
                family,
                11.0,
                DWRITE_FONT_WEIGHT_REGULAR,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            caption_center: make_format(
                factory,
                family,
                11.0,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            glyph: make_format(
                factory,
                family,
                13.0,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            typography_tnum,
        })
    }
}

fn pick_font_family(factory: &IDWriteFactory) -> &'static str {
    pick_font_family_or(factory, "Segoe UI Variable Text", "Segoe UI")
}

fn pick_font_family_or(
    factory: &IDWriteFactory,
    preferred: &'static str,
    fallback: &'static str,
) -> &'static str {
    let mut collection = None;
    // SAFETY: Queries system font collection without modifying fonts.
    if unsafe { factory.GetSystemFontCollection(&mut collection, false) }.is_ok() {
        if let Some(col) = collection {
            let name = wide_null(preferred);
            let mut idx = 0u32;
            let mut exists = false.into();
            // SAFETY: name is null-terminated UTF-16 and out pointers are stack locals.
            if unsafe { col.FindFamilyName(PCWSTR(name.as_ptr()), &mut idx, &mut exists) }.is_ok()
                && exists.as_bool()
            {
                return preferred;
            }
        }
    }
    fallback
}

fn make_format(
    factory: &IDWriteFactory,
    family: &str,
    size_dip: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
    valign: windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT,
) -> Result<IDWriteTextFormat, RobiError> {
    let fam_w = wide_null(family);
    let loc_w = wide_null("en-us");
    // SAFETY: String buffers remain pinned throughout CreateTextFormat.
    let fmt = unsafe {
        factory.CreateTextFormat(
            PCWSTR(fam_w.as_ptr()),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size_dip,
            PCWSTR(loc_w.as_ptr()),
        )
    }
    .map_err(|e| RobiError::from_hr("CreateTextFormat", e))?;
    // SAFETY: Configures alignment and wrapping on freshly created text format.
    unsafe {
        let _ = fmt.SetTextAlignment(align);
        let _ = fmt.SetParagraphAlignment(valign);
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
    }
    Ok(fmt)
}

pub struct Renderer {
    hwnd: HWND,
    dpi_scale: f32,
    pipeline: DCompPipeline,
    formats: TextFormats,
    brush: ID2D1SolidColorBrush,
    round_stroke: ID2D1StrokeStyle,
    hit_zones: ExpandedHitZones,
}

impl Renderer {
    pub fn new(hwnd: HWND, dpi_scale: f32) -> Result<Self, RobiError> {
        let pipeline = DCompPipeline::new(hwnd, dpi_scale)?;
        let formats = TextFormats::new(&pipeline.dwrite_factory)?;
        let color = rgba(255, 255, 255, 1.0);
        // SAFETY: d2d_context is initialized and valid on the UI thread.
        let brush = unsafe { pipeline.d2d_context.CreateSolidColorBrush(&color, None) }
            .map_err(|e| RobiError::from_hr("CreateSolidColorBrush", e))?;

        let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 2.0,
            ..Default::default()
        };
        // SAFETY: Creates round-cap stroke style for Robi Eyes Happy arcs and Sleepy lines.
        let round_stroke = unsafe {
            windows::Win32::Graphics::Direct2D::ID2D1Factory::CreateStrokeStyle(
                &pipeline.d2d_factory,
                &stroke_props,
                None,
            )
        }
        .map_err(|e| RobiError::from_hr("CreateStrokeStyle", e))?;

        Ok(Self {
            hwnd,
            dpi_scale,
            pipeline,
            formats,
            brush,
            round_stroke,
            hit_zones: ExpandedHitZones::compute(),
        })
    }

    pub fn hit_zones(&self) -> &ExpandedHitZones {
        &self.hit_zones
    }

    pub fn resize_for_dpi(&mut self, dpi_scale: f32) -> Result<(), RobiError> {
        self.dpi_scale = dpi_scale;
        self.pipeline.resize_for_dpi(dpi_scale)
    }

    pub fn render(
        &mut self,
        state: &AppState,
        frame: AnimFrame,
        win_w_dip: f32,
        win_h_dip: f32,
        eye_visual: Option<EyeVisual>,
        now: Instant,
    ) -> Result<(), RobiError> {
        if let Err(err) = self.draw_inner(state, frame, win_w_dip, win_h_dip, eye_visual, now) {
            if matches!(err, RobiError::HResult { code, .. } if code == DXGI_ERROR_DEVICE_REMOVED.0 || code == DXGI_ERROR_DEVICE_RESET.0)
            {
                *self = Self::new(self.hwnd, self.dpi_scale)?;
                return self.draw_inner(state, frame, win_w_dip, win_h_dip, eye_visual, now);
            }
            return Err(err);
        }
        Ok(())
    }

    fn draw_inner(
        &self,
        state: &AppState,
        frame: AnimFrame,
        win_w_dip: f32,
        _win_h_dip: f32,
        eye_visual: Option<EyeVisual>,
        now: Instant,
    ) -> Result<(), RobiError> {
        let ctx = &self.pipeline.d2d_context;
        let s = self.dpi_scale;

        // Static click-through GamingHud pill (no animations, no eye timers).
        if state.mode == AppMode::GamingHud {
            let w_px = views::gaming_hud::GAMING_HUD_W_DIP * s;
            let h_px = views::gaming_hud::GAMING_HUD_H_DIP * s;
            let r_px = views::gaming_hud::GAMING_HUD_R_DIP * s;
            self.pipeline.set_clip_rect_px(0.0, 0.0, w_px, h_px, r_px);
            // SAFETY: Draws single static pill between BeginDraw and EndDraw.
            unsafe {
                ctx.BeginDraw();
                ctx.Clear(Some(&rgba(0, 0, 0, 0.0)));
                views::gaming_hud::draw(
                    ctx,
                    &self.pipeline.dwrite_factory,
                    &self.formats.typography_tnum,
                    &self.brush,
                    &self.formats.caption_center,
                    &state.gaming,
                );
                if let Err(e) = ctx.EndDraw(None, None) {
                    return Err(RobiError::from_hr("EndDraw(GamingHud)", e));
                }
            }
            if !self.pipeline.present_and_commit()? {
                return Err(RobiError::HResult {
                    context: "DXGI device lost",
                    code: DXGI_ERROR_DEVICE_REMOVED.0,
                });
            }
            return Ok(());
        }

        // OLED Auto-Hide: 0 lit pixels, 0 Robi Eyes, 0 timers (invisible 180x4 hotzone).
        if state.mode == AppMode::Collapsed
            && state.collapsed_visual == CollapsedVisualState::AutoHidden
        {
            self.pipeline.set_clip_rect_px(
                0.0,
                0.0,
                AUTOHIDE_HOTZONE_W_DIP * s,
                AUTOHIDE_HOTZONE_H_DIP * s,
                0.0,
            );
            // SAFETY: Clears surface fully transparent between BeginDraw and EndDraw.
            unsafe {
                ctx.BeginDraw();
                ctx.Clear(Some(&rgba(0, 0, 0, 0.0)));
                if let Err(e) = ctx.EndDraw(None, None) {
                    return Err(RobiError::from_hr("EndDraw(AutoHidden)", e));
                }
            }
            if !self.pipeline.present_and_commit()? {
                return Err(RobiError::HResult {
                    context: "DXGI device lost",
                    code: DXGI_ERROR_DEVICE_REMOVED.0,
                });
            }
            return Ok(());
        }

        // OLED Hairline: ultra-thin 120x3 DIP bar at 30% opacity, NO Robi Eyes.
        if state.mode == AppMode::Collapsed
            && state.collapsed_visual == CollapsedVisualState::Hairline
        {
            let bar = DipRect::new(0.0, 0.0, HAIRLINE_W_DIP, HAIRLINE_H_DIP);
            self.pipeline.set_clip_rect_px(
                0.0,
                0.0,
                HAIRLINE_W_DIP * s,
                HAIRLINE_H_DIP * s,
                HAIRLINE_R_DIP * s,
            );
            // SAFETY: Draws single low-luminance hairline bar between BeginDraw and EndDraw.
            unsafe {
                ctx.BeginDraw();
                ctx.Clear(Some(&rgba(0, 0, 0, 0.0)));
                self.brush.SetColor(&rgba(244, 244, 246, 0.30));
                ctx.FillRoundedRectangle(&bar.to_rounded(HAIRLINE_R_DIP), &self.brush);
                if let Err(e) = ctx.EndDraw(None, None) {
                    return Err(RobiError::from_hr("EndDraw(Hairline)", e));
                }
            }
            if !self.pipeline.present_and_commit()? {
                return Err(RobiError::HResult {
                    context: "DXGI device lost",
                    code: DXGI_ERROR_DEVICE_REMOVED.0,
                });
            }
            return Ok(());
        }

        // Center pill horizontally inside the active HWND width (with room for spring overshoot).
        let left_dip = ((win_w_dip - frame.width_dip) * 0.5).max(0.0);
        let card_origin_x = ((win_w_dip - EXPANDED_W_DIP) * 0.5).max(0.0);
        let outer = DipRect::new(left_dip, 0.0, frame.width_dip, frame.height_dip);
        let stroke_rect = DipRect::new(
            left_dip + 0.5,
            0.5,
            (frame.width_dip - 1.0).max(1.0),
            (frame.height_dip - 1.0).max(1.0),
        );

        self.pipeline.set_clip_rect_px(
            outer.left * s,
            outer.top * s,
            outer.right * s,
            outer.bottom * s,
            frame.radius_dip * s,
        );

        // SAFETY: All Direct2D draw calls execute strictly between BeginDraw and EndDraw.
        unsafe {
            ctx.BeginDraw();
            ctx.Clear(Some(&rgba(0, 0, 0, 0.0)));

            // Unified anti-aliased dark glass pill/card (0.92 collapsed, 0.95 expanded for legibility).
            let bg_alpha = 0.92 + 0.03 * frame.content_opacity.clamp(0.0, 1.0);
            self.brush.SetColor(&rgba(16, 16, 20, bg_alpha));
            ctx.FillRoundedRectangle(&outer.to_rounded(frame.radius_dip), &self.brush);

            // Crisp 1px specular border.
            self.brush.SetColor(&rgba(255, 255, 255, 0.14));
            ctx.DrawRoundedRectangle(
                &stroke_rect.to_rounded(frame.radius_dip),
                &self.brush,
                1.0,
                None,
            );

            if frame.content_opacity < 0.05 {
                let fade = (1.0 - frame.content_opacity / 0.05).clamp(0.0, 1.0);
                self.draw_collapsed_contents(
                    state,
                    outer,
                    state.hover == HoverTarget::CollapsedPill,
                    eye_visual,
                    fade,
                    frame.peek_label_opacity,
                    now,
                );
            } else {
                // Shift expanded layout smoothly into the centered card origin inside 444x316 morph HWND.
                let tx = windows_numerics_translation(card_origin_x, 0.0);
                ctx.SetTransform(&tx);
                self.draw_expanded_contents(state, now, frame.content_opacity);
                let ident = windows_numerics_translation(0.0, 0.0);
                ctx.SetTransform(&ident);
            }

            if let Err(e) = ctx.EndDraw(None, None) {
                return Err(RobiError::from_hr("EndDraw", e));
            }
        }

        if !self.pipeline.present_and_commit()? {
            return Err(RobiError::HResult {
                context: "DXGI device lost",
                code: DXGI_ERROR_DEVICE_REMOVED.0,
            });
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_collapsed_contents(
        &self,
        state: &AppState,
        pill: DipRect,
        hovered: bool,
        eye_visual: Option<EyeVisual>,
        opacity: f32,
        peek_label_opacity: f32,
        now: Instant,
    ) {
        let ctx = &self.pipeline.d2d_context;
        let cy = (pill.top + pill.bottom) * 0.5;

        // Brief desktop feedback pill when Gaming Mode is toggled outside fullscreen.
        if let Some(msg) = state.gaming.desktop_feedback {
            let dot = windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                point: Vector2 {
                    x: pill.left + 16.0,
                    y: cy,
                },
                radiusX: 3.5,
                radiusY: 3.5,
            };
            let dot_color = if state.gaming.enabled {
                rgba(0x22, 0xC5, 0x5E, opacity)
            } else {
                rgba(0x6E, 0x6E, 0x78, opacity)
            };
            self.brush.SetColor(&dot_color);
            ctx.FillEllipse(&dot, &self.brush);

            self.brush.SetColor(&rgba(244, 244, 246, opacity));
            draw_text(
                ctx,
                &self.brush,
                msg,
                DipRect::new(pill.left + 26.0, pill.top, pill.width() - 34.0, 28.0),
                &self.formats.caption_center,
            );
            return;
        }

        let cluster_w = EYE_W_DIP * 2.0 + EYE_GAP_DIP;

        let show_pomo_badge = state.config.general.show_pomodoro_minutes_collapsed
            && state.pomodoro.is_running()
            && peek_label_opacity < 0.05;

        // Smoothly glide Robi Eyes from centered (56 DIP idle) to left edge (180 DIP hover peek).
        let t_wide = ((pill.width() - COLLAPSED_IDLE_W_DIP)
            / (HOVER_PEEK_W_DIP - COLLAPSED_IDLE_W_DIP))
            .clamp(0.0, 1.0);
        let centered_left = pill.left + (pill.width() - cluster_w) * 0.5;
        let eye_left = if show_pomo_badge {
            pill.left + 12.0
        } else {
            centered_left + (pill.left + 14.0 - centered_left) * t_wide
        };

        if let Some(vis) = eye_visual {
            eyes::draw_eyes(
                ctx,
                &self.pipeline.d2d_factory,
                &self.brush,
                &self.round_stroke,
                vis,
                eye_left,
                cy,
                opacity,
            );
        }

        if show_pomo_badge {
            let mins = state.pomodoro.remaining_secs(now).div_ceil(60);
            self.brush.SetColor(&rgba(244, 244, 246, opacity));
            draw_text(
                ctx,
                &self.brush,
                &format!("{mins}m"),
                DipRect::new(eye_left + cluster_w + 6.0, pill.top, 42.0, 28.0),
                &self.formats.caption,
            );
        }

        // Staggered hover-peek reveal: "Robi" wordmark + chevron appear only once pill widens past 110 DIP.
        if peek_label_opacity > 0.01 {
            let label_alpha = (opacity * peek_label_opacity).clamp(0.0, 1.0);
            let text_color = if hovered {
                rgba(244, 244, 246, label_alpha)
            } else {
                rgba(196, 196, 206, label_alpha)
            };
            self.brush.SetColor(&text_color);
            let label_rect = DipRect::new(pill.left + 32.0, pill.top, pill.width() - 56.0, 28.0);
            draw_text(ctx, &self.brush, "Robi", label_rect, &self.formats.wordmark);

            let cx = pill.right - 15.0;
            let chev_color = if hovered {
                rgba(244, 244, 246, label_alpha)
            } else {
                rgba(130, 130, 142, label_alpha)
            };
            self.brush.SetColor(&chev_color);
            ctx.DrawLine(
                Vector2 {
                    x: cx - 3.5,
                    y: cy - 1.5,
                },
                Vector2 { x: cx, y: cy + 2.0 },
                &self.brush,
                1.4,
                &self.round_stroke,
            );
            ctx.DrawLine(
                Vector2 { x: cx, y: cy + 2.0 },
                Vector2 {
                    x: cx + 3.5,
                    y: cy - 1.5,
                },
                &self.brush,
                1.4,
                &self.round_stroke,
            );
        }
    }

    unsafe fn draw_expanded_contents(&self, state: &AppState, now: Instant, alpha: f32) {
        let ctx = &self.pipeline.d2d_context;

        // Top tab strip (sentence case, restrained active fill).
        for (tab, rect) in self.hit_zones.tabs {
            let active = tab == state.active_tab;
            let hovered = state.hover == HoverTarget::Tab(tab);
            if active {
                self.brush.SetColor(&rgba(255, 255, 255, 0.14 * alpha));
                ctx.FillRoundedRectangle(&rect.to_rounded(9.0), &self.brush);
            } else if hovered {
                self.brush.SetColor(&rgba(255, 255, 255, 0.08 * alpha));
                ctx.FillRoundedRectangle(&rect.to_rounded(9.0), &self.brush);
            }
            self.brush.SetColor(&if active {
                rgba(244, 244, 246, alpha)
            } else {
                rgba(168, 168, 179, alpha)
            });
            draw_text(ctx, &self.brush, tab.label(), rect, &self.formats.tab);
        }

        // Sleep and Collapse utility buttons.
        if state.hover == HoverTarget::SleepBtn {
            self.brush.SetColor(&rgba(255, 255, 255, 0.10 * alpha));
            ctx.FillRoundedRectangle(&self.hit_zones.sleep_btn.to_rounded(8.0), &self.brush);
        }
        self.brush.SetColor(&rgba(168, 168, 179, alpha));
        draw_text(
            ctx,
            &self.brush,
            "z",
            self.hit_zones.sleep_btn,
            &self.formats.glyph,
        );

        if state.hover == HoverTarget::CollapseBtn {
            self.brush.SetColor(&rgba(255, 255, 255, 0.10 * alpha));
            ctx.FillRoundedRectangle(&self.hit_zones.collapse_btn.to_rounded(8.0), &self.brush);
        }
        self.brush.SetColor(&rgba(168, 168, 179, alpha));
        let c = self.hit_zones.collapse_btn;
        let cx = (c.left + c.right) * 0.5;
        let cy = (c.top + c.bottom) * 0.5;
        ctx.DrawLine(
            Vector2 {
                x: cx - 4.0,
                y: cy + 2.0,
            },
            Vector2 { x: cx, y: cy - 2.0 },
            &self.brush,
            1.5,
            &self.round_stroke,
        );
        ctx.DrawLine(
            Vector2 { x: cx, y: cy - 2.0 },
            Vector2 {
                x: cx + 4.0,
                y: cy + 2.0,
            },
            &self.brush,
            1.5,
            &self.round_stroke,
        );

        // Hairline divider below header.
        self.brush.SetColor(&rgba(255, 255, 255, 0.10 * alpha));
        ctx.DrawLine(
            Vector2 { x: 14.0, y: 54.0 },
            Vector2 {
                x: EXPANDED_W_DIP - 14.0,
                y: 54.0,
            },
            &self.brush,
            1.0,
            None,
        );

        match state.active_tab {
            Tab::Focus => {
                let hov = match state.hover {
                    HoverTarget::Pomodoro(a) => Some(a),
                    _ => None,
                };
                views::pomodoro::draw(
                    ctx,
                    &self.pipeline.dwrite_factory,
                    &self.formats.typography_tnum,
                    &self.brush,
                    &self.formats.display,
                    &self.formats.tab,
                    &self.formats.caption_center,
                    &state.pomodoro,
                    &self.hit_zones.pomodoro,
                    hov,
                    now,
                    alpha,
                );
            }
            Tab::Hardware => {
                let hov = match state.hover {
                    HoverTarget::Hardware(a) => Some(a),
                    _ => None,
                };
                views::hardware::draw(
                    ctx,
                    &self.pipeline.dwrite_factory,
                    &self.formats.typography_tnum,
                    &self.brush,
                    &self.formats.heading,
                    &self.formats.body,
                    &self.formats.caption,
                    &self.formats.caption_center,
                    &state.hardware,
                    state.gaming.enabled,
                    state.gaming.notify_denied,
                    &self.hit_zones.hardware,
                    hov,
                    now,
                    alpha,
                );
            }
            Tab::Quick => {
                let hov = match state.hover {
                    HoverTarget::Quick(a) => Some(a),
                    _ => None,
                };
                views::quick_controls::draw(
                    ctx,
                    &self.pipeline.dwrite_factory,
                    &self.formats.typography_tnum,
                    &self.brush,
                    &self.round_stroke,
                    &self.formats.tab,
                    &self.formats.body,
                    &self.formats.caption,
                    &self.formats.caption_center,
                    &state.quick,
                    &state.brightness,
                    &self.hit_zones.quick,
                    hov,
                    alpha,
                );
            }
            Tab::Fx => {
                let hov = match state.hover {
                    HoverTarget::Currency(a) => Some(a),
                    _ => None,
                };
                views::currency::draw(
                    ctx,
                    &self.pipeline.dwrite_factory,
                    &self.formats.typography_tnum,
                    &self.brush,
                    &self.formats.heading,
                    &self.formats.tab,
                    &self.formats.caption,
                    &self.formats.caption_center,
                    &state.currency,
                    &self.hit_zones.currency,
                    hov,
                    alpha,
                );
            }
            Tab::Ask => {
                let hov = match state.hover {
                    HoverTarget::Ai(a) => Some(a),
                    _ => None,
                };
                views::ai_translate::draw(
                    ctx,
                    &self.brush,
                    &self.formats.tab,
                    &self.formats.body,
                    &self.formats.caption,
                    &self.formats.caption_center,
                    &state.ai,
                    &self.hit_zones.ai,
                    hov,
                    alpha,
                );
            }
        }

        if !state.hotkey_conflicts.is_empty()
            && !matches!(state.active_tab, Tab::Focus | Tab::Quick)
        {
            self.brush.SetColor(&rgba(234, 179, 8, alpha));
            let warn = format!("Hotkey conflict: {}", state.hotkey_conflicts);
            draw_text(
                ctx,
                &self.brush,
                &warn,
                DipRect::new(22.0, 258.0, 376.0, 20.0),
                &self.formats.caption,
            );
        }
    }
}

fn windows_numerics_translation(x: f32, y: f32) -> windows::Foundation::Numerics::Matrix3x2 {
    windows::Foundation::Numerics::Matrix3x2 {
        m11: 1.0,
        m12: 0.0,
        m21: 0.0,
        m22: 1.0,
        m31: x,
        m32: y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expanded_hit_zones_do_not_overlap() {
        let z = ExpandedHitZones::compute();
        for (i, (_, r1)) in z.tabs.iter().enumerate() {
            for (_, r2) in z.tabs.iter().skip(i + 1) {
                assert!(r1.right <= r2.left || r2.right <= r1.left);
            }
            assert!(r1.right <= z.sleep_btn.left);
        }
        assert!(z.sleep_btn.right <= z.collapse_btn.left);
        let dummy = AppState::new(crate::win32::window::MonitorLayout::default(), &[]);
        assert_eq!(z.hit_test(&dummy, 40.0, 30.0), HoverTarget::Tab(Tab::Focus));
        assert_eq!(
            z.hit_test(
                &dummy,
                z.collapse_btn.left + 10.0,
                z.collapse_btn.top + 10.0
            ),
            HoverTarget::CollapseBtn
        );
    }
}
