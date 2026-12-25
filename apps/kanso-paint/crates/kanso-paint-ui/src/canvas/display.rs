use super::*;
use cairo::{Context, Error};
use std::f64::consts::{PI, TAU};

fn checker(cr: &Context) -> Result<(), Error> {
    let tile = cairo::ImageSurface::create(cairo::Format::Rgb24, 20, 20)?;
    let brush = Context::new(&tile)?;
    brush.set_source_rgb(0.89, 0.89, 0.89);
    brush.paint()?;
    brush.set_source_rgb(0.76, 0.76, 0.76);
    brush.rectangle(0., 0., 10., 10.);
    brush.rectangle(10., 10., 10., 10.);
    brush.fill()?;
    let pattern = cairo::SurfacePattern::create(&tile);
    pattern.set_extend(cairo::Extend::Repeat);
    cr.set_source(pattern)?;
    cr.paint()
}

fn edge(cr: &Context, dashed: bool) -> Result<(), Error> {
    cr.set_source_rgba(0., 0., 0., 0.8);
    cr.set_line_width(if dashed { 1.5 } else { 2.5 });
    cr.stroke_preserve()?;
    if dashed {
        cr.set_dash(&[4., 4.], 0.)
    }
    cr.set_source_rgb(1., 1., 1.);
    cr.set_line_width(if dashed { 1.5 } else { 1. });
    cr.stroke()?;
    cr.set_dash(&[], 0.);
    Ok(())
}

fn line(cr: &Context, a: Point, b: Point) {
    cr.move_to(a.0, a.1);
    cr.line_to(b.0, b.1)
}
fn circle(cr: &Context, p: Point, r: f64) {
    cr.new_sub_path();
    cr.arc(p.0, p.1, r, 0., TAU)
}
fn grip(cr: &Context, p: Point, square: bool) -> Result<(), Error> {
    if square {
        cr.rectangle(p.0 - 4., p.1 - 4., 8., 8.)
    } else {
        circle(cr, p, 4.)
    }
    cr.set_source_rgb(1., 1., 1.);
    cr.fill_preserve()?;
    cr.set_source_rgba(0., 0., 0., 0.85);
    cr.set_line_width(1.3);
    cr.stroke()
}

fn outline(cr: &Context, o: &Object, f: Frame) {
    let points = tools::corners(o).map(|p| f.screen(p));
    for (a, b) in points.into_iter().zip(points.into_iter().cycle().skip(1)) {
        line(cr, a, b)
    }
}

fn transform(cr: &Context, s: &State, f: Frame) -> Result<(), Error> {
    let Some(frame) = tools::selection_frame(s) else {
        return Ok(());
    };
    let o = &*frame;
    if s.selection.is_none() && s.selected.len() > 1 {
        for &idx in &s.selected {
            let item = &s.layer().objects[idx];
            if item.visible {
                outline(cr, item, f)
            }
        }
        edge(cr, true)?;
    }
    outline(cr, o, f);
    let handles = tools::handles(o, f.scale);
    for (handle, p) in &handles {
        let src = match handle {
            Handle::Rotate => tools::world(o, (0.5, 0.)),
            Handle::Control(i) => {
                let Content::Shape { points, .. } = &o.kind else {
                    continue;
                };
                tools::world(o, points[if *i == 1 { 0 } else { 3 }])
            }
            _ => continue,
        };
        line(cr, f.screen(src), f.screen(*p))
    }
    edge(cr, false)?;
    for (h, p) in handles {
        grip(
            cr,
            f.screen(p),
            matches!(h, Handle::Corner(_) | Handle::Edge(_)),
        )?
    }
    Ok(())
}

