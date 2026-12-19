// Copyright 2022 - 2025 Zed Industries, Inc.
// Copyright 2026 Longbridge.
// SPDX-License-Identifier: Apache-2.0
// Adapted from longbridge/gpui-fast c606fa6, gpui_renderer_wgpu/src/cosmic_text_system.rs.

// The renderer exposes glyph origins, after mark placement. Capture the
// original cluster hitboxes while they are still available in this backend.
mod colr_v1;
mod synthetic_italic;

use anyhow::{Context as _, Ok, Result};
use cosmic_text::{
    Attrs, AttrsList, Ellipsize, Family, Font as CosmicTextFont,
    FontFeatures as CosmicFontFeatures, FontSystem, ShapeBuffer, ShapeLine, Stretch, Style, Weight,
    skrifa::raw::{FontRef, TableProvider as _, tables::cmap::PlatformId},
};
use gpui::{
    Bounds, ColorBitmapSupport, ColorGlyphSupport, ColrSupport, DevicePixels, FallbackFontClass,
    Font, FontFaceInfo, FontFallbacks, FontFeatures, FontId, FontMetrics, FontRun, GlyphId,
    IsZero as _, LineLayout, MissingGlyph, MissingGlyphSink, Pixels, PlatformTextSystem,
    RenderGlyphParams, SUBPIXEL_VARIANTS_X, SUBPIXEL_VARIANTS_Y, ShapedGlyph, ShapedRun,
    SharedString, Size, TextRenderingMode, point, size,
};

use gpui_util::collections::FxHashMap;
use itertools::Itertools;
use parking_lot::RwLock;
use smallvec::SmallVec;
use std::{borrow::Cow, ops::Range, sync::Arc};
use swash::{
    scale::{Render, ScaleContext, Source, StrikeWith},
    zeno::{Format, Vector},
};
use unicode_segmentation::UnicodeSegmentation;

pub struct CosmicTextSystem(pub(crate) RwLock<CosmicTextSystemState>);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FontKey {
    family: SharedString,
    features: FontFeatures,
    fallbacks: Option<FontFallbacks>,
}

