//! A single headless rendering path serves the canvas, image export, layer
//! operations and rasterization. All coordinates are document pixels.
use crate::{
    filters, tools, Blend, Color, Content, Document, Layer, Object, Shape, MAX_DIM, MAX_PIXELS,
};
use cairo::{Context, Error, Format, ImageSurface, LineCap, LineJoin};
use image::RgbaImage;
use pango::glib::translate::{from_glib_full, ToGlibPtr};
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::sync::Arc;

// Pango's layout API is safe Rust. Only the two Cairo integration points
// require native calls. They need no display, GTK initialization or font DPI.
#[link(name = "pangocairo-1.0")]
extern "C" {
    fn pango_cairo_create_layout(cr: *mut cairo::ffi::cairo_t) -> *mut pango::ffi::PangoLayout;
    fn pango_cairo_show_layout(cr: *mut cairo::ffi::cairo_t, layout: *mut pango::ffi::PangoLayout);
}

fn layout(
    cr: &Context,
    text: &str,
    font: &str,
    size: f64,
    bold: bool,
    italic: bool,
    width: f64,
) -> pango::Layout {
    // SAFETY: the context is live for the call, and Pango transfers a full
    // reference to the returned GObject to the caller.
    let layout: pango::Layout =
        unsafe { from_glib_full(pango_cairo_create_layout(cr.to_raw_none())) };
    let mut desc = pango::FontDescription::new();
    desc.set_family(font.split('\0').next().unwrap_or_default());
    desc.set_absolute_size(size.clamp(1., 4096.) * pango::SCALE as f64);
    if bold {
        desc.set_weight(pango::Weight::Bold);
    }
    if italic {
        desc.set_style(pango::Style::Italic);
    }
    layout.set_font_description(Some(&desc));
    if width > 0. {
        layout.set_width((width * pango::SCALE as f64).round() as i32);
        layout.set_wrap(pango::WrapMode::WordChar);
    }
    layout.set_text(&text.replace('\0', "�"));
    layout
}

fn scratch() -> Result<Context, Error> {
    Context::new(ImageSurface::create(Format::ARgb32, 1, 1)?)
}

pub fn text_size(text: &str, font: &str, size: f64, bold: bool, italic: bool) -> (f64, f64) {
    wrapped_text_size(text, font, size, bold, italic, 0.)
}

pub fn wrapped_text_size(
    text: &str,
    font: &str,
    size: f64,
    bold: bool,
    italic: bool,
    width: f64,
) -> (f64, f64) {
    let Ok(cr) = scratch() else {
        return (size, size);
    };
    let l = layout(&cr, text, font, size, bold, italic, width);
    let (w, h) = l.pixel_size();
    (f64::from(w.max(1)).max(width), f64::from(h.max(1)))
}

/// Cairo ARGB32 stores native-endian *premultiplied* components.
pub fn cairo_surface(image: &RgbaImage) -> Result<ImageSurface, Error> {
    let (w, h) = image.dimensions();
    let mut surface = surface(w, h)?;
    {
        let mut data = surface.data().map_err(|_| Error::SurfaceFinished)?;
        for (dst, p) in data.as_chunks_mut::<4>().0.iter_mut().zip(image.pixels()) {
            let [r, g, b, a] = p.0.map(u32::from);
            let pm = |v| (v * a + 127u32) / 255u32;
            dst.copy_from_slice(&((a << 24) | (pm(r) << 16) | (pm(g) << 8) | pm(b)).to_ne_bytes());
        }
    }
    Ok(surface)
}

fn surface(w: u32, h: u32) -> Result<ImageSurface, Error> {
    validate_dimensions(w, h)?;
    ImageSurface::create(Format::ARgb32, w as i32, h as i32)
}

fn validate_dimensions(w: u32, h: u32) -> Result<(), Error> {
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM || w as u64 * h as u64 > MAX_PIXELS {
        return Err(Error::InvalidSize);
    }
    Ok(())
}

fn read_surface(surface: ImageSurface) -> Result<RgbaImage, Error> {
    let (w, h) = (surface.width() as u32, surface.height() as u32);
    let data = surface.take_data().map_err(|_| Error::SurfaceFinished)?;
    let mut image = RgbaImage::new(w, h);
    for (dst, p) in image.pixels_mut().zip(data.as_chunks::<4>().0) {
        let [a, r, g, b] = u32::from_ne_bytes(*p).to_be_bytes();
        dst.0 = if a == 0 || a == 255 {
            [r, g, b, a]
        } else {
            let alpha = u32::from(a);
            let straight = |v: u8| ((u32::from(v) * 255 + alpha / 2) / alpha).min(255) as u8;
            [straight(r), straight(g), straight(b), a]
        };
    }
    Ok(image)
}