fn preview(cr: &Context, d: &Draft, f: Frame, w: f64, h: f64) -> Result<(), Error> {
    let start = f.screen(d.start);
    let end = f.screen(d.at);
    let (x, y) = (start.0.min(end.0), start.1.min(end.1));
    let (dx, dy) = ((start.0 - end.0).abs(), (start.1 - end.1).abs());
    match &d.op {
        Operation::Gradient => {
            line(cr, start, end);
            edge(cr, false)?;
            grip(cr, start, false)?;
            grip(cr, end, false)?
        }
        Operation::Select { path, .. } if d.opts.region == 2 => {
            cr.move_to(start.0, start.1);
            for &point in path {
                let (x, y) = f.screen(point);
                cr.line_to(x, y)
            }
            cr.close_path();
            edge(cr, true)?
        }
        Operation::Select { .. } if d.opts.region == 1 => {
            cr.save()?;
            cr.translate(x + dx / 2., y + dy / 2.);
            cr.scale((dx / 2.).max(0.5), (dy / 2.).max(0.5));
            circle(cr, (0., 0.), 1.);
            cr.restore()?;
            edge(cr, true)?
        }
        Operation::Select { .. } | Operation::Text | Operation::Marquee => {
            cr.rectangle(x, y, dx, dy);
            edge(cr, true)?
        }
        Operation::Transform { .. } => {
            if let Some(v) = d.guides[0] {
                let x = f.screen((v, 0.)).0;
                line(cr, (x, 0.), (x, h))
            }
            if let Some(v) = d.guides[1] {
                let y = f.screen((0., v)).1;
                line(cr, (0., y), (w, y))
            }
            edge(cr, true)?
        }
        _ => {}
    }
    Ok(())
}

fn background(cr: &Context, a: &App, width: f64, height: f64) -> Result<(), Error> {
    let ctx = a.canvas.style_context();
    let shade = ctx.lookup_color("kanso_bg").map(|c| c.red()).unwrap_or(0.1);
    let gray = if shade < 0.5 { 0.145 } else { 0.85 };
    cr.set_source_rgb(gray, gray, gray);
    for (x, y, angle) in [
        (width - 12., 12., -0.5),
        (width - 12., height - 12., 0.),
        (12., height - 12., 0.5),
        (12., 12., 1.),
    ] {
        cr.arc(x, y, 12., angle * PI, (angle + 0.5) * PI);
    }
    cr.close_path();
    cr.clip();
    cr.paint()
}

fn canvas(
    cr: &Context,
    f: Frame,
    s: &State,
    cache: &mut Option<cairo::ImageSurface>,
    compare: Option<bool>,
) -> Result<(), Error> {
    if cache.is_none() {
        let mut doc = s.doc.clone();
        match compare {
            Some(true) => doc.filters.clear(),
            Some(false) => doc.layers[s.layer].filters.clear(),
            None => {}
        }
        *cache = Some(render_surface(&doc)?);
    }
    let (w, h) = (s.doc.width as f64 * f.scale, s.doc.height as f64 * f.scale);
    cr.save()?;
    cr.set_source_rgba(0., 0., 0., 0.09);
    for r in 1..=5 {
        let r = r as f64;
        cr.rectangle(f.x - r, f.y + 1. - r, w + r * 2., h + r * 2.);
        cr.fill()?;
    }
    cr.rectangle(f.x, f.y, w, h);
    cr.clip();
    checker(cr)?;
    cr.translate(f.x, f.y);
    cr.scale(f.scale, f.scale);
    cr.set_source_surface(cache.as_ref().unwrap(), 0., 0.)?;
    cr.source().set_filter(if f.scale >= 1. {
        cairo::Filter::Nearest
    } else {
        cairo::Filter::Good
    });
    cr.source().set_extend(cairo::Extend::Pad);
    cr.paint()?;
    cr.restore()
}

// Position the sampler away from the pointer and keep the target texel
// centered even at fractional zoom. Padding outside the image stays clear.
fn loupe(
    cr: &Context,
    source: &cairo::ImageSurface,
    f: Frame,
    p: Point,
    viewport: Point,
) -> Result<(), Error> {
    let (x, y) = f.image(p);
    if x < 0. || y < 0. || x >= source.width() as f64 || y >= source.height() as f64 {
        return Ok(());
    }
    let left = (p.0 + if p.0 + 102. <= viewport.0 { 20. } else { -102. }).round();
    let top = (p.1 + if p.1 + 102. <= viewport.1 { 20. } else { -102. }).round();
    cr.save()?;
    cr.rectangle(left, top, 81., 81.);
    cr.clip();
    checker(cr)?;
    cr.translate(left, top);
    cr.scale(9., 9.);
    cr.set_source_surface(source, 4. - x.floor(), 4. - y.floor())?;
    cr.source().set_filter(cairo::Filter::Nearest);
    cr.paint()?;
    cr.restore()?;
    cr.rectangle(left, top, 81., 81.);
    cr.rectangle(left + 36., top + 36., 9., 9.);
    edge(cr, false)
}