impl FontKey {
    fn new(family: SharedString, features: FontFeatures, fallbacks: Option<FontFallbacks>) -> Self {
        Self {
            family,
            features,
            fallbacks,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LoadedFontKey {
    database_id: cosmic_text::fontdb::ID,
    font: FontKey,
    /// The weight a variable face is drawn at; a face's own weight otherwise.
    weight: u16,
    /// The weight the font was requested at, which its fallback faces follow.
    requested_weight: u16,
}

pub(crate) struct CosmicTextSystemState {
    pub(crate) font_system: FontSystem,
    scratch: ShapeBuffer,
    swash_scale_context: ScaleContext,
    pending_glyph_images: FxHashMap<RenderGlyphParams, swash::scale::image::Image>,
    /// Contains all already loaded fonts, including all faces. Indexed by `FontId`.
    pub(crate) loaded_fonts: Vec<LoadedFont>,
    /// Caches `loaded_fonts` by face, family and weights, so neither
    /// `load_family` nor `instance_for_weight` loads a font twice. Loaded
    /// fonts outlive `add_fonts`, so this does too.
    loaded_font_ids_by_key: FxHashMap<LoadedFontKey, FontId>,
    /// Caches `font_id_for_cosmic_id` by face and shaped weight.
    font_ids_by_cosmic_id: FxHashMap<(cosmic_text::fontdb::ID, u16), FontId>,
    pub(crate) synthetic_italic: synthetic_italic::Twins,
    /// Caches the `FontId`s associated with a specific family to avoid iterating the font database
    /// for every font face in a family.
    font_ids_by_family_cache: FxHashMap<FontKey, SmallVec<[FontId; 4]>>,
    system_font_fallback: String,
    missing_glyph_sink: Option<Arc<dyn MissingGlyphSink>>,
}

#[derive(Clone)] // synthetic_italic clones a face for its italic twin
pub(crate) struct LoadedFont {
    pub(crate) font: Arc<CosmicTextFont>,
    features: CosmicFontFeatures,
    face_info: FontFaceInfo,
    /// Maps characters to the face's glyphs. `None` for a face without a Unicode `cmap`
    /// subtable.
    charmap: Option<Charmap>,
    /// Every face of each fallback family, in the order the families were
    /// requested, so a character any face covers falls back to its family.
    /// Each family's faces are ordered by how closely they match this face,
    /// so a character several faces cover takes the closest one.
    /// Resolved at load time; `Arc` keeps clone cheap on the per-run hot path.
    user_fallback_chain: Arc<[(FontId, SharedString)]>,
    /// The weight this font is drawn at: a weight on a variable face's weight
    /// axis, or the face's own weight.
    weight: cosmic_text::Weight,
    /// The weight the caller asked for. Fallback faces are picked and
    /// variable fallback faces are drawn at this weight, so a primary face
    /// that lacks the weight doesn't hold its fallbacks back.
    requested_weight: cosmic_text::Weight,
    /// The face's weight axis, if it has one, so `weight` is applied to it.
    weight_axis: Option<WeightAxis>,
    /// The variation coordinates `weight` is drawn with; none for a face
    /// without a weight axis.
    coords: Vec<swash::NormalizedCoord>,
}

/// The normalized variation coordinates that draw `font` at `weight`.
fn coords_of(
    font: &CosmicTextFont,
    weight: cosmic_text::Weight,
    weight_axis: Option<WeightAxis>,
) -> Vec<swash::NormalizedCoord> {
    if weight_axis.is_none() {
        return Vec::new();
    }
    font.as_swash()
        .variations()
        .normalized_coords([(WGHT, weight.0 as f32)])
        .collect()
}

/// The weight axis of a variable font.
const WGHT: swash::Tag = swash::Tag::from_be_bytes(*b"wght");

/// The range of a variable face's weight axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WeightAxis {
    min: u16,
    max: u16,
}

impl WeightAxis {
    /// Reads `font`'s weight axis. A font whose axis is out of order is
    /// treated as having none, since font files are untrusted.
    fn of(font: swash::FontRef<'_>) -> Option<Self> {
        let axis = font.variations().find(|axis| axis.tag() == WGHT)?;
        let min = axis.min_value().round();
        let max = axis.max_value().round();
        if min > max {
            return None;
        }
        Some(Self {
            min: min as u16,
            max: max as u16,
        })
    }

    /// The weight on this axis closest to `weight`.
    fn clamp(self, weight: cosmic_text::Weight) -> cosmic_text::Weight {
        let Self { min, max } = self;
        cosmic_text::Weight(weight.0.clamp(min, max))
    }
}

/// The weight the caller asked for, as cosmic-text stores weights, within the
/// 1 to 1000 OpenType allows, so a weight from outside that range can't load
/// a font of its own.
fn cosmic_weight(weight: gpui::FontWeight) -> cosmic_text::Weight {
    cosmic_text::Weight(weight.0.round().clamp(1., 1000.) as u16)
}

struct FontMatchProperties {
    primary_family_name: SharedString,
    stretch: Stretch,
    style: Style,
    weight: Weight,
    fallback_weight: Weight,
    features: CosmicFontFeatures,
    fallback_chain: Arc<[(FontId, SharedString)]>,
}

impl FontMatchProperties {
    fn attributes<'a>(&'a self, font_id: FontId, family_name: &'a str) -> Attrs<'a> {
        Attrs::new()
            .metadata(font_id.0)
            .family(Family::Name(family_name))
            .stretch(self.stretch)
            .style(self.style)
            .weight(self.weight)
            .font_features(self.features.clone())
    }
}

impl CosmicTextSystem {
    pub fn new(system_font_fallback: &str) -> Self {
        let font_system = FontSystem::new();

        Self(RwLock::new(CosmicTextSystemState {
            font_system,
            scratch: ShapeBuffer::default(),
            swash_scale_context: ScaleContext::new(),
            pending_glyph_images: FxHashMap::default(),
            loaded_fonts: Vec::new(),
            loaded_font_ids_by_key: FxHashMap::default(),
            font_ids_by_cosmic_id: FxHashMap::default(),
            synthetic_italic: synthetic_italic::Twins::default(),
            font_ids_by_family_cache: FxHashMap::default(),
            system_font_fallback: system_font_fallback.to_string(),
            missing_glyph_sink: None,
        }))
    }

    #[cfg(test)]
    fn new_without_system_fonts(system_font_fallback: &str) -> Self {
        let font_system = FontSystem::new_with_locale_and_db(
            "en-US".to_string(),
            cosmic_text::fontdb::Database::new(),
        );

        Self(RwLock::new(CosmicTextSystemState {
            font_system,
            scratch: ShapeBuffer::default(),
            swash_scale_context: ScaleContext::new(),
            pending_glyph_images: FxHashMap::default(),
            loaded_fonts: Vec::new(),
            loaded_font_ids_by_key: FxHashMap::default(),
            font_ids_by_cosmic_id: FxHashMap::default(),
            synthetic_italic: synthetic_italic::Twins::default(),
            font_ids_by_family_cache: FxHashMap::default(),
            system_font_fallback: system_font_fallback.to_string(),
            missing_glyph_sink: None,
        }))
    }
}

impl PlatformTextSystem for CosmicTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.0.write().add_fonts(fonts)
    }

    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
        self.0.write().missing_glyph_sink = sink;
    }

    fn all_font_names(&self) -> Vec<String> {
        let mut result = self
            .0
            .read()
            .font_system
            .db()
            .faces()
            .filter_map(|face| face.families.first().map(|family| family.0.clone()))
            .collect_vec();
        result.sort_unstable();
        result.dedup();
        result
    }

    fn font_id(&self, font: &Font) -> Result<FontId> {
        let mut state = self.0.write();
        let key = FontKey::new(
            font.family.clone(),
            font.features.clone(),
            font.fallbacks.clone(),
        );
        let candidates = if let Some(font_ids) = state.font_ids_by_family_cache.get(&key) {
            font_ids.as_slice()
        } else {
            let font_ids =
                state.load_family(&font.family, &font.features, font.fallbacks.as_ref())?;
            state.font_ids_by_family_cache.insert(key.clone(), font_ids);
            state.font_ids_by_family_cache[&key].as_ref()
        };

        let candidates: SmallVec<[FontId; 4]> = candidates
            .iter()
            .copied()
            .filter(|&font_id| state.can_be_primary(font_id))
            .collect();
        let ix = find_best_match(font, &candidates, &state)?;
        let font_id = candidates[ix];

        let font_id = state.instance_for_weight(font_id, key, font.weight)?;
        Ok(synthetic_italic::for_request(
            &mut state, font_id, font.style,
        ))
    }

    fn prewarm_fonts(&self, font_ids: &[FontId]) {
        self.0.write().prewarm_fonts(font_ids);
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        let lock = self.0.read();
        let loaded = lock.loaded_font(font_id);
        let metrics = loaded.font.as_swash().metrics(&loaded.coords);

        FontMetrics {
            units_per_em: metrics.units_per_em as u32,
            ascent: metrics.ascent,
            descent: -metrics.descent,
            line_gap: metrics.leading,
            underline_position: metrics.underline_offset,
            underline_thickness: metrics.stroke_size,
            cap_height: metrics.cap_height,
            x_height: metrics.x_height,
            bounding_box: Bounds {
                origin: point(0.0, 0.0),
                size: size(metrics.max_width, metrics.ascent + metrics.descent),
            },
        }
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        let lock = self.0.read();
        let loaded = lock.loaded_font(font_id);
        let glyph_metrics = loaded.font.as_swash().glyph_metrics(&loaded.coords);
        let glyph_id = glyph_id.0 as u16;
        Ok(Bounds {
            origin: point(0.0, 0.0),
            size: size(
                glyph_metrics.advance_width(glyph_id),
                glyph_metrics.advance_height(glyph_id),
            ),
        })
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.0.read().advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.0.read().glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        self.0.write().raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        self.0.write().rasterize_glyph(params, raster_bounds)
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        self.0.write().layout_line(text, font_size, runs, None)
    }

    fn layout_line_with_carets(
        &self,
        text: &str,
        font_size: Pixels,
        runs: &[FontRun],
    ) -> Option<(LineLayout, Vec<(usize, Pixels, Pixels)>)> {
        let mut carets = Vec::new();
        let line = self
            .0
            .write()
            .layout_line(text, font_size, runs, Some(&mut carets));
        Some((line, carets))
    }

    fn recommended_rendering_mode(
        &self,
        _font_id: FontId,
        _font_size: Pixels,
    ) -> TextRenderingMode {
        TextRenderingMode::Subpixel
    }
}

impl CosmicTextSystemState {
    /// Whether a face can be a primary font. The editor measures layout with the width of 'm'
    /// and would panic without it. Faces without one, such as Arabic, Devanagari and emoji
    /// fonts, still serve as fallback fonts.
    fn can_be_primary(&self, font_id: FontId) -> bool {
        // HACK: To let the storybook run and render Windows caption icons. We should actually do better font fallback.
        let allowed_bad_font_names = [
            "SegoeFluentIcons", // NOTE: Segoe fluent icons postscript name is inconsistent
            "Segoe Fluent Icons",
        ];
        let LoadedFont { font, charmap, .. } = self.loaded_font(font_id);
        charmap.and_then(|charmap| charmap.map(font, 'm')).is_some()
            || self.font_system.db().face(font.id()).is_some_and(|face| {
                allowed_bad_font_names.contains(&face.post_script_name.as_str())
            })
    }

    fn loaded_font(&self, font_id: FontId) -> &LoadedFont {
        &self.loaded_fonts[font_id.0]
    }

