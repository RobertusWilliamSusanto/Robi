pub mod animation;
pub mod dcomp;
pub mod dwrite;
pub mod eyes;
pub mod views;

use std::time::Instant;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::{
    ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_CAP_STYLE_ROUND, D2D1_LINE_JOIN_ROUND,
    D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET};

use self::animation::{
    AnimFrame, AUTOHIDE_HOTZONE_H_DIP, AUTOHIDE_HOTZONE_W_DIP, COLLAPSED_IDLE_W_DIP,
    EXPANDED_W_DIP, HAIRLINE_H_DIP, HAIRLINE_R_DIP, HAIRLINE_W_DIP, HOVER_PEEK_W_DIP,
};
use self::dcomp::DCompPipeline;
use self::dwrite::TextFormats;
use self::eyes::{CollapsedVisualState, EyeVisual, EYE_GAP_DIP, EYE_W_DIP};
use self::views::ai_translate::AiHitZones;
use self::views::currency::CurrencyHitZones;
use self::views::hardware::HardwareHitZones;
use self::views::notes::NotesHitZones;
use self::views::pomodoro::PomodoroHitZones;
use self::views::quick_controls::QuickHitZones;
use self::views::{draw_text, rgba, DipRect};
use crate::modules::updater::UpdateAction;
use crate::state::{AppMode, AppState, HoverTarget, LinkModalAction, PairingModalData, Tab};
use crate::win32::RobiError;

pub struct LinkModalZones {
    pub copy_btn: DipRect,
    pub cancel_btn: DipRect,
}

impl LinkModalZones {
    pub fn compute() -> Self {
        Self {
            copy_btn: DipRect::new(222.0, 212.0, 84.0, 28.0),
            cancel_btn: DipRect::new(314.0, 212.0, 74.0, 28.0),
        }
    }
}

pub struct UpdateBannerZones {
    pub bar: DipRect,
    pub label_rect: DipRect,
    pub open_btn: DipRect,
    pub dismiss_btn: DipRect,
}

impl UpdateBannerZones {
    pub fn for_tab(tab: Tab) -> Self {
        let bar = match tab {
            Tab::Quick => DipRect::new(14.0, 256.0, 356.0, 24.0),
            Tab::Focus | Tab::Hardware | Tab::Fx | Tab::Ask | Tab::Notes => {
                DipRect::new(14.0, 273.0, 392.0, 20.0)
            }
        };
        let dismiss_btn = DipRect::new(bar.right - 56.0, bar.top + 1.0, 54.0, bar.height() - 2.0);
        let open_btn = DipRect::new(
            dismiss_btn.left - 48.0,
            bar.top + 1.0,
            44.0,
            bar.height() - 2.0,
        );
        let label_rect = DipRect::new(
            bar.left + 8.0,
            bar.top,
            open_btn.left - bar.left - 12.0,
            bar.height(),
        );
        Self {
            bar,
            label_rect,
            open_btn,
            dismiss_btn,
        }
    }
}

pub struct ExpandedHitZones {
    pub tabs: [(Tab, DipRect); 6],
    pub sleep_btn: DipRect,
    pub collapse_btn: DipRect,
    pub pomodoro: PomodoroHitZones,
    pub hardware: HardwareHitZones,
    pub quick: QuickHitZones,
    pub currency: CurrencyHitZones,
    pub ai: AiHitZones,
    pub notes: NotesHitZones,
}

impl ExpandedHitZones {
    pub fn compute() -> Self {
        let mut x = 14.0_f32;
        let top = 14.0_f32;
        let h = 32.0_f32;
        let gap = 3.0_f32;

        let widths = [
            (Tab::Focus, 52.0_f32),
            (Tab::Hardware, 70.0_f32),
            (Tab::Quick, 52.0_f32),
            (Tab::Fx, 38.0_f32),
            (Tab::Ask, 44.0_f32),
            (Tab::Notes, 54.0_f32),
        ];
        let mut tabs = [(Tab::Focus, DipRect::new(0.0, 0.0, 0.0, 0.0)); 6];
        for (i, (tab, w)) in widths.into_iter().enumerate() {
            tabs[i] = (tab, DipRect::new(x, top, w, h));
            x += w + gap;
        }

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
            notes: NotesHitZones::compute(),
        }
    }

    pub fn hit_test(&self, state: &AppState, x_dip: f32, y_dip: f32) -> HoverTarget {
        if state.link.pairing_modal.is_some() {
            let zones = LinkModalZones::compute();
            if zones.copy_btn.contains(x_dip, y_dip) {
                return HoverTarget::LinkModal(LinkModalAction::CopyUri);
            }
            if zones.cancel_btn.contains(x_dip, y_dip) {
                return HoverTarget::LinkModal(LinkModalAction::Cancel);
            }
            if self.collapse_btn.contains(x_dip, y_dip) {
                return HoverTarget::CollapseBtn;
            }
            return HoverTarget::None;
        }
        if state.mode == AppMode::Expanded
            && state
                .updater
                .visible_update(&state.config.updates.dismissed_version)
                .is_some()
        {
            let banner = UpdateBannerZones::for_tab(state.active_tab);
            if banner.open_btn.contains(x_dip, y_dip) {
                return HoverTarget::Update(UpdateAction::Open);
            }
            if banner.dismiss_btn.contains(x_dip, y_dip) {
                return HoverTarget::Update(UpdateAction::Dismiss);
            }
            if banner.bar.contains(x_dip, y_dip) {
                return HoverTarget::None;
            }
        }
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
            Tab::Notes => {
                if let Some(a) = self.notes.hit_test(&state.notes, x_dip, y_dip) {
                    return HoverTarget::Notes(a);
                }
            }
        }
        HoverTarget::None
    }
}

