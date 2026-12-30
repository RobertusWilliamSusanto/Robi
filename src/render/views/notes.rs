use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ELLIPSE,
};
use windows::Win32::Graphics::DirectWrite::{IDWriteFactory, IDWriteTextFormat, IDWriteTypography};

use super::{draw_tabular_text, draw_text, rgba, DipRect};
use crate::modules::ai_translate::StatusTone;
use crate::modules::notes::NotesState;
use crate::storage::notes::{MAX_NOTES, NOTE_MAX_CHARS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotesAction {
    SelectNote(u32),
    FocusEditor,
    CopyNote,
    Summarize,
    ToggleSummary,
    CopySummary,
}

pub struct NotesHitZones {
    pub note_pills: [(u32, DipRect); MAX_NOTES],
    pub counter_rect: DipRect,
    pub copy_btn: DipRect,
    pub summarize_btn: DipRect,
    pub editor_full: DipRect,
    pub editor_compact: DipRect,
    pub show_summary_btn: DipRect,
    pub copy_summary_collapsed_btn: DipRect,
    pub summary_pane: DipRect,
    pub hide_summary_btn: DipRect,
    pub copy_summary_expanded_btn: DipRect,
    pub summary_text_rect: DipRect,
}

impl NotesHitZones {
    pub fn compute() -> Self {
        let note_pills = [
            (1, DipRect::new(16.0, 62.0, 24.0, 24.0)),
            (2, DipRect::new(44.0, 62.0, 24.0, 24.0)),
            (3, DipRect::new(72.0, 62.0, 24.0, 24.0)),
            (4, DipRect::new(100.0, 62.0, 24.0, 24.0)),
            (5, DipRect::new(128.0, 62.0, 24.0, 24.0)),
        ];
        Self {
            note_pills,
            counter_rect: DipRect::new(158.0, 62.0, 94.0, 24.0),
            copy_btn: DipRect::new(258.0, 62.0, 46.0, 24.0),
            summarize_btn: DipRect::new(310.0, 62.0, 94.0, 24.0),
            editor_full: DipRect::new(16.0, 92.0, 388.0, 154.0),
            editor_compact: DipRect::new(16.0, 92.0, 388.0, 90.0),
            show_summary_btn: DipRect::new(16.0, 250.0, 108.0, 20.0),
            copy_summary_collapsed_btn: DipRect::new(310.0, 250.0, 94.0, 20.0),
            summary_pane: DipRect::new(16.0, 188.0, 388.0, 82.0),
            hide_summary_btn: DipRect::new(256.0, 191.0, 48.0, 18.0),
            copy_summary_expanded_btn: DipRect::new(308.0, 191.0, 90.0, 18.0),
            summary_text_rect: DipRect::new(24.0, 211.0, 372.0, 55.0),
        }
    }

    pub fn editor_well(&self, state: &NotesState) -> DipRect {
        if state.show_summary_pane() {
            self.editor_compact
        } else {
            self.editor_full
        }
    }

    pub fn hit_test(&self, state: &NotesState, x: f32, y: f32) -> Option<NotesAction> {
        for (id, rect) in self.note_pills {
            if rect.contains(x, y) {
                return Some(NotesAction::SelectNote(id));
            }
        }
        if self.copy_btn.contains(x, y) {
            return Some(NotesAction::CopyNote);
        }
        if self.summarize_btn.contains(x, y) {
            return Some(NotesAction::Summarize);
        }
        if self.editor_well(state).contains(x, y) {
            return Some(NotesAction::FocusEditor);
        }
        let has_summary = !state.active_note().summary.is_empty();
        if has_summary {
            if state.show_summary_pane() {
                if self.hide_summary_btn.contains(x, y) {
                    return Some(NotesAction::ToggleSummary);
                }
                if self.copy_summary_expanded_btn.contains(x, y) {
                    return Some(NotesAction::CopySummary);
                }
            } else {
                if self.show_summary_btn.contains(x, y) {
                    return Some(NotesAction::ToggleSummary);
                }
                if self.copy_summary_collapsed_btn.contains(x, y) {
                    return Some(NotesAction::CopySummary);
                }
            }
        }
        None
    }
}

/// Renders Tab 6 (Quick Notes + on-demand AI Summary) strictly inside y = 62..270.
///
/// # Safety
/// Must be called between `BeginDraw` and `EndDraw` on the UI thread.
#[allow(clippy::too_many_arguments)]
pub unsafe fn draw(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    typography: &IDWriteTypography,
    brush: &ID2D1SolidColorBrush,
    caption_fmt: &IDWriteTextFormat,
    caption_center_fmt: &IDWriteTextFormat,
    state: &NotesState,
    zones: &NotesHitZones,
    hovered: Option<NotesAction>,
    alpha: f32,
) {
    // Row 1: 5 compact note switcher pills with non-empty dot indicator.
    for (id, rect) in zones.note_pills {
        let active = state.store.active_id == id;
        let is_hover = hovered == Some(NotesAction::SelectNote(id));
        let has_content = state
            .store
            .notes
            .iter()
            .any(|n| n.id == id && !n.body.trim().is_empty());

        brush.SetColor(&rgba(
            255,
            255,
            255,
            if active {
                0.18 * alpha
            } else if is_hover {
                0.11 * alpha
            } else {
                0.05 * alpha
            },
        ));
        ctx.FillRoundedRectangle(&rect.to_rounded(6.0), brush);

        brush.SetColor(&if active {
            rgba(244, 244, 246, alpha)
        } else {
            rgba(168, 168, 179, alpha)
        });
        draw_text(ctx, brush, &id.to_string(), rect, caption_center_fmt);

        if has_content {
            brush.SetColor(&rgba(
                0x4F,
                0x9C,
                0xF9,
                if active { alpha } else { 0.7 * alpha },
            ));
            ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: windows::Foundation::Numerics::Vector2 {
                        x: rect.right - 4.0,
                        y: rect.top + 4.0,
                    },
                    radiusX: 1.8,
                    radiusY: 1.8,
                },
                brush,
            );
        }
    }

    let active_note = state.active_note();
    let len = active_note.body.chars().count();
    let counter = format!("{len}/{NOTE_MAX_CHARS}");
    brush.SetColor(&if len >= NOTE_MAX_CHARS {
        rgba(0xEA, 0xB3, 0x08, alpha)
    } else {
        rgba(140, 140, 152, alpha)
    });
    draw_tabular_text(
        ctx,
        dwrite,
        typography,
        brush,
        &counter,
        zones.counter_rect,
        caption_center_fmt,
    );

    draw_chip(
        ctx,
        brush,
        caption_center_fmt,
        zones.copy_btn,
        "Copy",
        false,
        hovered == Some(NotesAction::CopyNote),
        alpha,
    );

    let sum_hover = hovered == Some(NotesAction::Summarize);
    brush.SetColor(&rgba(
        0x4F,
        0x9C,
        0xF9,
        if sum_hover {
            0.95 * alpha
        } else {
            0.85 * alpha
        },
    ));
    ctx.FillRoundedRectangle(&zones.summarize_btn.to_rounded(7.0), brush);
    brush.SetColor(&rgba(16, 16, 20, alpha));
    draw_text(
        ctx,
        brush,
        if state.loading { "..." } else { "Summarize" },
        zones.summarize_btn,
        caption_center_fmt,
    );

    // Editor well backing the owned multiline EDIT host.
    let editor_rect = zones.editor_well(state);
    brush.SetColor(&rgba(0x1C, 0x1C, 0x22, alpha));
    ctx.FillRoundedRectangle(&editor_rect.to_rounded(9.0), brush);
    brush.SetColor(&rgba(255, 255, 255, 0.14 * alpha));
    ctx.DrawRoundedRectangle(&editor_rect.to_rounded(9.0), brush, 1.0, None);

    // Summary preview or collapsed footer (strictly above y = 270 so update banner never overlaps).
    if state.show_summary_pane() {
        let pane = zones.summary_pane;
        brush.SetColor(&rgba(24, 26, 34, 0.96 * alpha));
        ctx.FillRoundedRectangle(&pane.to_rounded(9.0), brush);
        brush.SetColor(&rgba(0x4F, 0x9C, 0xF9, 0.24 * alpha));
        ctx.DrawRoundedRectangle(&pane.to_rounded(9.0), brush, 1.0, None);

        brush.SetColor(&rgba(168, 186, 214, alpha));
        draw_text(
            ctx,
            brush,
            "Summary",
            DipRect::new(pane.left + 8.0, pane.top + 3.0, 90.0, 16.0),
            caption_fmt,
        );

        draw_chip(
            ctx,
            brush,
            caption_center_fmt,
            zones.hide_summary_btn,
            "Hide",
            false,
            hovered == Some(NotesAction::ToggleSummary),
            alpha,
        );
        draw_chip(
            ctx,
            brush,
            caption_center_fmt,
            zones.copy_summary_expanded_btn,
            "Copy summary",
            false,
            hovered == Some(NotesAction::CopySummary),
            alpha,
        );

        let clip = zones.summary_text_rect.to_d2d();
        ctx.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        brush.SetColor(&rgba(232, 234, 240, alpha));
        let text_h = ((active_note.summary.len() / 46 + 5) as f32 * 16.0).max(55.0);
        draw_text(
            ctx,
            brush,
            &active_note.summary,
            DipRect::new(
                zones.summary_text_rect.left,
                zones.summary_text_rect.top - state.summary_scroll_y_dip,
                zones.summary_text_rect.width(),
                text_h,
            ),
            caption_fmt,
        );
        ctx.PopAxisAlignedClip();
    } else if !active_note.summary.is_empty() {
        draw_chip(
            ctx,
            brush,
            caption_center_fmt,
            zones.show_summary_btn,
            "Show summary",
            false,
            hovered == Some(NotesAction::ToggleSummary),
            alpha,
        );
        if let Some(msg) = &state.status_msg {
            let color = tone_color(state.status_tone, alpha);
            brush.SetColor(&color);
            draw_text(
                ctx,
                brush,
                msg,
                DipRect::new(130.0, 250.0, 174.0, 20.0),
                caption_fmt,
            );
        }
        draw_chip(
            ctx,
            brush,
            caption_center_fmt,
            zones.copy_summary_collapsed_btn,
            "Copy summary",
            false,
            hovered == Some(NotesAction::CopySummary),
            alpha,
        );
    } else if let Some(msg) = &state.status_msg {
        let color = tone_color(state.status_tone, alpha);
        brush.SetColor(&color);
        draw_text(
            ctx,
            brush,
            msg,
            DipRect::new(18.0, 250.0, 384.0, 20.0),
            caption_fmt,
        );
    } else if state.loading {
        brush.SetColor(&rgba(168, 168, 179, alpha));
        draw_text(
            ctx,
            brush,
            "Summarizing note...",
            DipRect::new(18.0, 250.0, 384.0, 20.0),
            caption_fmt,
        );
    }
}