pub(super) fn draw(a: &Rc<App>, cr: &Context) -> Result<(), Error> {
    let f = frame(a);
    let o = a.options.borrow();
    let view = &mut *a.view.borrow_mut();
    let state = a.state.borrow();
    let (width, height) = size(a);
    let s = view
        .drag
        .as_ref()
        .filter(|d| d.changed)
        .map_or(&*state, |d| &d.s);
    background(cr, a, width, height)?;
    // Render at most one gradient preview per frame regardless of pointer rate.
    if let Some(d) = view
        .drag
        .as_ref()
        .filter(|d| matches!(d.op, Operation::Gradient) && d.changed && view.cache.is_none())
    {
        let mut work = d.s.clone();
        if tools::begin_paint(&mut work, false) {
            tools::gradient(
                &mut work,
                d.start,
                d.at,
                [d.opts.color, d.opts.secondary],
                d.opts.radial,
            );
            canvas(cr, f, &work, &mut view.cache, view.compare)?;
        }
    } else {
        canvas(cr, f, s, &mut view.cache, view.compare)?;
    }
    if let Some(sel) = s.selection.as_ref() {
        if view
            .outline
            .as_ref()
            .is_none_or(|(prev, _)| prev.storage() != sel.storage())
        {
            let mut segments = Vec::new();
            sel.outline(|from, to| {
                if segments.len() < 100_000 {
                    segments.push((from, to))
                }
            });
            view.outline = Some((sel.clone(), segments));
        }
        if let Some((_, lines)) = &view.outline {
            for &(from, to) in lines {
                line(cr, f.screen(from), f.screen(to))
            }
            edge(cr, true)?;
        }
        if o.tool == Tool::Crop {
            if let Some((x, y, w, h)) = sel.bounds() {
                let (x, y) = f.screen((x as f64, y as f64));
                cr.save()?;
                cr.set_fill_rule(cairo::FillRule::EvenOdd);
                cr.rectangle(0., 0., width, height);
                cr.rectangle(x, y, w as f64 * f.scale, h as f64 * f.scale);
                cr.set_source_rgba(0., 0., 0., 0.42);
                cr.fill()?;
                cr.restore()?;
            }
        }
    }
    if o.tool == Tool::Move || (o.tool == Tool::Select && s.selection.is_some()) {
        transform(cr, s, f)?
    }
    if let Some(d) = &view.drag {
        preview(cr, d, f, width, height)?
    }
    if let Some(p) = view
        .pointer
        .filter(|_| !view.space && view.panning.is_none())
    {
        if matches!(
            o.tool,
            Tool::Brush | Tool::Eraser | Tool::Pencil | Tool::Clone
        ) {
            circle(cr, p, (o.size * f.scale / 2.).max(1.5));
            edge(cr, false)?;
        }
        if o.tool == Tool::Picker {
            if !o.merged && view.sample_layer.is_none() {
                view.sample_layer = Some(cairo_surface(&tools::sample(s, false))?);
            }
            let source = if o.merged {
                &view.cache
            } else {
                &view.sample_layer
            };
            if let Some(surface) = source {
                loupe(cr, surface, f, p, (width, height))?
            }
        }
        if o.tool == Tool::Clone {
            let src = if let Some((dx, dy)) = view.clone_offset {
                Some((p.0 + dx * f.scale, p.1 + dy * f.scale))
            } else {
                view.clone_source.as_ref().map(|(src, _)| f.screen(*src))
            };
            if let Some((x, y)) = src {
                line(cr, (x - 7., y), (x + 7., y));
                line(cr, (x, y - 7.), (x, y + 7.));
                edge(cr, false)?;
            }
        }
    }
    Ok(())
}