fn source(cr: &Context, color: Color) {
    let [r, g, b, a] = color.map(|n| f64::from(n) / 255.);
    cr.set_source_rgba(r, g, b, a);
}

fn rectangle(cr: &Context, w: f64, h: f64, r: f64) {
    let r = r.max(0.).min(w * 0.5).min(h * 0.5);
    if r == 0. {
        cr.rectangle(0., 0., w, h);
        return;
    }
    for (x, y, t) in [
        (w - r, r, -FRAC_PI_2),
        (w - r, h - r, 0.),
        (r, h - r, FRAC_PI_2),
        (r, r, PI),
    ] {
        cr.arc(x, y, r, t, t + FRAC_PI_2);
    }
    cr.close_path();
}

/// The selection outline and rendering share all geometry, including the
/// actual curve and the open arrowhead (which can extend beyond the box).
fn shape_path(cr: &Context, obj: &Object) -> Result<(), Error> {
    let Content::Shape {
        shape,
        width,
        radius,
        points,
        ..
    } = &obj.kind
    else {
        return Ok(());
    };
    let (w, h) = (obj.w, obj.h);
    cr.set_line_join(LineJoin::Round);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_width(*width);
    let at = |i: usize, default: (f64, f64)| {
        let (x, y) = points.get(i).copied().unwrap_or(default);
        (x * w, y * h)
    };
    match shape {
        Shape::Rectangle => rectangle(cr, w, h, *radius),
        Shape::Ellipse => {
            cr.save()?;
            cr.translate(w * 0.5, h * 0.5);
            cr.scale(w * 0.5, h * 0.5);
            cr.arc(0., 0., 1., 0., TAU);
            cr.restore()?;
        }
        Shape::Triangle => {
            cr.move_to(w * 0.5, 0.);
            cr.line_to(w, h);
            cr.line_to(0., h);
            cr.close_path();
        }
        Shape::Polygon if points.len() >= 3 => {
            for (i, (x, y)) in points.iter().enumerate() {
                if i == 0 {
                    cr.move_to(x * w, y * h)
                } else {
                    cr.line_to(x * w, y * h)
                }
            }
            cr.close_path();
        }
        Shape::Polygon | Shape::Star => {
            let n = if *shape == Shape::Star { 10 } else { 6 };
            for i in 0..n {
                let (sin, cos) = (i as f64 * TAU / n as f64 - FRAC_PI_2).sin_cos();
                let r = if n == 10 && i % 2 == 1 { 0.22 } else { 0.5 };
                let (x, y) = ((0.5 + r * cos) * w, (0.5 + r * sin) * h);
                if i == 0 {
                    cr.move_to(x, y)
                } else {
                    cr.line_to(x, y)
                }
            }
            cr.close_path();
        }
        Shape::Curve => {
            let (x, y) = at(0, (0., 0.));
            let (x1, y1) = at(1, (0.33, 0.));
            let (x2, y2) = at(2, (0.67, 1.));
            let (x3, y3) = at(3, (1., 1.));
            cr.move_to(x, y);
            cr.curve_to(x1, y1, x2, y2, x3, y3);
        }
        Shape::Arrow | Shape::Line => {
            let (x, y) = at(0, (0., 0.));
            let (u, v) = at(1, (1., 1.));
            cr.move_to(x, y);
            cr.line_to(u, v);
            if *shape == Shape::Arrow {
                let angle = (y - v).atan2(x - u);
                let length = (width * 3.5).max(10.).min((x - u).hypot(y - v) * 0.65);
                for a in [angle - 0.5, angle + 0.5] {
                    cr.move_to(u, v);
                    cr.line_to(u + a.cos() * length, v + a.sin() * length);
                }
            }
        }
    }
    cr.status()
}

fn colors(obj: &Object) -> (Option<Color>, Option<Color>) {
    match &obj.kind {
        Content::Shape {
            shape: Shape::Line | Shape::Curve | Shape::Arrow,
            fill,
            stroke,
            ..
        } => (None, (*stroke).or(*fill)),
        Content::Shape { fill, stroke, .. } => (*fill, *stroke),
        _ => (None, None),
    }
}