    fn font_match_properties(&self, font_id: FontId) -> Option<FontMatchProperties> {
        let loaded_font = self.loaded_font(font_id);
        let Some(face) = self.font_system.db().face(loaded_font.font.id()) else {
            log::warn!("font face not found in database for font_id {:?}", font_id);
            return None;
        };
        let Some(first_family) = face.families.first() else {
            log::warn!("font face has no family names for font_id {:?}", font_id);
            return None;
        };

        Some(FontMatchProperties {
            primary_family_name: first_family.0.clone().into(),
            stretch: face.stretch,
            style: synthetic_italic::style(&self.synthetic_italic, font_id, face.style),
            weight: loaded_font.weight,
            fallback_weight: loaded_font.requested_weight,
            features: loaded_font.features.clone(),
            fallback_chain: Arc::clone(&loaded_font.user_fallback_chain),
        })
    }

    fn prewarm_fonts(&mut self, font_ids: &[FontId]) {
        for &font_id in font_ids {
            let Some(properties) = self.font_match_properties(font_id) else {
                continue;
            };
            let primary_attributes =
                properties.attributes(font_id, &properties.primary_family_name);
            self.font_system.get_font_matches(&primary_attributes);

            for (fallback_id, fallback_name) in &*properties.fallback_chain {
                let fallback_attributes =
                    self.fallback_attributes(&properties, *fallback_id, fallback_name);
                self.font_system.get_font_matches(&fallback_attributes);
            }
        }
    }

    #[profiling::function]
    fn add_fonts(&mut self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.font_ids_by_family_cache.clear();
        let db = self.font_system.db_mut();
        for bytes in fonts {
            db.load_font_source(cosmic_text::fontdb::Source::Binary(Arc::new(bytes)));
        }
        Ok(())
    }

    #[profiling::function]
    fn load_family(
        &mut self,
        name: &str,
        features: &FontFeatures,
        fallbacks: Option<&FontFallbacks>,
    ) -> Result<SmallVec<[FontId; 4]>> {
        let loaded_font_key = FontKey::new(
            SharedString::from(name.to_owned()),
            features.clone(),
            fallbacks.cloned(),
        );

        // recurse with `fallbacks = None` so a fallback family cannot pull in
        // another chain. missing fallback families are dropped so a typo in
        // settings still lets the primary family load.
        let fallback_families: Vec<SmallVec<[(FontId, SharedString); 4]>> = match fallbacks {
            Some(fallbacks) if !fallbacks.fallback_list().is_empty() => {
                let mut fallback_families = Vec::new();
                for fallback_name in fallbacks.fallback_list() {
                    let fb_key = FontKey::new(
                        SharedString::from(fallback_name.clone()),
                        features.clone(),
                        None,
                    );
                    let fb_ids = if let Some(cached) = self.font_ids_by_family_cache.get(&fb_key) {
                        cached.clone()
                    } else {
                        let loaded = self.load_family(fallback_name, features, None)?;
                        self.font_ids_by_family_cache.insert(fb_key, loaded.clone());
                        loaded
                    };
                    let mut faces = SmallVec::new();
                    for fb_id in fb_ids {
                        let db_id = self.loaded_fonts[fb_id.0].font.id();
                        if let Some(face) = self.font_system.db().face(db_id)
                            && let Some(family) = face.families.first()
                        {
                            faces.push((fb_id, SharedString::from(family.0.clone())));
                        }
                    }
                    fallback_families.push(faces);
                }
                fallback_families
            }
            _ => Vec::new(),
        };

        let name = gpui::font_name_with_fallbacks(name, &self.system_font_fallback);

        let families = self
            .font_system
            .db()
            .faces()
            .filter(|face| face.families.iter().any(|family| *name == family.0))
            .map(|face| face.id)
            .collect::<SmallVec<[_; 4]>>();

        // Load a variable face once per named instance weight, so that
        // asking for bold picks the Bold instance instead of drawing the
        // default instance for every weight.
        let families = families
            .into_iter()
            .flat_map(|id| self.weights_of(id).into_iter().map(move |w| (id, w)))
            .collect::<SmallVec<[_; 4]>>();

        let cosmic_features = cosmic_font_features(features);

        let mut loaded_font_ids = SmallVec::new();
        for (database_id, (weight, weight_axis)) in families {
            let key = LoadedFontKey {
                database_id,
                font: loaded_font_key.clone(),
                weight: weight.0,
                requested_weight: weight.0,
            };
            let user_fallback_chain = self.fallback_chain_for_face(
                fallback_families.iter().map(|faces| faces.as_slice()),
                database_id,
                weight,
            );
            if let Some(&font_id) = self.loaded_font_ids_by_key.get(&key) {
                self.loaded_fonts[font_id.0].user_fallback_chain = user_fallback_chain;
                loaded_font_ids.push(font_id);
                continue;
            }

            let font = self
                .font_system
                .get_font(
                    database_id,
                    if weight_axis.is_some() {
                        weight
                    } else {
                        cosmic_text::Weight::NORMAL
                    },
                )
                .context("Could not load font")?;

            let font_id = FontId(self.loaded_fonts.len());
            loaded_font_ids.push(font_id);
            let coords = coords_of(&font, weight, weight_axis);
            self.loaded_fonts.push(LoadedFont {
                font,
                features: cosmic_features.clone(),
                face_info: font_face_info(self.font_system.db(), database_id),
                charmap: charmap_of(self.font_system.db(), database_id),
                user_fallback_chain,
                weight,
                requested_weight: weight,
                weight_axis,
                coords,
            });
            self.loaded_font_ids_by_key.insert(key, font_id);
        }

        Ok(loaded_font_ids)
    }

    /// Returns `font_id` drawn at `requested_weight` where its weight axis
    /// allows, with its fallback faces picked for `requested_weight`.
    ///
    /// `find_best_match` only chooses among the loaded faces and named
    /// instances, so a weight between two instances, or any weight of a
    /// variable face without named instances, needs a font of its own. So
    /// does a weight the primary family lacks when it has fallbacks, whose
    /// faces may have it.
    fn instance_for_weight(
        &mut self,
        font_id: FontId,
        font_key: FontKey,
        requested_weight: gpui::FontWeight,
    ) -> Result<FontId> {
        let requested_weight = cosmic_weight(requested_weight);
        let LoadedFont {
            font,
            features,
            face_info,
            charmap,
            user_fallback_chain,
            weight: loaded_weight,
            requested_weight: loaded_requested_weight,
            weight_axis,
            coords,
        } = self.loaded_font(font_id);
        let weight = weight_axis.map_or(*loaded_weight, |axis| axis.clamp(requested_weight));
        let requested_weight = if user_fallback_chain.is_empty() {
            weight
        } else {
            requested_weight
        };
        if weight == *loaded_weight && requested_weight == *loaded_requested_weight {
            return Ok(font_id);
        }

        let database_id = font.id();
        let user_fallback_chain = self.fallback_chain_for_face(
            user_fallback_chain.chunk_by(|(_, family), (_, next_family)| family == next_family),
            database_id,
            requested_weight,
        );
        let key = LoadedFontKey {
            database_id,
            font: font_key,
            weight: weight.0,
            requested_weight: requested_weight.0,
        };
        if let Some(&instance_id) = self.loaded_font_ids_by_key.get(&key) {
            self.loaded_fonts[instance_id.0].user_fallback_chain = user_fallback_chain;
            return Ok(instance_id);
        }

        let weight_axis = *weight_axis;
        let features = features.clone();
        let face_info = face_info.clone();
        let charmap = *charmap;
        let (font, coords) = if weight == *loaded_weight {
            (Arc::clone(font), coords.clone())
        } else {
            let font = self
                .font_system
                .get_font(database_id, weight)
                .context("could not load font at the requested weight")?;
            let coords = coords_of(&font, weight, weight_axis);
            (font, coords)
        };
        let instance_id = FontId(self.loaded_fonts.len());
        self.loaded_fonts.push(LoadedFont {
            font,
            features,
            face_info,
            charmap,
            user_fallback_chain,
            weight,
            requested_weight,
            weight_axis,
            coords,
        });
        self.loaded_font_ids_by_key.insert(key, instance_id);
        Ok(instance_id)
    }

