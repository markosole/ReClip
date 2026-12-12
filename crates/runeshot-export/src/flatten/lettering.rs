use std::cell::RefCell;

use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamily, FontStyle, FontWeight, Layout,
    LayoutContext, PositionedLayoutItem, StyleProperty,
};
use runeshot_domain::DocumentSize;
use runeshot_editor::{
    NodeMeta, StepBadgeNode, TextAlign, TextLayout, TextNode, TextStyle, Transform2D,
};
use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    instance::{LocationRef, NormalizedCoord, Size},
    outline::{DrawSettings, OutlinePen},
};
use tiny_skia::{Path, PathBuilder, Transform};

use super::{
    FlattenError, PixelSurface, enforce_limit,
    vector::{paint_layers, scalar},
};

thread_local! {
    // Reuse system font discovery and shaping scratch on the render worker.
    static FONTS: RefCell<(FontContext,LayoutContext<()>)> = RefCell::new((FontContext::new(),LayoutContext::new()));
}

struct GlyphPen<'a> {
    path: &'a mut PathBuilder,
    x: f32,
    y: f32,
    skew: f32,
}

impl GlyphPen<'_> {
    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x + self.skew * y, self.y - y)
    }
}

impl OutlinePen for GlyphPen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        self.path.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        self.path.line_to(x, y);
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (cx, cy) = self.point(cx, cy);
        let (x, y) = self.point(x, y);
        self.path.quad_to(cx, cy, x, y);
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        let (ax, ay) = self.point(ax, ay);
        let (bx, by) = self.point(bx, by);
        let (x, y) = self.point(x, y);
        self.path.cubic_to(ax, ay, bx, by, x, y);
    }
    fn close(&mut self) {
        self.path.close();
    }
}

fn shape(value: &str, style: &TextStyle, width: Option<f32>) -> Result<Layout<()>, FlattenError> {
    enforce_limit("text bytes", value.len() as u64, 131_072)?;
    FONTS.with(|cell| {
        let (fonts, ctx) = &mut *cell.borrow_mut();
        let mut builder = ctx.ranged_builder(fonts, value, 1.0, false);
        builder.push_default(StyleProperty::FontFamily(FontFamily::Source(
            style.font_family.as_str().into(),
        )));
        builder.push_default(StyleProperty::FontSize(scalar(style.font_size)?));
        builder.push_default(StyleProperty::LineHeight(
            parley::LineHeight::FontSizeRelative(scalar(style.line_height)?),
        ));
        if style.bold {
            builder.push_default(StyleProperty::FontWeight(FontWeight::BOLD));
        }
        if style.italic {
            builder.push_default(StyleProperty::FontStyle(FontStyle::Italic));
        }
        let mut layout: Layout<()> = builder.build(value);
        layout.break_all_lines(width);
        layout.align(
            match style.align {
                TextAlign::Start => Alignment::Left,
                TextAlign::Center => Alignment::Center,
                TextAlign::End => Alignment::Right,
            },
            AlignmentOptions::default(),
        );
        Ok(layout)
    })
}

/// The dimensions, font size and text origin shared by the inline editor and rendered text.
#[derive(Clone, Copy, Debug)]
pub struct TextBoxMetrics {
    pub width: f64,
    pub height: f64,
    pub font_size: f64,
    pub inset_x: f64,
    pub inset_top: f64,
}

struct ShapedBox {
    layout: Layout<()>,
    metrics: TextBoxMetrics,
}

fn shape_box(
    value: &str,
    style: &TextStyle,
    wrap_width: Option<f64>,
) -> Result<ShapedBox, FlattenError> {
    // Reserve room for bearings, such as italic overhangs, and for rasterizer rounding.
    let padding = style.font_size * 0.075;
    let inner_width = wrap_width
        .map(|w| scalar((w - 2.0 * padding).max(0.0)))
        .transpose()?;
    let layout = shape(value, style, inner_width)?;
    let mut top = 0.0_f32;
    let mut bottom = layout.height();
    for line in layout.lines() {
        let line = line.metrics();
        top = top.min(line.content_block_min_coord);
        bottom = bottom.max(line.content_block_max_coord);
    }
    let width = if wrap_width.is_some() {
        layout.width() // Trailing whitespace hangs past the wrap edge.
    } else {
        layout.full_width()
    };
    Ok(ShapedBox {
        metrics: TextBoxMetrics {
            width: f64::from(width) + 2.0 * padding,
            height: f64::from(bottom - top) + 2.0 * padding,
            font_size: style.font_size,
            inset_x: padding,
            inset_top: padding - f64::from(top),
        },
        layout,
    })
}

