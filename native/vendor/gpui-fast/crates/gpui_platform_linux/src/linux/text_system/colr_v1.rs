// Copyright 2022 - 2025 Zed Industries, Inc.
// Copyright 2026 Longbridge.
// SPDX-License-Identifier: Apache-2.0
// Adapted from longbridge/gpui-fast c606fa6, gpui_renderer_wgpu/src/fast/colr_v1.rs.

//! Rasterizes COLRv1 color glyphs.
//!
//! Swash only understands COLRv0 layers, bitmap strikes (CBDT/sbix) and plain
//! outlines. A font that ships its emoji only as COLRv1 paint graphs — such as
//! `Noto-COLRv1.ttf`, the only emoji font Fedora installs by default — falls
//! through to the (empty) outline, so every emoji renders blank
//! (longbridge/gpui-kit#4267).
//!
//! For those glyphs this module walks the paint graph with skrifa's
//! [`ColorPainter`] and draws it with tiny-skia: solid fills, linear, radial and
//! sweep gradients, glyph and box clips, and composited layers. The result is
//! handed back as a swash color image, so the rest of the renderer (bounds,
//! atlas upload) is unchanged. Fonts that swash already handles never take
//! this path.

use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    color::{Brush, ColorGlyphFormat, ColorPainter, ColorStop, CompositeMode, Extend, Transform},
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
    raw::{TableProvider, types::BoundingBox},
};
use swash::scale::image::{Content, Image};
use swash::zeno::Placement;
use tiny_skia::{
    BlendMode, Color, FillRule, GradientStop, LinearGradient, Mask, Paint, Path, PathBuilder,
    Pixmap, PixmapPaint, Point, RadialGradient, Rect, Shader, SpreadMode, SweepGradient,
};

/// Palette index COLR uses for "the current text color".
const FOREGROUND_PALETTE_INDEX: u16 = 0xFFFF;

/// The hook `render_glyph_image` calls for emoji glyphs.
pub(crate) fn for_params(
    font: &cosmic_text::Font,
    db: &cosmic_text::fontdb::Database,
    params: &gpui::RenderGlyphParams,
) -> Option<Image> {
    let index = db.face(font.id())?.index;
    let glyph_id = u16::try_from(params.glyph_id.0).ok()?;
    // Same offset swash gets for every other glyph.
    let offset = (
        params.subpixel_variant.x as f32 / gpui::SUBPIXEL_VARIANTS_X as f32 / params.scale_factor,
        params.subpixel_variant.y as f32 / gpui::SUBPIXEL_VARIANTS_Y as f32 / params.scale_factor,
    );
    render(
        font.data(),
        index,
        glyph_id,
        f32::from(params.font_size) * params.scale_factor,
        offset,
    )
}

/// Renders `glyph_id` from the face at `index` in `data` when it is a COLRv1
/// glyph that swash cannot draw: the glyph has a COLRv1 paint, no COLRv0
/// layers, and the font carries no bitmap strikes. Returns `None` for every
/// other glyph so the caller keeps using swash.
///
/// `ppem` is the pixel size of one em, `offset` the subpixel offset in pixels
/// (x right, y up, as swash's render offset).
pub(crate) fn render(
    data: &[u8],
    index: u32,
    glyph_id: u16,
    ppem: f32,
    offset: (f32, f32),
) -> Option<Image> {
    let font = FontRef::from_index(data, index).ok()?;
    if font.cbdt().is_ok() || font.sbix().is_ok() {
        return None;
    }
    let glyph_id = GlyphId::new(glyph_id as u32);
    let colors = font.color_glyphs();
    if colors
        .get_with_format(glyph_id, ColorGlyphFormat::ColrV0)
        .is_some()
    {
        return None;
    }
    let glyph = colors.get_with_format(glyph_id, ColorGlyphFormat::ColrV1)?;
    let upem = font.head().ok()?.units_per_em();
    if upem == 0 || ppem.is_nan() || ppem <= 0.0 {
        return None;
    }
    let scale = ppem / upem as f32;

    // Pixel bounds (y up) of the glyph: its clip box when the font has one,
    // otherwise the em box spanning the font's ascent and descent.
    let bounds = glyph
        .bounding_box(LocationRef::default(), Size::new(ppem))
        .unwrap_or_else(|| {
            let metrics = font.metrics(Size::new(ppem), LocationRef::default());
            BoundingBox {
                x_min: 0.0,
                y_min: metrics.descent.min(0.0),
                x_max: ppem,
                y_max: metrics.ascent.max(ppem * 0.8),
            }
        });
    let left = (bounds.x_min + offset.0).floor() as i32;
    let right = (bounds.x_max + offset.0).ceil() as i32;
    let top = (bounds.y_max + offset.1).ceil() as i32;
    let bottom = (bounds.y_min + offset.1).floor() as i32;
    let width = u32::try_from(right - left).ok().filter(|w| *w > 0)?;
    let height = u32::try_from(top - bottom).ok().filter(|h| *h > 0)?;

    // Font units (y up) to pixmap pixels (y down).
    let base = tiny_skia::Transform::from_row(
        scale,
        0.0,
        0.0,
        -scale,
        offset.0 - left as f32,
        top as f32 - offset.1,
    );
    let palette = font
        .color_palettes()
        .get(0)
        .map(|palette| palette.colors().to_vec())
        .unwrap_or_default();

    let mut painter = Painter {
        font: &font,
        palette,
        width,
        height,
        layers: vec![Pixmap::new(width, height)?],
        transforms: vec![base],
        clips: vec![None],
    };
    glyph.paint(LocationRef::default(), &mut painter).ok()?;
    let pixmap = painter.layers.into_iter().next()?;

    // The sprite pipeline expects straight (not premultiplied) RGBA.
    let data = pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let color = pixel.demultiply();
            [color.red(), color.green(), color.blue(), color.alpha()]
        })
        .collect::<Vec<u8>>();
    if data.chunks_exact(4).all(|pixel| pixel[3] == 0) {
        return None;
    }

    let mut image = Image::new();
    image.content = Content::Color;
    image.placement = Placement {
        left,
        top,
        width,
        height,
    };
    image.data = data;
    Some(image)
}