    /// The fallback chain of a primary face: each family's faces in turn,
    /// those matching the face's style first, then those closest to `weight`.
    fn fallback_chain_for_face<'a>(
        &self,
        fallback_families: impl IntoIterator<Item = &'a [(FontId, SharedString)]>,
        database_id: cosmic_text::fontdb::ID,
        weight: cosmic_text::Weight,
    ) -> Arc<[(FontId, SharedString)]> {
        let db = self.font_system.db();
        let style = db.face(database_id).map(|face| face.style);
        fallback_families
            .into_iter()
            .flat_map(|faces| {
                let mut faces = faces.to_vec();
                faces.sort_by_key(|(font_id, _)| {
                    let loaded = &self.loaded_fonts[font_id.0];
                    let face_style = db.face(loaded.font.id()).map(|face| face.style);
                    (face_style != style, loaded.weight.0.abs_diff(weight.0))
                });
                faces
            })
            .collect()
    }

    /// Attributes that select the fallback face `font_id` itself, rather than
    /// the face of its family closest to the primary font. A variable
    /// fallback face is drawn at the requested weight where its axis allows.
    fn fallback_attributes<'a>(
        &self,
        properties: &'a FontMatchProperties,
        font_id: FontId,
        family_name: &'a str,
    ) -> Attrs<'a> {
        let loaded = self.loaded_font(font_id);
        let style = self
            .font_system
            .db()
            .face(loaded.font.id())
            .map_or(properties.style, |face| face.style);
        properties
            .attributes(font_id, family_name)
            .weight(
                loaded
                    .weight_axis
                    .map_or(loaded.weight, |axis| axis.clamp(properties.fallback_weight)),
            )
            .style(style)
    }

    /// Returns the weights to load a face at, and its weight axis if it has
    /// one: the weights of a variable face's named instances, or the face's
    /// own weight.
    fn weights_of(
        &mut self,
        id: cosmic_text::fontdb::ID,
    ) -> SmallVec<[(cosmic_text::Weight, Option<WeightAxis>); 4]> {
        let own = self
            .font_system
            .db()
            .face(id)
            .map_or(cosmic_text::Weight::NORMAL, |face| face.weight);
        let mut weights: SmallVec<[(cosmic_text::Weight, Option<WeightAxis>); 4]> = SmallVec::new();
        if let Some(font) = self.font_system.get_font(id, cosmic_text::Weight::NORMAL) {
            let font = font.as_swash();
            if let Some(weight_axis) = WeightAxis::of(font)
                && let Some(axis) = font.variations().position(|axis| axis.tag() == WGHT)
            {
                for instance in font.instances() {
                    if let Some(value) = instance.values().nth(axis) {
                        let weight = cosmic_text::Weight(value.round() as u16);
                        weights.push((weight_axis.clamp(weight), Some(weight_axis)));
                    }
                }
                if weights.is_empty() {
                    weights.push((weight_axis.clamp(own), Some(weight_axis)));
                }
                weights.sort_by_key(|(weight, _)| weight.0);
                weights.dedup();
                return weights;
            }
        }
        weights.push((own, None));
        weights
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        let loaded = self.loaded_font(font_id);
        let glyph_metrics = loaded.font.as_swash().glyph_metrics(&loaded.coords);
        Ok(Size {
            width: glyph_metrics.advance_width(glyph_id.0 as u16),
            height: glyph_metrics.advance_height(glyph_id.0 as u16),
        })
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        let LoadedFont { font, charmap, .. } = self.loaded_font(font_id);
        charmap.and_then(|charmap| charmap.map(font, ch))
    }

    fn raster_bounds(&mut self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        let Some(image) = self.render_glyph_image(params)? else {
            return Ok(Bounds::default());
        };
        let bounds = Bounds {
            origin: point(image.placement.left.into(), (-image.placement.top).into()),
            size: size(image.placement.width.into(), image.placement.height.into()),
        };
        if !bounds.is_zero() {
            self.pending_glyph_images.insert(params.clone(), image);
        }
        Ok(bounds)
    }

    #[profiling::function]
    fn rasterize_glyph(
        &mut self,
        params: &RenderGlyphParams,
        glyph_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        if glyph_bounds.size.width.0 == 0 || glyph_bounds.size.height.0 == 0 {
            anyhow::bail!("glyph bounds are empty");
        }

        let mut image = match self.pending_glyph_images.remove(params) {
            Some(image) => image,
            None => self
                .render_glyph_image(params)?
                .context("no glyph image for nonempty raster bounds")?,
        };
        let bitmap_size = glyph_bounds.size;
        match image.content {
            swash::scale::image::Content::Color | swash::scale::image::Content::SubpixelMask => {
                // Convert from RGBA to BGRA.
                for pixel in image.data.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                }
                Ok((bitmap_size, image.data))
            }
            swash::scale::image::Content::Mask => {
                if params.is_emoji {
                    // Only reached when swash fell back to the plain outline for a glyph sent
                    // to the BGRA polychrome atlas; emoji drawn in color are `Content::Color`.
                    // Draw it black, as DirectWrite does.
                    let expanded = image.data.iter().flat_map(|&a| [0, 0, 0, a]).collect();
                    Ok((bitmap_size, expanded))
                } else if params.subpixel_rendering {
                    // We must always return RGBA data when subpixel rendering is requested.
                    let expanded = image.data.iter().flat_map(|&a| [a, a, a, a]).collect();
                    Ok((bitmap_size, expanded))
                } else {
                    Ok((bitmap_size, image.data))
                }
            }
        }
    }

    fn render_glyph_image(
        &mut self,
        params: &RenderGlyphParams,
    ) -> Result<Option<swash::scale::image::Image>> {
        let loaded_font = &self.loaded_fonts[params.font_id.0];
        let font_ref = loaded_font.font.as_swash();
        let pixel_size = f32::from(params.font_size);

        let subpixel_offset = Vector::new(
            params.subpixel_variant.x as f32 / SUBPIXEL_VARIANTS_X as f32 / params.scale_factor,
            params.subpixel_variant.y as f32 / SUBPIXEL_VARIANTS_Y as f32 / params.scale_factor,
        );

        if params.is_emoji // colr_v1 draws the COLRv1 emoji swash leaves blank
            && let Some(image) =
                colr_v1::for_params(&loaded_font.font, self.font_system.db(), params)
        {
            return Ok(Some(image));
        }

        let mut scaler = self
            .swash_scale_context
            .builder(font_ref)
            .size(pixel_size * params.scale_factor)
            .hint(true)
            .normalized_coords(&loaded_font.coords)
            .build();

        let sources: &[Source] = if params.is_emoji {
            &[
                Source::ColorOutline(0),
                Source::ColorBitmap(StrikeWith::BestFit),
                Source::Outline,
            ]
        } else {
            &[Source::Bitmap(StrikeWith::ExactSize), Source::Outline]
        };

        let sources = synthetic_italic::sources(&self.synthetic_italic, params, sources);
        let mut renderer = Render::new(sources);
        if params.subpixel_rendering {
            // There seems to be a bug in Swash where the B and R values are swapped.
            renderer
                .format(Format::subpixel_bgra())
                .offset(subpixel_offset);
        } else {
            renderer.format(Format::Alpha).offset(subpixel_offset);
        }
        synthetic_italic::slant(&self.synthetic_italic, params, &mut renderer);

        let glyph_id: u16 = params.glyph_id.0.try_into()?;
        Ok(renderer.render(&mut scaler, glyph_id))
    }

    /// This is used when cosmic_text has chosen a fallback font instead of using the requested
    /// font, typically to handle some unicode characters. When this happens, `loaded_fonts` may not
    /// yet have an entry for this fallback font, and so one is added.
    ///
    /// Note that callers shouldn't use this `FontId` somewhere that will retrieve the corresponding
    /// `LoadedFont.features`, as it will have an arbitrarily chosen or empty value. The only
    /// current use of this field is for the *input* of `layout_line`, and so it's fine to use
    /// `font_id_for_cosmic_id` when computing the *output* of `layout_line`.
    fn font_id_for_cosmic_id(
        &mut self,
        id: cosmic_text::fontdb::ID,
        weight: cosmic_text::Weight,
    ) -> Result<FontId> {
        // For a variable face, the font must match the weight the glyph was
        // shaped at. Results are cached, since fallback glyphs land here on
        // every layout.
        if let Some(&font_id) = self.font_ids_by_cosmic_id.get(&(id, weight.0)) {
            return Ok(font_id);
        }
        if let Some(ix) = self.loaded_fonts.iter().position(|loaded_font| {
            loaded_font.font.id() == id
                && (loaded_font.weight_axis.is_none() || loaded_font.weight == weight)
        }) {
            self.font_ids_by_cosmic_id
                .insert((id, weight.0), FontId(ix));
            Ok(FontId(ix))
        } else {
            let asked = weight;
            let weight_axis = self
                .weights_of(id)
                .iter()
                .find_map(|(_, weight_axis)| *weight_axis);
            let weight = if weight_axis.is_some() {
                weight
            } else {
                cosmic_text::Weight::NORMAL
            };
            let font = self
                .font_system
                .get_font(id, weight)
                .context("failed to get fallback font from cosmic-text font system")?;
            let face_weight = self
                .font_system
                .db()
                .face(id)
                .context("fallback font face not found in cosmic-text database")?
                .weight;

            let font_id = FontId(self.loaded_fonts.len());
            let weight = if weight_axis.is_some() {
                weight
            } else {
                face_weight
            };
            let coords = coords_of(&font, weight, weight_axis);
            self.loaded_fonts.push(LoadedFont {
                font,
                features: CosmicFontFeatures::new(),
                face_info: font_face_info(self.font_system.db(), id),
                charmap: charmap_of(self.font_system.db(), id),
                user_fallback_chain: Arc::from(Vec::new()),
                weight,
                requested_weight: weight,
                weight_axis,
                coords,
            });
            self.font_ids_by_cosmic_id.insert((id, asked.0), font_id);

            Ok(font_id)
        }
    }

    #[profiling::function]
    fn layout_line(
        &mut self,
        text: &str,
        font_size: Pixels,
        font_runs: &[FontRun],
        carets: Option<&mut Vec<(usize, Pixels, Pixels)>>,
    ) -> LineLayout {
        if contains_paragraph_separator(text) {
            self.layout_line_with_separators(text, font_size, font_runs, carets)
        } else {
            self.layout_line_no_separators(text, font_size, font_runs, carets)
        }
    }

    fn layout_line_with_separators(
        &mut self,
        text: &str,
        font_size: Pixels,
        font_runs: &[FontRun],
        mut carets: Option<&mut Vec<(usize, Pixels, Pixels)>>,
    ) -> LineLayout {
        let mut layout = LineLayout {
            font_size,
            len: text.len(),
            ..Default::default()
        };
        let mut paragraph_start = 0;

        for (separator_start, separator) in text
            .char_indices()
            .filter(|(_, character)| is_paragraph_separator(*character))
        {
            let separator_end = separator_start + separator.len_utf8();
            self.shape_segment(
                text,
                paragraph_start..separator_start,
                font_size,
                font_runs,
                &mut layout,
                carets.as_deref_mut(),
            );
            self.shape_segment(
                text,
                separator_start..separator_end,
                font_size,
                font_runs,
                &mut layout,
                carets.as_deref_mut(),
            );
            paragraph_start = separator_end;
        }

        self.shape_segment(
            text,
            paragraph_start..text.len(),
            font_size,
            font_runs,
            &mut layout,
            carets,
        );

        layout
    }

    fn shape_segment(
        &mut self,
        text: &str,
        range: Range<usize>,
        font_size: Pixels,
        font_runs: &[FontRun],
        layout: &mut LineLayout,
        mut carets: Option<&mut Vec<(usize, Pixels, Pixels)>>,
    ) {
        if range.is_empty() {
            return;
        }

        let segment_font_runs = clip_font_runs(font_runs, range.clone());
        let first = carets.as_ref().map_or(0, |edges| edges.len());
        let segment = self.layout_line_no_separators(
            &text[range.clone()],
            font_size,
            &segment_font_runs,
            carets.as_deref_mut(),
        );
        if let Some(edges) = carets {
            for (byte, following, preceding) in &mut edges[first..] {
                *byte += range.start;
                *following += layout.width;
                *preceding += layout.width;
            }
        }

        for mut run in segment.runs {
            run.glyphs.translate(range.start, layout.width);
            if let Some(same_run) = layout
                .runs
                .last_mut()
                .filter(|last| last.font_id == run.font_id)
            {
                same_run.glyphs.append(&mut run.glyphs);
            } else {
                layout.runs.push(run);
            }
        }

        layout.width += segment.width;
        layout.ascent = layout.ascent.max(segment.ascent);
        layout.descent = layout.descent.max(segment.descent);
    }

    fn layout_line_no_separators(
        &mut self,
        text: &str,
        font_size: Pixels,
        font_runs: &[FontRun],
        carets: Option<&mut Vec<(usize, Pixels, Pixels)>>,
    ) -> LineLayout {
        let mut attrs_list = AttrsList::new(&Attrs::new());
        let mut offs = 0;
        let mut max_ascent = 0.0f32;
        let mut max_descent = 0.0f32;
        let mut prev_font_id = None;
        for run in font_runs {
            let run_end = offs + run.len;

            if prev_font_id != Some(run.font_id) {
                prev_font_id = Some(run.font_id);
                let metrics = self.loaded_font(run.font_id).font.metrics();
                if metrics.units_per_em > 0 {
                    let upem = f32::from(metrics.units_per_em);
                    max_ascent = max_ascent.max(f32::from(font_size) * (metrics.ascent / upem));
                    max_descent = max_descent.max(f32::from(font_size) * (-metrics.descent / upem));
                }
            }

            let Some(properties) = self.font_match_properties(run.font_id) else {
                offs = run_end;
                continue;
            };

            let primary_attrs = properties.attributes(run.font_id, &properties.primary_family_name);
            let fallback_attrs: SmallVec<[Attrs<'_>; 4]> = properties
                .fallback_chain
                .iter()
                .map(|(font_id, family_name)| {
                    self.fallback_attributes(&properties, *font_id, family_name)
                })
                .collect();

            let spans = if properties.fallback_chain.is_empty() {
                let mut spans = SmallVec::<[RunSpan; 4]>::new();
                spans.push(RunSpan {
                    start: offs,
                    end: run_end,
                    slot: None,
                    font_id: run.font_id,
                });
                spans
            } else {
                let loaded_fonts = &self.loaded_fonts;
                let covers = |id: FontId, ch: char| charmap_covers(loaded_fonts, id, ch);
                compute_run_spans(
                    text,
                    offs,
                    run.len,
                    run.font_id,
                    &properties.fallback_chain,
                    &covers,
                )
            };

            for span in spans {
                let attrs = match span.slot {
                    None => &primary_attrs,
                    Some(ix) => &fallback_attrs[ix],
                };
                attrs_list.add_span(span.start..span.end, attrs);
            }
            offs = run_end;
        }

        let line = ShapeLine::new(
            &mut self.font_system,
            text,
            &attrs_list,
            cosmic_text::Shaping::Advanced,
            4,
        );
        let mut layout_lines = Vec::with_capacity(1);
        line.layout_to_buffer(
            &mut self.scratch,
            f32::from(font_size),
            None, // We do our own wrapping
            cosmic_text::Wrap::None,
            Ellipsize::None,
            None,
            &mut layout_lines,
            None,
            cosmic_text::Hinting::Disabled,
        );

        let Some(layout) = layout_lines.first() else {
            return LineLayout {
                font_size,
                width: Pixels::ZERO,
                ascent: max_ascent.into(),
                descent: max_descent.into(),
                runs: Vec::new(),
                len: text.len(),
            };
        };

        if let Some(edges) = carets {
            cluster_carets(text, &layout.glyphs, edges);
        }

        let missing_glyphs = self.missing_glyph_sink.as_ref().map(|_| {
            self.missing_glyphs(
                text,
                font_runs,
                layout
                    .glyphs
                    .iter()
                    .filter(|glyph| glyph.glyph_id == 0)
                    .map(|glyph| glyph.start),
            )
        });

        let mut runs: Vec<ShapedRun> = Vec::new();
        for glyph in &layout.glyphs {
            let mut font_id = FontId(glyph.metadata);
            let mut loaded_font = self.loaded_font(font_id);
            if loaded_font.font.id() != glyph.font_id
                || (loaded_font.weight_axis.is_some() && loaded_font.weight != glyph.font_weight)
            {
                match self.font_id_for_cosmic_id(glyph.font_id, glyph.font_weight) {
                    std::result::Result::Ok(resolved_id) => {
                        font_id = synthetic_italic::for_fallback(self, font_id, resolved_id);
                        loaded_font = self.loaded_font(font_id);
                    }
                    Err(error) => {
                        log::warn!(
                            "failed to resolve cosmic font id {:?}: {error:#}",
                            glyph.font_id
                        );
                        continue;
                    }
                }
            }
            let shaped_glyph = ShapedGlyph {
                id: GlyphId(glyph.glyph_id as u32),
                position: point(
                    (glyph.x + glyph.x_offset * f32::from(font_size)).into(),
                    (glyph.y - glyph.y_offset * f32::from(font_size)).into(),
                ),
                index: glyph.start,
                is_emoji: loaded_font
                    .face_info
                    .is_color_glyph(GlyphId(glyph.glyph_id.into())),
            };

            if let Some(last_run) = runs
                .last_mut()
                .filter(|last_run| last_run.font_id == font_id)
            {
                last_run.glyphs.push(shaped_glyph);
            } else {
                runs.push(ShapedRun {
                    font_id,
                    glyphs: gpui::ShapedGlyphs::from_vec(vec![shaped_glyph]),
                });
            }
        }

        if let Some((sink, missing_glyphs)) = self.missing_glyph_sink.as_ref().zip(missing_glyphs) {
            sink.report(missing_glyphs);
        }

        let (ascent, descent) = if max_ascent > 0.0 || max_descent > 0.0 {
            (max_ascent, max_descent)
        } else {
            (layout.max_ascent, layout.max_descent)
        };

        LineLayout {
            font_size,
            width: layout.w.into(),
            ascent: ascent.into(),
            descent: descent.into(),
            runs,
            len: text.len(),
        }
    }

    fn missing_glyphs(
        &self,
        text: &str,
        font_runs: &[FontRun],
        missing_text_indices: impl IntoIterator<Item = usize>,
    ) -> Vec<MissingGlyph> {
        MissingGlyph::for_text_indices(text, font_runs, missing_text_indices, |font_id| {
            self.fallback_font_class(font_id)
        })
    }

    fn fallback_font_class(&self, font_id: FontId) -> FallbackFontClass {
        self.loaded_font(font_id).face_info.fallback_class()
    }
}