pub fn hit_test(obj: &Object, doc_x: f64, doc_y: f64, tolerance: f64) -> bool {
    if !obj.visible || obj.w <= 0. || obj.h <= 0. {
        return false;
    }
    let (u, v) = tools::local(obj, (doc_x, doc_y));
    let inside = (0.0..1.).contains(&u) && (0.0..1.).contains(&v);
    match &obj.kind {
        Content::Pixels(p) => {
            inside
                && p.get_pixel_checked(
                    (u * p.width() as f64) as u32,
                    (v * p.height() as f64) as u32,
                )
                .is_some_and(|c| c[3] != 0)
        }
        Content::Text { .. } => inside,
        Content::Shape { width, .. } => {
            let Ok(cr) = scratch() else { return false };
            if shape_path(&cr, obj).is_err() {
                return false;
            }
            let (x, y) = (u * obj.w, v * obj.h);
            let (fill, stroke) = colors(obj);
            cr.set_line_width(width + 2. * tolerance.max(0.));
            (fill.is_some() && cr.in_fill(x, y).unwrap_or(false))
                || (stroke.is_some() && cr.in_stroke(x, y).unwrap_or(false))
        }
    }
}

fn draw(cr: &Context, obj: &Object) -> Result<(), Error> {
    let (w, h) = (obj.w, obj.h);
    if w <= 0. || h <= 0. {
        return Err(Error::InvalidSize);
    }
    cr.save()?;
    let (cx, cy) = tools::center(obj);
    cr.translate(cx, cy);
    cr.rotate(obj.angle.to_radians());
    cr.translate(-w * 0.5, -h * 0.5);
    match &obj.kind {
        Content::Pixels(p) => {
            let bitmap = cairo_surface(p)?;
            cr.rectangle(0., 0., w, h);
            cr.clip();
            cr.scale(w / p.width() as f64, h / p.height() as f64);
            cr.set_source_surface(&bitmap, 0., 0.)?;
            cr.source().set_extend(cairo::Extend::Pad);
            cr.paint()?;
        }
        Content::Text {
            text,
            font,
            size,
            bold,
            italic,
            align,
            ..
        } => {
            source(cr, obj.color);
            let layout = layout(cr, text, font, *size, *bold, *italic, w);
            layout.set_alignment(match align {
                1 => pango::Alignment::Center,
                2 => pango::Alignment::Right,
                _ => pango::Alignment::Left,
            });
            cr.rectangle(0., 0., w, h);
            cr.clip();
            cr.move_to(0., 0.);
            // SAFETY: both borrowed pointers stay valid for this synchronous call.
            unsafe { pango_cairo_show_layout(cr.to_raw_none(), layout.to_glib_none().0) };
            cr.new_path();
        }
        Content::Shape { .. } => {
            shape_path(cr, obj)?;
            let (fill, stroke) = colors(obj);
            if let Some(c) = fill {
                source(cr, c);
                cr.fill_preserve()?;
            }
            if let Some(c) = stroke {
                source(cr, c);
                cr.stroke()?;
            }
            cr.new_path();
        }
    }
    cr.restore()
}

/// Skip premultiplication entirely for unscaled bitmaps, preserving even the
/// hidden RGB of transparent PNG texels after scrolling or cropping.
fn native_pixels(obj: &Object) -> Option<&RgbaImage> {
    let Content::Pixels(p) = &obj.kind else {
        return None;
    };
    (obj.angle == 0.
        && obj.x.fract() == 0.
        && obj.y.fract() == 0.
        && obj.w == p.width() as f64
        && obj.h == p.height() as f64)
        .then_some(p)
}

fn render_objects<'a>(
    mut objects: impl Iterator<Item = &'a Object>,
    width: u32,
    height: u32,
) -> Result<RgbaImage, Error> {
    validate_dimensions(width, height)?;
    let Some(first) = objects.next() else {
        return Ok(RgbaImage::new(width, height));
    };
    let mut objects = objects.peekable();
    if objects.peek().is_none() {
        if let Some(p) = native_pixels(first) {
            if first.x == 0. && first.y == 0. && p.dimensions() == (width, height) {
                return Ok(p.clone());
            }
            let mut result = RgbaImage::new(width, height);
            image::imageops::replace(&mut result, p, first.x as i64, first.y as i64);
            return Ok(result);
        }
    }
    read_surface(draw_objects(
        std::iter::once(first).chain(objects),
        width,
        height,
    )?)
}