struct Painter<'a, 'f> {
    font: &'a FontRef<'f>,
    palette: Vec<skrifa::raw::tables::cpal::ColorRecord>,
    width: u32,
    height: u32,
    /// Layer stack; the first entry is the output.
    layers: Vec<Pixmap>,
    transforms: Vec<tiny_skia::Transform>,
    /// Clip stack; `None` means "no clip".
    clips: Vec<Option<Mask>>,
}

impl Painter<'_, '_> {
    fn transform(&self) -> tiny_skia::Transform {
        *self
            .transforms
            .last()
            .expect("transform stack is never empty")
    }

    fn push_clip_path(&mut self, path: Option<Path>) {
        let mut mask = match self.clips.last().cloned().flatten() {
            Some(mask) => mask,
            None => {
                let mut mask = Mask::new(self.width, self.height).expect("non-empty size");
                mask.data_mut().fill(255);
                mask
            }
        };
        match path {
            Some(path) => mask.intersect_path(&path, FillRule::Winding, true, self.transform()),
            None => mask.data_mut().fill(0),
        }
        self.clips.push(Some(mask));
    }

    fn color(&self, palette_index: u16, alpha: f32) -> Color {
        let (r, g, b, a) = if palette_index == FOREGROUND_PALETTE_INDEX {
            (0, 0, 0, 255)
        } else {
            match self.palette.get(palette_index as usize) {
                Some(c) => (c.red, c.green, c.blue, c.alpha),
                None => (0, 0, 0, 255),
            }
        };
        let alpha = (a as f32 / 255.0 * alpha).clamp(0.0, 1.0);
        Color::from_rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, alpha)
            .unwrap_or(Color::TRANSPARENT)
    }

    fn stops(&self, stops: &[ColorStop]) -> Vec<GradientStop> {
        stops
            .iter()
            .map(|stop| {
                GradientStop::new(
                    stop.offset.clamp(0.0, 1.0),
                    self.color(stop.palette_index, stop.alpha),
                )
            })
            .collect()
    }

    fn shader(&self, brush: Brush<'_>) -> Option<Shader<'static>> {
        let transform = self.transform();
        match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => Some(Shader::SolidColor(self.color(palette_index, alpha))),
            Brush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => LinearGradient::new(
                Point::from_xy(p0.x, p0.y),
                Point::from_xy(p1.x, p1.y),
                self.stops(color_stops),
                spread(extend),
                transform,
            ),
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => RadialGradient::new(
                Point::from_xy(c0.x, c0.y),
                r0.max(0.0),
                Point::from_xy(c1.x, c1.y),
                r1.max(0.0),
                self.stops(color_stops),
                spread(extend),
                transform,
            ),
            Brush::SweepGradient {
                c0,
                start_angle,
                end_angle,
                color_stops,
                extend,
            } => SweepGradient::new(
                Point::from_xy(c0.x, c0.y),
                start_angle,
                end_angle,
                self.stops(color_stops),
                spread(extend),
                transform,
            ),
        }
    }
}

impl ColorPainter for Painter<'_, '_> {
    fn push_transform(&mut self, t: Transform) {
        let t = tiny_skia::Transform::from_row(t.xx, t.yx, t.xy, t.yy, t.dx, t.dy);
        let next = self.transform().pre_concat(t);
        self.transforms.push(next);
    }