// Keep the common straight run on GPUI's compact path. When shaping reorders,
// offsets or combines glyphs, reconstruct stops from advances before x_offset.
fn cluster_carets(
    text: &str,
    glyphs: &[cosmic_text::LayoutGlyph],
    out: &mut Vec<(usize, Pixels, Pixels)>,
) {
    let mut next = 0;
    if glyphs.iter().all(|glyph| {
        let simple = glyph.start == next
            && !glyph.level.is_rtl()
            && glyph.x_offset == 0.
            && text
                .get(glyph.start..glyph.end)
                .is_some_and(|s| s.chars().nth(1).is_none());
        next = glyph.end;
        simple
    }) && next == text.len()
    {
        return;
    }

    // A combining mark can have its own glyph in the same cluster. Preserve
    // the union of their hitboxes and only split between editable graphemes,
    // as in cosmic-text's LayoutRun::cursor_glyph.
    let first = out.len();
    let mut logical: SmallVec<[_; 32]> = glyphs.iter().collect();
    logical.sort_unstable_by_key(|glyph| glyph.start);
    for group in logical.chunk_by(|a, b| a.start == b.start) {
        let glyph = group[0];
        let Some(cluster) = text.get(glyph.start..glyph.end) else {
            continue;
        };
        let (left, right) = group
            .iter()
            .fold((glyph.x, glyph.x + glyph.w), |(l, r), g| {
                (l.min(g.x), r.max(g.x + g.w))
            });
        let (start, end) = if glyph.level.is_rtl() {
            (right, left)
        } else {
            (left, right)
        };
        let leading = gpui::px(start);
        let trailing = gpui::px(end);
        if out.len() > first
            && let Some(last) = out.last_mut()
            && last.0 == glyph.start
        {
            last.1 = leading;
        } else {
            out.push((glyph.start, leading, leading));
        }
        if cluster.len() > 1 {
            let count = cluster.graphemes(true).count();
            for (i, (offset, _)) in cluster.grapheme_indices(true).enumerate().skip(1) {
                let x = gpui::px(start + (end - start) * (i as f32 / count as f32));
                out.push((glyph.start + offset, x, x));
            }
        }
        out.push((glyph.end, trailing, trailing));
    }
}

