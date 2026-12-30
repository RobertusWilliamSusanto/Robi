use windows::core::PCWSTR;
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat, IDWriteTypography,
    DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};

use crate::win32::{wide_null, RobiError};

pub const FONT_PRESETS: &[&str] = &[
    "Hitmarker Text",
    "Hitmarker",
    "Bahnschrift",
    "Segoe UI Variable",
    "Consolas",
];

const FALLBACK_DEFAULTS: &[&str] = &[
    "Hitmarker Text",
    "Hitmarker",
    "Bahnschrift",
    "Segoe UI Variable",
    "Segoe UI Variable Text",
    "Segoe UI",
];

/// Builds a case-insensitively deduplicated font fallback list.
/// Empty or whitespace-only `configured` values are ignored.
pub fn font_fallback_chain(configured: &str) -> Vec<&str> {
    let mut chain = Vec::with_capacity(FALLBACK_DEFAULTS.len() + 1);
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        chain.push(trimmed);
    }
    for &fallback in FALLBACK_DEFAULTS {
        if !chain.iter().any(|c| c.eq_ignore_ascii_case(fallback)) {
            chain.push(fallback);
        }
    }
    chain
}

fn collection_has_family(col: &IDWriteFontCollection, family: &str) -> bool {
    let name = wide_null(family);
    let mut idx = 0u32;
    let mut exists = false.into();
    // SAFETY: name is null-terminated UTF-16 and out pointers are stack locals.
    unsafe { col.FindFamilyName(PCWSTR(name.as_ptr()), &mut idx, &mut exists) }.is_ok()
        && exists.as_bool()
}

pub fn resolve_font_family(factory: &IDWriteFactory, configured: &str) -> String {
    let mut collection = None;
    // SAFETY: Queries installed Windows system font collection without modifying fonts.
    if unsafe { factory.GetSystemFontCollection(&mut collection, false) }.is_ok() {
        if let Some(col) = collection {
            for candidate in font_fallback_chain(configured) {
                if collection_has_family(&col, candidate) {
                    return candidate.to_string();
                }
            }
        }
    }
    "Segoe UI".to_string()
}

fn resolve_display_font_family(factory: &IDWriteFactory, resolved_body: &str) -> String {
    if resolved_body.eq_ignore_ascii_case("Segoe UI Variable")
        || resolved_body.eq_ignore_ascii_case("Segoe UI Variable Text")
    {
        let mut collection = None;
        // SAFETY: Queries installed Windows system font collection without modifying fonts.
        if unsafe { factory.GetSystemFontCollection(&mut collection, false) }.is_ok() {
            if let Some(col) = collection {
                if collection_has_family(&col, "Segoe UI Variable Display") {
                    return "Segoe UI Variable Display".to_string();
                }
            }
        }
    }
    resolved_body.to_string()
}

pub struct TextFormats {
    pub wordmark: IDWriteTextFormat,
    pub tab: IDWriteTextFormat,
    pub display: IDWriteTextFormat,
    pub heading: IDWriteTextFormat,
    pub body: IDWriteTextFormat,
    pub caption: IDWriteTextFormat,
    pub caption_center: IDWriteTextFormat,
    pub lyrics: IDWriteTextFormat,
    pub glyph: IDWriteTextFormat,
    pub typography_tnum: IDWriteTypography,
}

impl TextFormats {
    pub fn new(
        factory: &IDWriteFactory,
        configured_font: &str,
    ) -> Result<(Self, String), RobiError> {
        let family = resolve_font_family(factory, configured_font);
        let display_family = resolve_display_font_family(factory, &family);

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

        let formats = Self {
            wordmark: make_format(
                factory,
                &family,
                12.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            tab: make_format(
                factory,
                &family,
                12.0,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            display: make_format(
                factory,
                &display_family,
                40.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            heading: make_format(
                factory,
                &display_family,
                19.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            body: make_format(
                factory,
                &family,
                12.5,
                DWRITE_FONT_WEIGHT_REGULAR,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            caption: make_format(
                factory,
                &family,
                11.0,
                DWRITE_FONT_WEIGHT_REGULAR,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            caption_center: make_format(
                factory,
                &family,
                11.0,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            lyrics: make_ellipsis_format(factory, &family, 11.5, DWRITE_FONT_WEIGHT_MEDIUM)?,
            glyph: make_format(
                factory,
                &family,
                13.0,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            typography_tnum,
        };
        Ok((formats, family))
    }
}

fn make_format(
    factory: &IDWriteFactory,
    family: &str,
    size_dip: f32,
    weight: DWRITE_FONT_WEIGHT,
    align: DWRITE_TEXT_ALIGNMENT,
    valign: DWRITE_PARAGRAPH_ALIGNMENT,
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

fn make_ellipsis_format(
    factory: &IDWriteFactory,
    family: &str,
    size_dip: f32,
    weight: DWRITE_FONT_WEIGHT,
) -> Result<IDWriteTextFormat, RobiError> {
    let fmt = make_format(
        factory,
        family,
        size_dip,
        weight,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    )?;
    // SAFETY: Configures single-line clipping with character ellipsis trimming.
    unsafe {
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        if let Ok(sign) = factory.CreateEllipsisTrimmingSign(&fmt) {
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            let _ = fmt.SetTrimming(&trimming, Some(&sign));
        }
    }
    Ok(fmt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_chain_prioritizes_custom_ignores_blank_and_dedupes() {
        let custom = font_fallback_chain("Consolas");
        assert_eq!(custom[0], "Consolas");
        assert_eq!(custom[1], "Hitmarker Text");
        assert_eq!(custom.last(), Some(&"Segoe UI"));

        let blank = font_fallback_chain("   ");
        assert_eq!(blank[0], "Hitmarker Text");
        assert_eq!(blank.last(), Some(&"Segoe UI"));

        let deduped = font_fallback_chain("bahnschrift");
        assert_eq!(deduped[0], "bahnschrift");
        assert_eq!(
            deduped
                .iter()
                .filter(|f| f.eq_ignore_ascii_case("Bahnschrift"))
                .count(),
            1
        );
    }
}
