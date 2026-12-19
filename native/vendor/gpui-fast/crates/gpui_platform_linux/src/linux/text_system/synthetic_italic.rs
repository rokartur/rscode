// Copyright 2022 - 2025 Zed Industries, Inc.
// Copyright 2026 Longbridge.
// SPDX-License-Identifier: Apache-2.0
// Adapted from longbridge/gpui-fast c606fa6, gpui_renderer_wgpu/src/fast/synthetic_italic.rs.

//! Synthetic italic for faces without an italic style (longbridge/nsh#2529).
//!
//! Most CJK fonts (Noto Sans CJK, Source Han, PingFang) ship no italic face.
//! Upstream matching then falls back to the upright face, so italic text in
//! Chinese, Japanese or Korean renders upright, unlike browsers, Android and
//! CoreText, which slant the outline. When italic is requested and the matched
//! face is upright, the text system hands out a second `FontId` for the same
//! face, marked synthetic. Shaping and advances are unchanged (so selection
//! and carets are too); only rasterization slants the outline, which keeps the
//! glyph as sharp as the upright one and gives it correct raster bounds. The
//! separate `FontId` keeps slanted glyphs apart in the atlas without a new
//! field in `RenderGlyphParams`.

use cosmic_text::Style;
use gpui::{FontId, RenderGlyphParams};
use std::collections::HashMap;
use swash::{
    scale::{Render, Source},
    zeno::Transform,
};

use super::CosmicTextSystemState;

/// tan(12°), the slant of CoreText's and DirectWrite's oblique simulation.
pub(crate) const SKEW: f32 = 0.212_556_56;

/// Which loaded faces are synthetic italic twins of which upright faces.
#[derive(Default)]
pub(crate) struct Twins {
    twin_of_base: HashMap<FontId, FontId>,
    base_of_twin: HashMap<FontId, FontId>,
}

impl Twins {
    pub(crate) fn is_twin(&self, font_id: FontId) -> bool {
        self.base_of_twin.contains_key(&font_id)
    }
}

/// The face to draw `font_id` with for a request of `style`: when italic is
/// wanted and the face is upright, its synthetic italic twin.
pub(crate) fn for_request(
    state: &mut CosmicTextSystemState,
    font_id: FontId,
    style: gpui::FontStyle,
) -> FontId {
    if !wants_italic(style) || state.synthetic_italic.is_twin(font_id) {
        return font_id;
    }
    let base = &state.loaded_fonts[font_id.0];
    if has_color_tables(&base.font) {
        return font_id;
    }
    match state.font_system.db().face(base.font.id()) {
        Some(face) if needs_slant(face.style) => {}
        _ => return font_id,
    }
    if let Some(&twin) = state.synthetic_italic.twin_of_base.get(&font_id) {
        return twin;
    }
    // Pushed after its base, so a lookup of the face by database id (as
    // `font_id_for_cosmic_id` does) still finds the upright face first.
    let twin = FontId(state.loaded_fonts.len());
    state.loaded_fonts.push(base.clone());
    state.synthetic_italic.twin_of_base.insert(font_id, twin);
    state.synthetic_italic.base_of_twin.insert(twin, font_id);
    twin
}

/// Whether the face has color glyph tables (`COLR`, `CBDT` or `sbix`): its
/// glyphs are pictures, which are never slanted.
fn has_color_tables(font: &cosmic_text::Font) -> bool {
    let font = font.as_swash();
    [b"COLR", b"CBDT", b"sbix"]
        .iter()
        .any(|tag| font.table(swash::tag_from_bytes(tag)).is_some())
}

/// The face for a glyph cosmic-text set in `fallback_id` within a run of
/// `run_font_id`: italic runs stay italic in a fallback face without one.
pub(crate) fn for_fallback(
    state: &mut CosmicTextSystemState,
    run_font_id: FontId,
    fallback_id: FontId,
) -> FontId {
    let italic = state.synthetic_italic.is_twin(run_font_id)
        || state
            .font_system
            .db()
            .face(state.loaded_fonts[run_font_id.0].font.id())
            .is_some_and(|face| !needs_slant(face.style));
    if italic {
        for_request(state, fallback_id, gpui::FontStyle::Italic)
    } else {
        fallback_id
    }
}

/// The style cosmic-text matches `font_id` with: a twin asks for italic, so
/// cosmic-text's own fallback prefers italic faces where a family has them.
pub(crate) fn style(twins: &Twins, font_id: FontId, face_style: Style) -> Style {
    if twins.is_twin(font_id) {
        Style::Italic
    } else {
        face_style
    }
}

/// Embedded bitmaps can't be slanted, so a twin renders from its outline.
pub(crate) fn sources<'a>(
    twins: &Twins,
    params: &RenderGlyphParams,
    sources: &'a [Source],
) -> &'a [Source] {
    if twins.is_twin(params.font_id) {
        &[Source::Outline]
    } else {
        sources
    }
}

/// Slants a twin's outline before it is rasterized.
pub(crate) fn slant(twins: &Twins, params: &RenderGlyphParams, renderer: &mut Render) {
    if twins.is_twin(params.font_id) {
        renderer.transform(Some(transform()));
    }
}

/// Whether a request for `style` wants slanted glyphs.
pub(crate) fn wants_italic(style: gpui::FontStyle) -> bool {
    matches!(style, gpui::FontStyle::Italic | gpui::FontStyle::Oblique)
}

/// Whether a face of `style` must be slanted to look italic.
pub(crate) fn needs_slant(style: Style) -> bool {
    style == Style::Normal
}

/// The outline transform for a synthetic italic glyph. swash outlines are
/// y-up and zeno's `yx` is the x shift per unit of y, so this leans the
/// top to the right.
pub(crate) fn transform() -> Transform {
    Transform {
        xx: 1.0,
        xy: 0.0,
        yx: SKEW,
        yy: 1.0,
        x: 0.0,
        y: 0.0,
    }
}