fn shape_text_box(
    value: &str,
    style: &TextStyle,
    fixed_size: Option<DocumentSize>,
) -> Result<ShapedBox, FlattenError> {
    let wrap_width = fixed_size.map(DocumentSize::width);
    let nominal = shape_box(value, style, wrap_width)?;
    let Some(size) = fixed_size else {
        return Ok(nominal);
    };
    let fits = |text: &ShapedBox| {
        text.metrics.width <= size.width() && text.metrics.height <= size.height()
    };
    if fits(&nominal) {
        return Ok(nominal);
    }

    // Rewrap each candidate. A narrower percentage of the font size may remove whole lines.
    let (mut lower, mut upper) = (0.0_f64, style.font_size);
    let mut style = style.clone();
    let mut best = None;
    for _ in 0..18 {
        style.font_size = lower.midpoint(upper);
        let candidate = shape_box(value, &style, wrap_width)?;
        if fits(&candidate) {
            lower = style.font_size;
            best = Some(candidate);
        } else {
            upper = style.font_size;
        }
        if best.is_some() && upper - lower < 0.01 {
            break;
        }
    }
    if let Some(best) = best {
        Ok(best)
    } else {
        style.font_size = upper / 1024.0;
        shape_box(value, &style, wrap_width)
    }
}

/// Lays out click-created text at its preferred size, or wraps and fits it to the drawn box.
pub fn text_box_metrics(
    value: &str,
    style: &TextStyle,
    fixed_size: Option<DocumentSize>,
) -> Result<TextBoxMetrics, FlattenError> {
    Ok(shape_text_box(value, style, fixed_size)?.metrics)
}

/// Measures text at its preferred size with an optional wrapping width.
pub fn measure_text(
    value: &str,
    style: &TextStyle,
    wrap_width: Option<f64>,
) -> Result<(f64, f64), FlattenError> {
    let metrics = shape_box(value, style, wrap_width)?.metrics;
    Ok((
        metrics.width.ceil().max(1.0),
        metrics.height.ceil().max(1.0),
    ))
}

fn glyph_path(layout: &Layout<()>, inset: [f32; 2]) -> Result<Option<Path>, FlattenError> {
    let mut path = PathBuilder::new();
    for line in layout.lines() {
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };
            let run = glyph_run.run();
            let font = FontRef::from_index(run.font().data.as_ref(), run.font().index)
                .map_err(|_| FlattenError::FontRendering)?;
            let outlines = font.outline_glyphs();
            let coords = run
                .normalized_coords()
                .iter()
                .map(|c| NormalizedCoord::from_bits(c.to_bits()))
                .collect::<Vec<_>>();
            let location = LocationRef::new(&coords);
            let size = Size::new(run.font_size());
            for glyph in glyph_run.positioned_glyphs() {
                let mut pen = GlyphPen {
                    path: &mut path,
                    x: glyph.x + inset[0],
                    y: glyph.y + inset[1],
                    skew: run.synthesis().skew().unwrap_or(0.0).to_radians().tan(),
                };
                let outline = outlines
                    .get(GlyphId::new(glyph.id))
                    .ok_or(FlattenError::FontRendering)?;
                outline
                    .draw(DrawSettings::unhinted(size, location), &mut pen)
                    .map_err(|_| FlattenError::FontRendering)?;
            }
        }
    }
    Ok(path.finish())
}

fn text_path(text: &TextNode) -> Result<Option<Path>, FlattenError> {
    if text.layout == TextLayout::Legacy {
        let width = (!text.auto_width)
            .then(|| scalar(text.bounds.size().width()))
            .transpose()?;
        return glyph_path(&shape(&text.text, &text.style, width)?, [0.0, 0.0]);
    }
    let shaped = shape_text_box(
        &text.text,
        &text.style,
        (!text.auto_width).then_some(text.bounds.size()),
    )?;
    glyph_path(
        &shaped.layout,
        [
            scalar(shaped.metrics.inset_x)?,
            scalar(shaped.metrics.inset_top)?,
        ],
    )
}