pub struct Renderer {
    hwnd: HWND,
    dpi_scale: f32,
    requested_font: String,
    resolved_font: String,
    pipeline: DCompPipeline,
    formats: TextFormats,
    brush: ID2D1SolidColorBrush,
    round_stroke: ID2D1StrokeStyle,
    hit_zones: ExpandedHitZones,
}

impl Renderer {
    pub fn new(hwnd: HWND, dpi_scale: f32, font_family: &str) -> Result<Self, RobiError> {
        let pipeline = DCompPipeline::new(hwnd, dpi_scale)?;
        let (formats, resolved_font) = TextFormats::new(&pipeline.dwrite_factory, font_family)?;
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
            requested_font: font_family.to_string(),
            resolved_font,
            pipeline,
            formats,
            brush,
            round_stroke,
            hit_zones: ExpandedHitZones::compute(),
        })
    }

    pub fn resolved_font(&self) -> &str {
        &self.resolved_font
    }

    pub fn set_font_family(&mut self, font_family: &str) -> Result<(), RobiError> {
        let (formats, resolved_font) =
            TextFormats::new(&self.pipeline.dwrite_factory, font_family)?;
        self.formats = formats;
        self.requested_font = font_family.to_string();
        self.resolved_font = resolved_font;
        Ok(())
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
                *self = Self::new(self.hwnd, self.dpi_scale, &self.requested_font)?;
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
        let cluster_w = EYE_W_DIP * 2.0 + EYE_GAP_DIP;

        let show_lyrics =
            state.config.lyrics.enabled && state.lyrics.is_playing() && peek_label_opacity < 0.05;
        let show_pomo_badge = !show_lyrics
            && state.config.general.show_pomodoro_minutes_collapsed
            && state.pomodoro.is_running()
            && peek_label_opacity < 0.05;

        // Smoothly glide Robi Eyes from centered (56 DIP idle) to left edge (180 DIP hover peek).
        let t_wide = ((pill.width() - COLLAPSED_IDLE_W_DIP)
            / (HOVER_PEEK_W_DIP - COLLAPSED_IDLE_W_DIP))
            .clamp(0.0, 1.0);
        let centered_left = pill.left + (pill.width() - cluster_w) * 0.5;
        let eye_left = if show_lyrics {
            pill.left + 10.0
        } else if show_pomo_badge {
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

        if show_lyrics {
            let (line_text, is_synced) = state.lyrics.display_line();
            views::collapsed::draw_lyrics_pill(
                ctx,
                &self.brush,
                &self.formats.lyrics,
                pill,
                eye_left + cluster_w + 7.0,
                &line_text,
                is_synced,
                hovered,
                opacity,
            );
            return;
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

        if let Some(ref modal) = state.link.pairing_modal {
            self.draw_link_pairing_modal(ctx, modal, state.hover, alpha);
            return;
        }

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
            Tab::Notes => {
                let hov = match state.hover {
                    HoverTarget::Notes(a) => Some(a),
                    _ => None,
                };
                views::notes::draw(
                    ctx,
                    &self.pipeline.dwrite_factory,
                    &self.formats.typography_tnum,
                    &self.brush,
                    &self.formats.caption,
                    &self.formats.caption_center,
                    &state.notes,
                    &self.hit_zones.notes,
                    hov,
                    alpha,
                );
            }
        }

        let visible_update = if state.mode == AppMode::Expanded {
            state
                .updater
                .visible_update(&state.config.updates.dismissed_version)
        } else {
            None
        };
        if let Some(rel) = visible_update {
            let banner = UpdateBannerZones::for_tab(state.active_tab);
            self.brush.SetColor(&rgba(18, 22, 32, 0.97 * alpha));
            ctx.FillRoundedRectangle(&banner.bar.to_rounded(7.0), &self.brush);
            self.brush.SetColor(&rgba(0x4F, 0x9C, 0xF9, 0.14 * alpha));
            ctx.FillRoundedRectangle(&banner.bar.to_rounded(7.0), &self.brush);
            self.brush.SetColor(&rgba(0x4F, 0x9C, 0xF9, 0.30 * alpha));
            ctx.DrawRoundedRectangle(&banner.bar.to_rounded(7.0), &self.brush, 1.0, None);

            let label = format!("Update {} available", rel.tag_name);
            self.brush.SetColor(&rgba(244, 244, 246, alpha));
            draw_text(
                ctx,
                &self.brush,
                &label,
                banner.label_rect,
                &self.formats.caption,
            );

            let open_hover = state.hover == HoverTarget::Update(UpdateAction::Open);
            self.brush.SetColor(&rgba(
                0x4F,
                0x9C,
                0xF9,
                if open_hover {
                    0.38 * alpha
                } else {
                    0.24 * alpha
                },
            ));
            ctx.FillRoundedRectangle(&banner.open_btn.to_rounded(5.0), &self.brush);
            self.brush.SetColor(&rgba(244, 244, 246, alpha));
            draw_text(
                ctx,
                &self.brush,
                "Open",
                banner.open_btn,
                &self.formats.caption_center,
            );

            let dismiss_hover = state.hover == HoverTarget::Update(UpdateAction::Dismiss);
            self.brush.SetColor(&rgba(
                255,
                255,
                255,
                if dismiss_hover {
                    0.15 * alpha
                } else {
                    0.08 * alpha
                },
            ));
            ctx.FillRoundedRectangle(&banner.dismiss_btn.to_rounded(5.0), &self.brush);
            self.brush.SetColor(&rgba(180, 180, 192, alpha));
            draw_text(
                ctx,
                &self.brush,
                "Dismiss",
                banner.dismiss_btn,
                &self.formats.caption_center,
            );
        } else if !state.hotkey_conflicts.is_empty()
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

    unsafe fn draw_link_pairing_modal(
        &self,
        ctx: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
        modal: &PairingModalData,
        hover: HoverTarget,
        alpha: f32,
    ) {
        let zones = LinkModalZones::compute();
        let card = DipRect::new(14.0, 66.0, EXPANDED_W_DIP - 28.0, 212.0);
        self.brush.SetColor(&rgba(255, 255, 255, 0.04 * alpha));
        ctx.FillRoundedRectangle(&card.to_rounded(12.0), &self.brush);

        // Crisp white quiet zone around pure black QR modules for reliable phone scanning.
        let qr_box_size = 172.0_f32;
        let qr_box = DipRect::new(28.0, 84.0, qr_box_size, qr_box_size);
        self.brush.SetColor(&rgba(255, 255, 255, alpha));
        ctx.FillRoundedRectangle(&qr_box.to_rounded(8.0), &self.brush);

        if modal.qr_size > 0 && modal.qr_modules.len() == modal.qr_size * modal.qr_size {
            let quiet = 10.0_f32;
            let cell = (qr_box_size - quiet * 2.0) / modal.qr_size as f32;
            self.brush.SetColor(&rgba(0, 0, 0, alpha));
            for y in 0..modal.qr_size {
                for x in 0..modal.qr_size {
                    if modal.qr_modules[y * modal.qr_size + x] {
                        let r = windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                            left: qr_box.left + quiet + x as f32 * cell,
                            top: qr_box.top + quiet + y as f32 * cell,
                            right: qr_box.left + quiet + (x + 1) as f32 * cell + 0.15,
                            bottom: qr_box.top + quiet + (y + 1) as f32 * cell + 0.15,
                        };
                        ctx.FillRectangle(&r, &self.brush);
                    }
                }
            }
        }

        self.brush.SetColor(&rgba(244, 244, 246, alpha));
        draw_text(
            ctx,
            &self.brush,
            "Pair Android (Robi Link)",
            DipRect::new(222.0, 86.0, 170.0, 24.0),
            &self.formats.heading,
        );
        self.brush.SetColor(&rgba(168, 168, 179, alpha));
        draw_text(
            ctx,
            &self.brush,
            &modal.endpoint,
            DipRect::new(222.0, 118.0, 170.0, 20.0),
            &self.formats.body,
        );
        draw_text(
            ctx,
            &self.brush,
            &format!("Key FP: {}", modal.fingerprint),
            DipRect::new(222.0, 142.0, 170.0, 20.0),
            &self.formats.caption,
        );
        draw_text(
            ctx,
            &self.brush,
            "Expires in 120s. LAN only.",
            DipRect::new(222.0, 168.0, 170.0, 20.0),
            &self.formats.caption,
        );

        let copy_hov = hover == HoverTarget::LinkModal(LinkModalAction::CopyUri);
        self.brush.SetColor(&rgba(
            0x4F,
            0x9C,
            0xF9,
            if copy_hov { 0.36 * alpha } else { 0.24 * alpha },
        ));
        ctx.FillRoundedRectangle(&zones.copy_btn.to_rounded(7.0), &self.brush);
        self.brush.SetColor(&rgba(244, 244, 246, alpha));
        draw_text(
            ctx,
            &self.brush,
            "Copy URI",
            zones.copy_btn,
            &self.formats.caption_center,
        );

        let cancel_hov = hover == HoverTarget::LinkModal(LinkModalAction::Cancel);
        self.brush.SetColor(&rgba(
            255,
            255,
            255,
            if cancel_hov {
                0.16 * alpha
            } else {
                0.08 * alpha
            },
        ));
        ctx.FillRoundedRectangle(&zones.cancel_btn.to_rounded(7.0), &self.brush);
        self.brush.SetColor(&rgba(244, 244, 246, alpha));
        draw_text(
            ctx,
            &self.brush,
            "Cancel",
            zones.cancel_btn,
            &self.formats.caption_center,
        );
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

    #[test]
    fn update_banner_isolates_hits_and_avoids_controls() {
        fn overlaps(a: DipRect, b: DipRect) -> bool {
            a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
        }

        let z = ExpandedHitZones::compute();
        let default_banner = UpdateBannerZones::for_tab(Tab::Focus);
        for (_, r) in z.pomodoro.presets {
            assert!(!overlaps(default_banner.bar, r));
        }
        for r in z.hardware.end_buttons {
            assert!(!overlaps(default_banner.bar, r));
        }
        assert!(!overlaps(default_banner.bar, z.currency.refresh_btn));
        assert!(!overlaps(default_banner.bar, z.ai.response_pane));
        assert!(!overlaps(default_banner.bar, z.notes.summary_pane));
        assert!(!overlaps(default_banner.bar, z.notes.show_summary_btn));
        assert!(!overlaps(
            default_banner.bar,
            z.notes.copy_summary_collapsed_btn
        ));

        let quick_banner = UpdateBannerZones::for_tab(Tab::Quick);
        assert!(!overlaps(quick_banner.bar, z.quick.settings_btn));

        let mut st = AppState::new(crate::win32::window::MonitorLayout::default(), &[]);
        st.config.updates.dismissed_version.clear();
        st.updater.latest = Some(crate::modules::updater::ReleaseInfo {
            tag_name: "v0.9.0".to_string(),
            html_url: "https://github.com/RobertusWilliamSusanto/Robi/releases/tag/v0.9.0"
                .to_string(),
        });
        st.active_tab = Tab::Hardware;
        st.gaming.notify_denied = true;

        // Hidden outside AppMode::Expanded.
        st.mode = AppMode::Collapsed;
        assert_eq!(
            z.hit_test(
                &st,
                default_banner.open_btn.left + 4.0,
                default_banner.open_btn.top + 4.0
            ),
            HoverTarget::Hardware(views::hardware::HardwareAction::OpenNotifySettings)
        );
        st.mode = AppMode::GamingHud;
        assert_eq!(
            z.hit_test(
                &st,
                default_banner.dismiss_btn.left + 4.0,
                default_banner.dismiss_btn.top + 4.0
            ),
            HoverTarget::Hardware(views::hardware::HardwareAction::OpenNotifySettings)
        );

        // Active and isolated in AppMode::Expanded.
        st.mode = AppMode::Expanded;
        assert_eq!(
            z.hit_test(
                &st,
                default_banner.open_btn.left + 4.0,
                default_banner.open_btn.top + 4.0
            ),
            HoverTarget::Update(UpdateAction::Open)
        );
        assert_eq!(
            z.hit_test(
                &st,
                default_banner.dismiss_btn.left + 4.0,
                default_banner.dismiss_btn.top + 4.0
            ),
            HoverTarget::Update(UpdateAction::Dismiss)
        );
        // Body click over Tab 2's notify_hint is consumed (does not fall through).
        assert_eq!(
            z.hit_test(
                &st,
                default_banner.label_rect.left + 8.0,
                default_banner.label_rect.top + 8.0
            ),
            HoverTarget::None
        );
    }
}