fn draw_objects<'a>(
    objects: impl Iterator<Item = &'a Object>,
    width: u32,
    height: u32,
) -> Result<ImageSurface, Error> {
    let mut objects = objects.peekable();
    // Use a full-size base bitmap as the initial canvas. This avoids
    // allocating a second, often very large, surface to blit onto it.
    let base = objects.peek().and_then(|o| {
        native_pixels(o).filter(|p| o.x == 0. && o.y == 0. && p.dimensions() == (width, height))
    });
    let surface = if let Some(p) = base {
        objects.next();
        cairo_surface(p)?
    } else {
        surface(width, height)?
    };
    {
        let cr = Context::new(&surface)?;
        for obj in objects {
            draw(&cr, obj)?;
        }
    }
    Ok(surface)
}

/// Render a single element in document coordinates, independent of visibility.
pub fn render_object(obj: &Object, width: u32, height: u32) -> RgbaImage {
    try_render_object(obj, width, height).unwrap_or_else(|_| RgbaImage::new(width, height))
}

pub fn try_render_object(obj: &Object, width: u32, height: u32) -> Result<RgbaImage, Error> {
    render_objects(std::iter::once(obj), width, height)
}

/// Preserve off-canvas content. Measure actual ink to include strokes,
/// arrowheads, and control points extending beyond the object's rectangle.
pub fn try_rasterize(obj: &Object) -> Result<Object, String> {
    if native_pixels(obj).is_some() {
        return Ok(obj.clone());
    }
    let recording = cairo::RecordingSurface::create(cairo::Content::ColorAlpha, None)
        .map_err(|e| e.to_string())?;
    draw(&Context::new(&recording).map_err(|e| e.to_string())?, obj).map_err(|e| e.to_string())?;
    let (x, y, w, h) = recording.ink_extents();
    let width = w.ceil().max(1.) as u32;
    let height = h.ceil().max(1.) as u32;
    if width > MAX_DIM || height > MAX_DIM || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err("The rasterized object is too large. Resize it first.".into());
    }
    let mut raster = obj.clone();
    raster.x -= x;
    raster.y -= y;
    let image =
        render_objects(std::iter::once(&raster), width, height).map_err(|e| e.to_string())?;
    raster.x = x;
    raster.y = y;
    raster.w = width as f64;
    raster.h = height as f64;
    raster.angle = 0.;
    raster.kind = Content::Pixels(Arc::new(image));
    Ok(raster)
}

pub fn rasterize(obj: &Object) -> Object {
    try_rasterize(obj).unwrap_or_else(|_| obj.clone())
}

pub fn try_render_layer(layer: &Layer, width: u32, height: u32) -> Result<RgbaImage, Error> {
    let mut image = render_objects(
        layer.objects.iter().filter(|obj| obj.visible),
        width,
        height,
    )?;
    filters::apply(&mut image, &layer.filters);
    if layer.opacity != 1. {
        for p in image.pixels_mut() {
            p[3] = (p[3] as f64 * layer.opacity).round() as u8;
        }
    }
    Ok(image)
}

pub fn render_layer(layer: &Layer, width: u32, height: u32) -> RgbaImage {
    try_render_layer(layer, width, height).unwrap_or_else(|_| RgbaImage::new(width, height))
}

fn mix_channel(src: u32, dst: u32, mode: Blend) -> u32 {
    let mul = |x: u32, y: u32| (x * y + 127) / 255;
    match mode {
        Blend::Normal => src,
        Blend::Multiply => mul(src, dst),
        Blend::Screen => 255 - mul(255 - src, 255 - dst),
        Blend::Overlay if dst < 128 => mul(2 * src, dst),
        Blend::Overlay => 255 - mul(2 * (255 - src), 255 - dst),
        Blend::Darken => src.min(dst),
        Blend::Lighten => src.max(dst),
        Blend::Difference => src.abs_diff(dst),
    }
}

/// Separable blends act only on the overlap. Accumulate source-only,
/// backdrop-only, and overlap contributions before rounding to straight RGBA.
fn composite(dst: &mut RgbaImage, src: &RgbaImage, mode: Blend) {
    for (d, s) in dst.pixels_mut().zip(src.pixels()) {
        let (sa, da) = (s[3] as u32, d[3] as u32);
        if sa == 0 {
            continue;
        }
        if da == 0 || (sa == 255 && mode == Blend::Normal) {
            *d = *s;
            continue;
        }
        let overlap = sa * da;
        let alpha = 255 * (sa + da) - overlap;
        for i in 0..3 {
            let (sc, dc) = (s[i] as u32, d[i] as u32);
            let weighted =
                sc * sa * (255 - da) + dc * da * (255 - sa) + mix_channel(sc, dc, mode) * overlap;
            d[i] = ((weighted + alpha / 2) / alpha) as u8;
        }
        d[3] = ((alpha + 127) / 255) as u8;
    }
}