pub(super) fn text_bounds(
    text: &TextNode,
    world: Transform2D,
) -> Result<Option<runeshot_domain::DocumentRect>, FlattenError> {
    if text.style.color.alpha() == 0.0 {
        return Ok(None);
    }
    let Some(path) = text_path(text)? else {
        return Ok(None);
    };
    let origin = Transform2D::translation(text.bounds.left(), text.bounds.top())?;
    let Some(paint) = super::canvas::path_bounds(&path, origin.then(world))? else {
        return Ok(None);
    };
    let clip = super::canvas::capsule_bounds(
        super::transformed_rect(text.bounds, world)?,
        0.0,
        Transform2D::IDENTITY,
    )?;
    Ok(paint.intersection(clip))
}

pub(super) fn text(
    surface: &mut PixelSurface,
    text: &TextNode,
    world: Transform2D,
    meta: &NodeMeta,
) -> Result<(), FlattenError> {
    if !overlaps_surface(surface, text.bounds, world)? {
        return Ok(());
    }
    if let Some(path) = text_path(text)? {
        let world = Transform2D::translation(text.bounds.left(), text.bounds.top())?.then(world);
        let clip = runeshot_domain::DocumentRect::from_xywh(
            0.0,
            0.0,
            text.bounds.size().width(),
            text.bounds.size().height(),
        )?;
        super::vector::paint_clipped(
            surface,
            path,
            world,
            super::rgba8(text.style.color, f64::from(meta.opacity.get())),
            meta.blend_mode,
            Some(clip),
        )?;
    }
    Ok(())
}

pub(super) fn badge(
    surface: &mut PixelSurface,
    step: &StepBadgeNode,
    world: Transform2D,
    meta: &NodeMeta,
) -> Result<(), FlattenError> {
    let rect = runeshot_domain::DocumentRect::from_xywh(
        step.center.x() - step.radius,
        step.center.y() - step.radius,
        2.0 * step.radius,
        2.0 * step.radius,
    )?;
    if !overlaps_surface(surface, rect, world)? {
        return Ok(());
    }
    paint_layers(surface, badge_paths(step)?, world, meta)
}

pub(super) fn badge_paths(
    step: &StepBadgeNode,
) -> Result<Vec<(Path, runeshot_editor::Rgba)>, FlattenError> {
    let radius = scalar(step.radius)?;
    let cx = scalar(step.center.x())?;
    let cy = scalar(step.center.y())?;
    let disk = PathBuilder::from_circle(cx, cy, radius).ok_or(FlattenError::InvalidTransform)?;
    let style = TextStyle {
        font_family: "Segoe UI, sans-serif".into(),
        font_size: step.radius * 1.3,
        color: step.text_color,
        bold: true,
        italic: false,
        align: TextAlign::Start,
        line_height: 1.2,
    };
    let digits = glyph_path(&shape(&step.number.to_string(), &style, None)?, [0.0, 0.0])?
        .ok_or(FlattenError::FontRendering)?;
    let ink = digits
        .compute_tight_bounds()
        .ok_or(FlattenError::FontRendering)?;
    let scale = (radius * 1.5 / ink.width())
        .min(radius * 1.25 / ink.height())
        .min(1.0);
    let tx = cx - ink.left().midpoint(ink.right()) * scale;
    let ty = cy - ink.top().midpoint(ink.bottom()) * scale;
    let digits = digits
        .transform(Transform::from_row(scale, 0.0, 0.0, scale, tx, ty))
        .ok_or(FlattenError::InvalidTransform)?;
    Ok(vec![(disk, step.fill), (digits, step.text_color)])
}

fn overlaps_surface(
    surface: &PixelSurface,
    rect: runeshot_domain::DocumentRect,
    world: Transform2D,
) -> Result<bool, FlattenError> {
    Ok(super::raster_bounds_for_points(
        &super::transformed_rect(rect, world)?,
        surface.width(),
        surface.height(),
    )
    .is_some())
}