fn tone_color(
    tone: StatusTone,
    alpha: f32,
) -> windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
    match tone {
        StatusTone::Success => rgba(0x22, 0xC5, 0x5E, alpha),
        StatusTone::Warning => rgba(0xEA, 0xB3, 0x08, alpha),
        StatusTone::Error => rgba(0xEF, 0x44, 0x44, alpha),
        StatusTone::Info => rgba(0xA8, 0xA8, 0xB3, alpha),
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_chip(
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
            0.12 * alpha
        } else {
            0.06 * alpha
        },
    ));
    ctx.FillRoundedRectangle(&rect.to_rounded(6.0), brush);
    brush.SetColor(&if active {
        rgba(244, 244, 246, alpha)
    } else {
        rgba(200, 200, 212, alpha)
    });
    draw_text(ctx, brush, label, rect, fmt);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlaps(a: DipRect, b: DipRect) -> bool {
        a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
    }

    #[test]
    fn notes_hit_zones_fit_above_update_banner_without_overlap() {
        let z = NotesHitZones::compute();
        let top_row = [
            z.note_pills[0].1,
            z.note_pills[1].1,
            z.note_pills[2].1,
            z.note_pills[3].1,
            z.note_pills[4].1,
            z.counter_rect,
            z.copy_btn,
            z.summarize_btn,
        ];
        for (i, &r) in top_row.iter().enumerate() {
            assert!(r.left >= 16.0 && r.right <= 404.0);
            assert!(r.top >= 62.0 && r.bottom <= 86.0);
            for &other in top_row.iter().skip(i + 1) {
                assert!(!overlaps(r, other));
            }
        }
        assert!(z.editor_full.bottom <= z.show_summary_btn.top);
        assert!(z.show_summary_btn.bottom <= 270.0);
        assert!(z.copy_summary_collapsed_btn.bottom <= 270.0);
        assert!(z.editor_compact.bottom <= z.summary_pane.top);
        assert!(z.summary_pane.bottom <= 270.0);
        assert!(!overlaps(z.hide_summary_btn, z.copy_summary_expanded_btn));
        assert!(z.summary_text_rect.bottom <= z.summary_pane.bottom);

        let mut st = NotesState::default();
        assert_eq!(
            z.hit_test(&st, z.note_pills[2].1.left + 4.0, 70.0),
            Some(NotesAction::SelectNote(3))
        );
        st.active_note_mut().summary = "- Point 1".to_string();
        assert_eq!(
            z.hit_test(&st, z.show_summary_btn.left + 6.0, 260.0),
            Some(NotesAction::ToggleSummary)
        );
        st.summary_expanded = true;
        assert_eq!(
            z.hit_test(&st, z.copy_summary_expanded_btn.left + 6.0, 196.0),
            Some(NotesAction::CopySummary)
        );
    }
}