#[inline(always)]
fn is_paragraph_separator(character: char) -> bool {
    unicode_bidi::bidi_class(character) == unicode_bidi::BidiClass::B
}

fn contains_paragraph_separator(text: &str) -> bool {
    if text
        .bytes()
        .any(|byte| matches!(byte, b'\n' | b'\r' | 0x1c | 0x1d | 0x1e))
    {
        return true;
    }

    !text.is_ascii() && text.chars().any(is_paragraph_separator)
}

fn clip_font_runs(font_runs: &[FontRun], range: Range<usize>) -> SmallVec<[FontRun; 4]> {
    let mut clipped = SmallVec::new();
    let mut offs = 0;
    for run in font_runs {
        let run_start = offs;
        offs += run.len;
        if offs <= range.start {
            continue;
        }
        if run_start >= range.end {
            break;
        }
        let start = run_start.max(range.start);
        let end = offs.min(range.end);
        if start < end {
            clipped.push(FontRun {
                len: end - start,
                font_id: run.font_id,
            });
        }
    }
    clipped
}

fn find_best_match(
    font: &Font,
    candidates: &[FontId],
    state: &CosmicTextSystemState,
) -> Result<usize> {
    let candidate_properties = candidates
        .iter()
        .map(|font_id| {
            let loaded = state.loaded_font(*font_id);
            let face_info = state
                .font_system
                .db()
                .face(loaded.font.id())
                .context("font face not found in database")?;
            let mut properties = face_info_into_properties(face_info);
            properties.weight = font_kit::properties::Weight(loaded.weight.0.into());
            Ok(properties)
        })
        .collect::<Result<SmallVec<[_; 4]>>>()?;

    let ix =
        font_kit::matching::find_best_match(&candidate_properties, &font_into_properties(font))
            .context("requested font family contains no font matching the other parameters")?;

    Ok(ix)
}