fn enabled(filters: &[filters::Filter]) -> bool {
    filters.iter().any(|f| f.enabled && f.strength > 0.)
}

fn simple_layers(doc: &Document) -> bool {
    doc.layers
        .iter()
        .filter(|l| l.visible)
        .all(|l| l.opacity == 1. && l.blend == Blend::Normal && !enabled(&l.filters))
}

fn visible(doc: &Document) -> impl Iterator<Item = &Object> {
    doc.layers
        .iter()
        .filter(|l| l.visible)
        .flat_map(|l| &l.objects)
        .filter(|o| o.visible)
}

/// Unfiltered, fully opaque normal layers compose in one pass. Keep the
/// native Cairo pixels for the viewport rather than converting them to
/// straight RGBA for export and immediately converting them back.
pub fn render_surface(doc: &Document) -> Result<ImageSurface, Error> {
    if simple_layers(doc) && !enabled(&doc.filters) {
        return draw_objects(visible(doc), doc.width, doc.height);
    }
    cairo_surface(&try_render(doc)?)
}

pub fn try_render(doc: &Document) -> Result<RgbaImage, Error> {
    let (w, h) = (doc.width, doc.height);
    validate_dimensions(w, h)?;
    if simple_layers(doc) {
        let mut image = render_objects(visible(doc), w, h)?;
        filters::apply(&mut image, &doc.filters);
        return Ok(image);
    }
    let mut layers = doc.layers.iter().filter(|l| l.visible && l.opacity > 0.);
    let Some(first) = layers.next() else {
        return Ok(RgbaImage::new(w, h));
    };
    let mut image = try_render_layer(first, w, h)?;
    for layer in layers {
        let next = try_render_layer(layer, w, h)?;
        composite(&mut image, &next, layer.blend);
    }
    filters::apply(&mut image, &doc.filters);
    Ok(image)
}