    fn pop_transform(&mut self) {
        if self.transforms.len() > 1 {
            self.transforms.pop();
        }
    }

    fn push_clip_glyph(&mut self, glyph_id: GlyphId) {
        let mut pen = Pen(PathBuilder::new());
        let drawn = self
            .font
            .outline_glyphs()
            .get(glyph_id)
            .and_then(|outline| {
                outline
                    .draw(
                        DrawSettings::unhinted(Size::unscaled(), LocationRef::default()),
                        &mut pen,
                    )
                    .ok()
            });
        let path = drawn.and_then(|_| pen.0.finish());
        self.push_clip_path(path);
    }

    fn push_clip_box(&mut self, clip_box: BoundingBox<f32>) {
        let path = Rect::from_ltrb(
            clip_box.x_min,
            clip_box.y_min,
            clip_box.x_max,
            clip_box.y_max,
        )
        .map(PathBuilder::from_rect);
        self.push_clip_path(path);
    }

    fn pop_clip(&mut self) {
        if self.clips.len() > 1 {
            self.clips.pop();
        }
    }

    fn fill(&mut self, brush: Brush<'_>) {
        let Some(shader) = self.shader(brush) else {
            return;
        };
        let paint = Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        };
        let rect = Rect::from_xywh(0.0, 0.0, self.width as f32, self.height as f32)
            .expect("non-empty size");
        let clip = self.clips.last().and_then(Option::as_ref);
        if let Some(layer) = self.layers.last_mut() {
            layer.fill_rect(rect, &paint, tiny_skia::Transform::identity(), clip);
        }
    }

    fn push_layer(&mut self, _composite_mode: CompositeMode) {
        if let Some(layer) = Pixmap::new(self.width, self.height) {
            self.layers.push(layer);
        }
    }

    fn pop_layer_with_mode(&mut self, composite_mode: CompositeMode) {
        if self.layers.len() < 2 {
            return;
        }
        let layer = self.layers.pop().expect("checked above");
        let clip = self.clips.last().and_then(Option::as_ref);
        let paint = PixmapPaint {
            blend_mode: blend_mode(composite_mode),
            ..PixmapPaint::default()
        };
        if let Some(below) = self.layers.last_mut() {
            below.draw_pixmap(
                0,
                0,
                layer.as_ref(),
                &paint,
                tiny_skia::Transform::identity(),
                clip,
            );
        }
    }
}

struct Pen(PathBuilder);

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0.quad_to(cx0, cy0, x, y);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.cubic_to(cx0, cy0, cx1, cy1, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

fn spread(extend: Extend) -> SpreadMode {
    match extend {
        Extend::Repeat => SpreadMode::Repeat,
        Extend::Reflect => SpreadMode::Reflect,
        _ => SpreadMode::Pad,
    }
}

fn blend_mode(mode: CompositeMode) -> BlendMode {
    match mode {
        CompositeMode::Clear => BlendMode::Clear,
        CompositeMode::Src => BlendMode::Source,
        CompositeMode::Dest => BlendMode::Destination,
        CompositeMode::SrcOver => BlendMode::SourceOver,
        CompositeMode::DestOver => BlendMode::DestinationOver,
        CompositeMode::SrcIn => BlendMode::SourceIn,
        CompositeMode::DestIn => BlendMode::DestinationIn,
        CompositeMode::SrcOut => BlendMode::SourceOut,
        CompositeMode::DestOut => BlendMode::DestinationOut,
        CompositeMode::SrcAtop => BlendMode::SourceAtop,
        CompositeMode::DestAtop => BlendMode::DestinationAtop,
        CompositeMode::Xor => BlendMode::Xor,
        CompositeMode::Plus => BlendMode::Plus,
        CompositeMode::Screen => BlendMode::Screen,
        CompositeMode::Overlay => BlendMode::Overlay,
        CompositeMode::Darken => BlendMode::Darken,
        CompositeMode::Lighten => BlendMode::Lighten,
        CompositeMode::ColorDodge => BlendMode::ColorDodge,
        CompositeMode::ColorBurn => BlendMode::ColorBurn,
        CompositeMode::HardLight => BlendMode::HardLight,
        CompositeMode::SoftLight => BlendMode::SoftLight,
        CompositeMode::Difference => BlendMode::Difference,
        CompositeMode::Exclusion => BlendMode::Exclusion,
        CompositeMode::Multiply => BlendMode::Multiply,
        CompositeMode::HslHue => BlendMode::Hue,
        CompositeMode::HslSaturation => BlendMode::Saturation,
        CompositeMode::HslColor => BlendMode::Color,
        CompositeMode::HslLuminosity => BlendMode::Luminosity,
        _ => BlendMode::SourceOver,
    }
}