/// one contiguous slice of a `FontRun` that maps to a single slot. `slot` is
/// `None` for the primary font and `Some(ix)` for `fallback_chain[ix]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RunSpan {
    start: usize,
    end: usize,
    slot: Option<usize>,
    font_id: FontId,
}

/// walks `text[run_offset..run_offset + run_len]` and groups codepoints into
/// spans. inheriting codepoints stay in the current span so shaping clusters
/// like emoji zwj sequences and combining marks are not torn apart.
fn compute_run_spans(
    text: &str,
    run_offset: usize,
    run_len: usize,
    primary: FontId,
    fallback_chain: &[(FontId, SharedString)],
    covers: &impl Fn(FontId, char) -> bool,
) -> SmallVec<[RunSpan; 4]> {
    let mut spans = SmallVec::new();
    let run_end = run_offset + run_len;
    if run_end <= run_offset {
        return spans;
    }
    if fallback_chain.is_empty() {
        spans.push(RunSpan {
            start: run_offset,
            end: run_end,
            slot: None,
            font_id: primary,
        });
        return spans;
    }
    let run_text = &text[run_offset..run_end];
    let mut span_start = run_offset;
    let mut span_slot: Option<usize> = None;
    let mut span_font_id = primary;
    for (grapheme_idx, grapheme) in run_text.grapheme_indices(true) {
        let abs = run_offset + grapheme_idx;
        let ch = grapheme.chars().next().unwrap_or('\0');
        let next_slot = pick_covering_slot(ch, span_slot, primary, fallback_chain, covers);
        if next_slot == span_slot {
            continue;
        }
        if abs > span_start {
            spans.push(RunSpan {
                start: span_start,
                end: abs,
                slot: span_slot,
                font_id: span_font_id,
            });
        }
        span_start = abs;
        span_slot = next_slot;
        span_font_id = slot_font_id(next_slot, primary, fallback_chain);
    }
    if span_start < run_end {
        spans.push(RunSpan {
            start: span_start,
            end: run_end,
            slot: span_slot,
            font_id: span_font_id,
        });
    }
    spans
}

fn slot_font_id(
    slot: Option<usize>,
    primary: FontId,
    fallback_chain: &[(FontId, SharedString)],
) -> FontId {
    match slot {
        None => primary,
        Some(ix) => fallback_chain[ix].0,
    }
}

fn pick_covering_slot(
    ch: char,
    current: Option<usize>,
    primary: FontId,
    fallback_chain: &[(FontId, SharedString)],
    covers: &impl Fn(FontId, char) -> bool,
) -> Option<usize> {
    if covers(primary, ch) {
        return None;
    }
    let current_id = slot_font_id(current, primary, fallback_chain);
    if covers(current_id, ch) {
        return current;
    }

    fallback_chain
        .iter()
        .position(|(fb_id, _)| covers(*fb_id, ch))
}

fn charmap_covers(loaded_fonts: &[LoadedFont], id: FontId, ch: char) -> bool {
    loaded_fonts
        .get(id.0)
        .is_some_and(|LoadedFont { font, charmap, .. }| {
            charmap.is_some_and(|charmap| charmap.map(font, ch).is_some())
        })
}

fn cosmic_font_features(features: &FontFeatures) -> CosmicFontFeatures {
    let mut result = CosmicFontFeatures::new();
    for &(tag, value) in features.tag_value_list() {
        result.set(cosmic_text::FeatureTag::new(&tag.to_bytes()), value);
    }
    result
}

fn font_into_properties(font: &gpui::Font) -> font_kit::properties::Properties {
    font_kit::properties::Properties {
        style: match font.style {
            gpui::FontStyle::Normal => font_kit::properties::Style::Normal,
            gpui::FontStyle::Italic => font_kit::properties::Style::Italic,
            gpui::FontStyle::Oblique => font_kit::properties::Style::Oblique,
        },
        weight: font_kit::properties::Weight(font.weight.0),
        stretch: Default::default(),
    }
}