pub fn render(doc: &Document) -> RgbaImage {
    try_render(doc).unwrap_or_else(|_| RgbaImage::new(doc.width, doc.height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filters::{Filter, Kind};
    use image::Rgba;

    fn shape(shape: Shape) -> Object {
        Object::new(
            "Mark",
            Content::Shape {
                shape,
                fill: Some([0, 255, 0, 255]),
                stroke: Some([255, 0, 0, 255]),
                width: 3.,
                radius: 5.,
                points: vec![],
            },
            20.,
            24.,
            32.,
            20.,
        )
    }

    #[test]
    fn viewport_and_export_agree_with_and_without_filters() {
        let mut doc = Document::from_image(RgbaImage::from_pixel(80, 80, Rgba([34, 65, 100, 255])));
        let mut annotations = Layer::new("Annotations");
        annotations.objects.push(shape(Shape::Star));
        doc.layers.push(annotations);
        let view = |d: &Document| read_surface(render_surface(d).unwrap()).unwrap();
        assert_eq!(view(&doc), try_render(&doc).unwrap());
        doc.layers[0].filters.push(Filter::new(Kind::Levels));
        doc.filters.push(Filter::new(Kind::GaussianBlur));
        assert_eq!(view(&doc), try_render(&doc).unwrap());
        doc.width = MAX_DIM + 1;
        assert!(try_render(&doc).is_err());
        assert!(render_surface(&doc).is_err());
    }

    #[test]
    fn layers_then_global_without_mutating_objects() {
        let mut doc = Document::from_image(RgbaImage::from_pixel(64, 64, Rgba([255, 0, 0, 255])));
        doc.layers[0].filters.push(Filter::new(Kind::BlackWhite));
        let mut labels = Layer::new("Labels");
        labels.objects.push(shape(Shape::Rectangle));
        doc.layers.push(labels);
        let source = doc.clone();
        let img = try_render(&doc).unwrap();
        assert_eq!(img[(0, 0)].0, [54, 54, 54, 255]);
        assert_eq!(img[(30, 30)].0, [0, 255, 0, 255]);
        assert_eq!(source, doc);
        doc.filters.push(Filter::new(Kind::Invert));
        let img = try_render(&doc).unwrap();
        assert_eq!(img[(30, 30)].0, [255, 0, 255, 255]);
        doc.layers[1].visible = false;
        assert_eq!(try_render(&doc).unwrap()[(30, 30)].0, [201, 201, 201, 255]);
        doc.layers[1].visible = true;
        doc.layers[1].objects[0].visible = false;
        assert_eq!(try_render(&doc).unwrap()[(30, 30)].0, [201, 201, 201, 255]);
    }

    #[test]
    fn layer_opacity_follows_overlapping_objects() {
        let mut layer = Layer::new("Test");
        layer.opacity = 0.5;
        layer.objects = vec![shape(Shape::Rectangle), shape(Shape::Ellipse)];
        assert_eq!(render_layer(&layer, 64, 64)[(32, 32)].0, [0, 255, 0, 128]);
        let mut doc = Document::from_image(RgbaImage::from_pixel(64, 64, Rgba([255, 0, 0, 255])));
        layer.blend = Blend::Multiply;
        doc.layers.push(layer);
        assert_eq!(try_render(&doc).unwrap()[(32, 32)].0, [127, 0, 0, 255]);
        doc.layers[1].blend = Blend::Screen;
        assert_eq!(try_render(&doc).unwrap()[(32, 32)].0, [255, 128, 0, 255]);
    }

    #[test]
    fn untransformed_rgba_roundtrips_exactly() {
        let pixels =
            RgbaImage::from_raw(3, 1, vec![130, 9, 73, 0, 21, 66, 201, 1, 0, 255, 10, 255])
                .unwrap();
        let object = Object::pixels(pixels.clone());
        assert_eq!(render_object(&object, 3, 1), pixels);
        assert!(!hit_test(&object, 0.5, 0.5, 0.));
        assert!(hit_test(&object, 2.5, 0.5, 0.));
        let mut object = object;
        object.x = -1.;
        assert_eq!(render_object(&object, 2, 1)[(0, 0)].0, [21, 66, 201, 1]);
    }

    #[test]
    fn rotated_hit_test_and_rasterized_ink() {
        let mut mark = shape(Shape::Ellipse);
        mark.angle = 90.;
        assert!(hit_test(&mark, 36., 20., 0.));
        assert!(!hit_test(&mark, 21., 24., 0.));
        let mut arrow = shape(Shape::Arrow);
        arrow.angle = 45.;
        let (x, y) = tools::world(&arrow, (1., 1.));
        assert!(hit_test(&arrow, x, y, 0.1));
        for kind in [
            Shape::Rectangle,
            Shape::Ellipse,
            Shape::Triangle,
            Shape::Polygon,
            Shape::Star,
            Shape::Arrow,
            Shape::Line,
            Shape::Curve,
        ] {
            let mut obj = shape(kind);
            obj.angle = 30.;
            let projected = render_object(&obj, 80, 80);
            assert!(projected.pixels().any(|p| p[3] != 0), "{kind:?}");
            let result = try_rasterize(&obj).unwrap();
            assert_eq!(0., result.angle);
            assert!(matches!(&result.kind, Content::Pixels(_)));
            let flattened = render_object(&result, 80, 80);
            // Integer translations can change antialiasing by a few coverage units.
            let error: u32 = projected
                .pixels()
                .zip(flattened.pixels())
                .map(|(a, b)| u32::from(a[3].abs_diff(b[3])))
                .sum();
            assert!(error < 256, "{kind:?} coverage mismatch: {error}");
        }
    }

    #[test]
    fn pango_multilingual_text_wraps_headlessly() {
        let text = "Hello, Кансо! Καλημέρα";
        let (w, h) = text_size(text, "Sans", 20., true, false);
        let (_, h2) = wrapped_text_size(text, "Sans", 20., true, false, w * 0.55);
        assert!(w > 40. && h > 0. && h2 > h);
        let obj = Object::new(
            "Greeting",
            Content::Text {
                text: text.to_string(),
                font: "Sans".into(),
                size: 20.,
                bold: true,
                italic: false,
                align: 0,
                wrap: None,
            },
            0.,
            0.,
            w,
            h,
        );
        let raster = try_rasterize(&obj).unwrap();
        let Content::Pixels(image) = raster.kind else {
            unreachable!()
        };
        assert!(image.pixels().any(|p| p[3] > 0));
    }
}