fn face_info_into_properties(
    face_info: &cosmic_text::fontdb::FaceInfo,
) -> font_kit::properties::Properties {
    font_kit::properties::Properties {
        style: match face_info.style {
            cosmic_text::Style::Normal => font_kit::properties::Style::Normal,
            cosmic_text::Style::Italic => font_kit::properties::Style::Italic,
            cosmic_text::Style::Oblique => font_kit::properties::Style::Oblique,
        },
        weight: font_kit::properties::Weight(face_info.weight.0.into()),
        stretch: match face_info.stretch {
            cosmic_text::Stretch::Condensed => font_kit::properties::Stretch::CONDENSED,
            cosmic_text::Stretch::Expanded => font_kit::properties::Stretch::EXPANDED,
            cosmic_text::Stretch::ExtraCondensed => font_kit::properties::Stretch::EXTRA_CONDENSED,
            cosmic_text::Stretch::ExtraExpanded => font_kit::properties::Stretch::EXTRA_EXPANDED,
            cosmic_text::Stretch::Normal => font_kit::properties::Stretch::NORMAL,
            cosmic_text::Stretch::SemiCondensed => font_kit::properties::Stretch::SEMI_CONDENSED,
            cosmic_text::Stretch::SemiExpanded => font_kit::properties::Stretch::SEMI_EXPANDED,
            cosmic_text::Stretch::UltraCondensed => font_kit::properties::Stretch::ULTRA_CONDENSED,
            cosmic_text::Stretch::UltraExpanded => font_kit::properties::Stretch::ULTRA_EXPANDED,
        },
    }
}

/// The glyphs swash draws in color: it draws `COLR` version 0 layers but not version 1 paint
/// graphs (<https://github.com/dfrg/swash/issues/21>), so a glyph with only a paint graph is drawn
/// from its outline, in the text color.
const COLOR_GLYPH_SUPPORT: ColorGlyphSupport = ColorGlyphSupport {
    // colr_v1 draws COLRv1 paint graphs, which swash leaves blank.
    colr: ColrSupport::LayersAndPaintGraphs,
    bitmaps: ColorBitmapSupport::Drawn,
};

/// The `cmap` subtable a face maps characters to glyphs with: the one HarfRust shapes with.
///
/// Swash's charmap reads only formats 4 and 12, so it maps nothing in a face whose only
/// Unicode subtable is format 13, as in last-resort fonts that draw every character as one
/// glyph. See <https://github.com/dfrg/swash/issues/162>.
///
/// Skrifa's `Charmap` reads format 13 from version 0.50, but cosmic-text 0.19, and its main
/// branch, allow Skrifa 0.40 to 0.44. Once cosmic-text allows 0.50, replace this type with
/// Skrifa's `Charmap`.
#[derive(Clone, Copy, Debug)]
struct Charmap {
    face_index: u32,
    subtable_index: u16,
    encoding: CmapEncoding,
}

/// How a `cmap` subtable encodes characters.
#[derive(Clone, Copy, Debug)]
enum CmapEncoding {
    Unicode,
    /// A symbol font's subtable, which maps U+0000..=U+00FF at U+F000..=U+F0FF.
    Symbol,
}

impl Charmap {
    /// The subtable HarfRust picks for the face at `face_index` of `data`. Faces whose only
    /// subtable is a Mac Roman one map no characters.
    fn of(data: &[u8], face_index: u32) -> Option<Self> {
        let font = FontRef::from_index(data, face_index).ok()?;
        let (subtable_index, record, _) = font.cmap().ok()?.best_subtable()?;
        let encoding = match record.platform_id() {
            PlatformId::Macintosh => return None,
            _ if record.is_symbol() => CmapEncoding::Symbol,
            _ => CmapEncoding::Unicode,
        };
        Some(Self {
            face_index,
            subtable_index,
            encoding,
        })
    }

    /// The glyph `font` draws `character` with, if the subtable maps it.
    fn map(self, font: &CosmicTextFont, character: char) -> Option<GlyphId> {
        let Self {
            face_index,
            subtable_index,
            encoding,
        } = self;
        let font = FontRef::from_index(font.data(), face_index).ok()?;
        let cmap = font.cmap().ok()?;
        let subtable = cmap
            .encoding_records()
            .get(usize::from(subtable_index))?
            .subtable(cmap.offset_data())
            .ok()?;
        let code_point = u32::from(character);
        let glyph_id = subtable
            .map_codepoint(code_point)
            .or_else(|| match encoding {
                CmapEncoding::Symbol if code_point <= 0xFF => {
                    subtable.map_codepoint(0xF000 + code_point)
                }
                CmapEncoding::Symbol | CmapEncoding::Unicode => None,
            })?
            .to_u32();
        (glyph_id != 0).then_some(GlyphId(glyph_id))
    }
}

fn charmap_of(db: &cosmic_text::fontdb::Database, id: cosmic_text::fontdb::ID) -> Option<Charmap> {
    db.with_face_data(id, Charmap::of).flatten()
}

fn font_face_info(db: &cosmic_text::fontdb::Database, id: cosmic_text::fontdb::ID) -> FontFaceInfo {
    db.with_face_data(id, |data, face_index| {
        FontFaceInfo::from_font_data(data, face_index, COLOR_GLYPH_SUPPORT)
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{FontFeatureTag, LineGeometry, font, px};

    #[test]
    fn native_carets_follow_bidi_edges_and_ligature_advance() -> Result<()> {
        let system = CosmicTextSystem::new_without_system_fonts("IBM Plex Sans");
        system.add_fonts(vec![Cow::Borrowed(include_bytes!(
            "../../../../assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf"
        ))])?;
        let font_id = system.font_id(&Font {
            features: FontFeatures::new([(FontFeatureTag::expect_valid(*b"liga"), 1)]),
            ..font("IBM Plex Sans")
        })?;
        // The bundled face has no Hebrew glyphs. Exercise a real RTL run
        // with directional overrides and a combining mark it does cover.
        let text = "a\u{202e}A\u{0327}d\u{202c}fi";
        let rtl = text.find('A').unwrap();
        let d = text.find('d').unwrap();
        let fi = text.find("fi").unwrap();
        let runs = [FontRun {
            font_id,
            len: text.len(),
        }];
        let (line, carets) = system
            .layout_line_with_carets(text, px(18.), &runs)
            .unwrap();
        let edge = |byte| carets.iter().find(|e| e.0 == byte).copied().unwrap();
        let (_, right, left) = edge(rtl);
        assert!(right > left);
        let (_, middle, same) = edge(d);
        assert_eq!(middle, same);
        assert!(left < middle && middle < right);
        let (_, next, previous) = edge(fi);
        assert!((right - next).abs() < px(0.001));
        assert!((left - previous).abs() < px(0.001));

        let glyphs = line.runs.iter().flat_map(|r| &r.glyphs);
        assert!(glyphs.clone().all(|g| g.id.0 != 0));
        assert_eq!(glyphs.filter(|g| g.index >= fi).count(), 1);
        let (_, split, same) = edge(fi + 1);
        assert_eq!(split, same);
        assert!(edge(fi).1 < split && split < line.width);
        let geometry = LineGeometry::with_carets(&line, text, &carets);
        assert_eq!(geometry.ranges(0..d).len(), 2);
        assert_eq!(geometry.closest_index(split), fi + 1);
        assert_eq!(system.layout_line(text, px(18.), &runs).width, line.width);
        Ok(())
    }
}
