//! Document-space editing primitives independent of GTK and the display.
use crate::{Content, Object, Shape, State};

mod paint;
mod selection;
pub use paint::*;
pub use selection::*;

pub type Point = (f64, f64);

/// Positions in the document use half-open pixel edges. Angles are clockwise
/// in degrees around the center of the object's unrotated bounding box.
pub fn center(obj: &Object) -> Point {
    (obj.x + obj.w * 0.5, obj.y + obj.h * 0.5)
}

pub fn rotate(p: Point, center: Point, degrees: f64) -> Point {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (x, y) = (p.0 - center.0, p.1 - center.1);
    (center.0 + x * cos - y * sin, center.1 + y * cos + x * sin)
}

pub fn local(obj: &Object, p: Point) -> Point {
    let (x, y) = rotate(p, center(obj), -obj.angle);
    ((x - obj.x) / obj.w, (y - obj.y) / obj.h)
}

pub fn world(obj: &Object, p: Point) -> Point {
    rotate(
        (obj.x + p.0 * obj.w, obj.y + p.1 * obj.h),
        center(obj),
        obj.angle,
    )
}

pub fn corners(obj: &Object) -> [Point; 4] {
    [(0., 0.), (1., 0.), (1., 1.), (0., 1.)].map(|p| world(obj, p))
}

pub fn distance(a: Point, b: Point) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// Resize around the fixed opposite corner, including when the object is
/// already rotated. Proportional scaling projects onto the original diagonal.
pub fn resize(obj: &mut Object, original: &Object, corner: usize, p: Point, proportional: bool) {
    let anchor = corners(original)[(corner + 2) % 4];
    let local = rotate(p, anchor, -original.angle);
    let sx = if matches!(corner, 0 | 3) { -1. } else { 1. };
    let sy = if corner < 2 { -1. } else { 1. };
    let (w, h) = (sx * (local.0 - anchor.0), sy * (local.1 - anchor.1));
    if proportional {
        let scale =
            (w * original.w + h * original.h) / (original.w * original.w + original.h * original.h);
        obj.w = (original.w * scale).max(1.);
        obj.h = (original.h * scale).max(1.);
    } else {
        obj.w = w.max(1.);
        obj.h = h.max(1.);
    }
    let c = rotate(
        (anchor.0 + sx * obj.w * 0.5, anchor.1 + sy * obj.h * 0.5),
        anchor,
        original.angle,
    );
    obj.x = c.0 - obj.w * 0.5;
    obj.y = c.1 - obj.h * 0.5;
}

/// Align the moving edges or midpoint to the nearest static edge or midpoint.
pub fn snap(s: &State, delta: Point, tolerance: f64) -> (Point, [Option<f64>; 2]) {
    let mut guides = [None, None];
    let mut shift = [delta.0, delta.1];
    for axis in 0..2 {
        let mut targets = vec![0., [s.doc.width, s.doc.height][axis] as f64];
        targets.push(targets[1] * 0.5);
        let mut moving = vec![];
        for (li, l) in s.doc.layers.iter().enumerate().filter(|(_, l)| l.visible) {
            for (i, o) in l.objects.iter().enumerate().filter(|(_, o)| o.visible) {
                let values = corners(o).map(|(x, y)| [x, y][axis]);
                let min = values.into_iter().fold(f64::INFINITY, f64::min);
                let max = values.into_iter().fold(f64::NEG_INFINITY, f64::max);
                if li == s.layer && s.selected.contains(&i) && !o.locked {
                    moving.extend([min, (min + max) * 0.5, max]);
                } else {
                    targets.extend([min, (min + max) * 0.5, max]);
                }
            }
        }
        targets.sort_by(f64::total_cmp);
        let mut fix = tolerance;
        for pos in moving {
            let at = pos + shift[axis];
            let right = targets.partition_point(|t| *t < at);
            for &target in &targets[right.saturating_sub(1)..(right + 1).min(targets.len())] {
                if (target - at).abs() < fix.abs() {
                    fix = target - at;
                    guides[axis] = Some(target)
                }
            }
        }
        if guides[axis].is_some() {
            shift[axis] += fix
        }
    }
    ((shift[0], shift[1]), guides)
}

pub fn nudge(s: &mut State, dx: f64, dy: f64) -> bool {
    if !s.editable() || (dx == 0. && dy == 0.) {
        return false;
    }
    let mut changed = false;
    let selected = &s.selected;
    for (i, obj) in s.doc.layers[s.layer].objects.iter_mut().enumerate() {
        if (selected.is_empty() || selected.contains(&i)) && !obj.locked && obj.visible {
            obj.x += dx;
            obj.y += dy;
            changed = true;
        }
    }
    changed
}

/// Cropping changes the document frame only, never the underlying elements.
pub fn crop(s: &mut State, x: u32, y: u32, w: u32, h: u32) -> bool {
    if w == 0
        || h == 0
        || w > s.doc.width
        || h > s.doc.height
        || x > s.doc.width - w
        || y > s.doc.height - h
        || (w, h) == (s.doc.width, s.doc.height)
    {
        return false;
    }
    for obj in s.doc.layers.iter_mut().flat_map(|l| &mut l.objects) {
        obj.x -= x as f64;
        obj.y -= y as f64;
    }
    s.doc.width = w;
    s.doc.height = h;
    s.selection = None;
    true
}

/// Arrow direction and Bézier endpoints are retained for all drag directions.
pub fn geometry(obj: &mut Object, start: Point, end: Point, constrain: bool) {
    let Content::Shape { shape, points, .. } = &mut obj.kind else {
        return;
    };
    let line = matches!(shape, Shape::Arrow | Shape::Line | Shape::Curve);
    let (mut dx, mut dy) = (end.0 - start.0, end.1 - start.1);
    if constrain {
        if line {
            let step = std::f64::consts::PI / 12.;
            let (sin, cos) = ((dy.atan2(dx) / step).round() * step).sin_cos();
            let len = dx.hypot(dy);
            (dx, dy) = (len * cos, len * sin);
        } else {
            let size = dx.abs().max(dy.abs());
            (dx, dy) = (size.copysign(dx), size.copysign(dy));
        }
    }
    obj.w = dx.abs().max(1.);
    obj.h = dy.abs().max(1.);
    obj.x = start.0 + dx.min(0.);
    obj.y = start.1 + dy.min(0.);
    if line {
        let a = ((start.0 - obj.x) / obj.w, (start.1 - obj.y) / obj.h);
        let b = (a.0 + dx / obj.w, a.1 + dy / obj.h);
        *points = if *shape == Shape::Curve {
            let mid = ((a.0 + b.0) / 2., (a.1 + b.1) / 2.);
            // Guarantee usable vertical control space on horizontal curves.
            obj.h = obj.h.max((obj.w * 0.25).max(12.));
            let a = (a.0, (start.1 - obj.y) / obj.h);
            let b = (b.0, (start.1 + dy - obj.y) / obj.h);
            vec![
                a,
                (mid.0 * 0.66 + a.0 * 0.34, 0.),
                (mid.0 * 0.66 + b.0 * 0.34, 1.),
                b,
            ]
        } else {
            vec![a, b]
        };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Corner(usize),
    Edge(usize),
    Rotate,
    Control(usize),
    Radius,
}

const MIDPOINTS: [Point; 4] = [(0.5, 0.), (1., 0.5), (0.5, 1.), (0., 0.5)];

pub fn handles(obj: &Object, scale: f64) -> Vec<(Handle, Point)> {
    let mut result: Vec<_> = corners(obj)
        .into_iter()
        .enumerate()
        .map(|(i, p)| (Handle::Corner(i), p))
        .collect();
    for (i, point) in MIDPOINTS.into_iter().enumerate() {
        result.push((Handle::Edge(i), world(obj, point)));
    }
    result.push((Handle::Rotate, world(obj, (0.5, -24. / (obj.h * scale)))));
    if let Content::Shape {
        shape,
        points,
        radius,
        ..
    } = &obj.kind
    {
        if *shape == Shape::Curve && points.len() == 4 {
            for (i, &point) in points.iter().enumerate().take(3).skip(1) {
                result.push((Handle::Control(i), world(obj, point)));
            }
        }
        if *shape == Shape::Rectangle && obj.w.min(obj.h) * scale > 28. {
            let pad = (radius.min(obj.w.min(obj.h) * 0.5) * scale).max(12.) / scale;
            result.push((Handle::Radius, world(obj, (pad / obj.w, pad / obj.h))));
        }
    }
    result
}

pub fn adjust(obj: &mut Object, original: &Object, handle: Handle, p: Point, shift: bool) {
    match handle {
        Handle::Corner(i) => resize(obj, original, i, p, shift),
        Handle::Edge(i) => {
            let (x, y) = local(original, p);
            let (mx, my) = MIDPOINTS[i];
            let (ax, ay) = MIDPOINTS[(i + 2) % 4];
            let w = if mx == ax {
                original.w
            } else {
                ((x - ax) * (mx - ax) * original.w).max(1.)
            };
            let h = if my == ay {
                original.h
            } else {
                ((y - ay) * (my - ay) * original.h).max(1.)
            };
            let anchor = world(original, (ax, ay));
            obj.w = w;
            obj.h = h;
            let moved = world(obj, (ax, ay));
            obj.x += anchor.0 - moved.0;
            obj.y += anchor.1 - moved.1;
        }
        Handle::Rotate => {
            let c = center(original);
            let angle = (p.0 - c.0).atan2(c.1 - p.1).to_degrees();
            obj.angle = if shift {
                (angle / 15.).round() * 15.
            } else {
                angle
            }
        }
        Handle::Control(i) => {
            if let Content::Shape { points, .. } = &mut obj.kind {
                if let Some(point) = points.get_mut(i) {
                    *point = local(original, p)
                }
            }
        }
        Handle::Radius => {
            if let Content::Shape { radius, .. } = &mut obj.kind {
                *radius = (local(original, p).0 * obj.w).clamp(0., obj.w.min(obj.h) * 0.5);
            }
        }
    }
}

/// Scan top to bottom and skip layers invisible to direct manipulation.
pub fn hit(s: &State, p: Point, tolerance: f64) -> Option<(usize, usize)> {
    for (li, l) in s.doc.layers.iter().enumerate().rev() {
        if !l.visible || l.locked || l.opacity == 0. {
            continue;
        }
        if let Some(i) = l
            .objects
            .iter()
            .rposition(|o| o.visible && !o.locked && crate::hit_test(o, p.0, p.1, tolerance))
        {
            return Some((li, i));
        }
    }
    None
}

pub fn marquee(s: &mut State, a: Point, b: Point, extend: bool) {
    if !s.editable() {
        return;
    }
    let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
    let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
    if !extend {
        s.selected.clear()
    }
    for (idx, o) in s.doc.layers[s.layer].objects.iter().enumerate() {
        if o.visible
            && !o.locked
            && !s.selected.contains(&idx)
            && corners(o)
                .into_iter()
                .all(|(x, y)| x >= x0 && x <= x1 && y >= y0 && y <= y1)
        {
            s.selected.push(idx)
        }
    }
    s.expand_groups();
}

pub fn object_bounds<'a>(objects: impl IntoIterator<Item = &'a Object>) -> (f64, f64, f64, f64) {
    let mut left = f64::INFINITY;
    let mut top = f64::INFINITY;
    let mut right = f64::NEG_INFINITY;
    let mut bottom = f64::NEG_INFINITY;
    for o in objects {
        for (x, y) in corners(o) {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x);
            bottom = bottom.max(y)
        }
    }
    (left, top, right, bottom)
}

/// The frame of a multiple selection is computed from rotated corners. Dragging
/// its handles edits the children, without introducing an object or flattening.
pub fn selection_frame(s: &State) -> Option<std::borrow::Cow<'_, Object>> {
    use std::borrow::Cow;
    if let Some(mask) = &s.selection {
        let (x, y, w, h) = mask.bounds()?;
        return Some(Cow::Owned(Object::new(
            "Selection",
            Content::Pixels(Default::default()),
            x.into(),
            y.into(),
            w.into(),
            h.into(),
        )));
    }
    if !s.target_unlocked() || s.selected.is_empty() {
        return None;
    }
    if s.selected.len() == 1 {
        return s.object().filter(|o| o.visible).map(Cow::Borrowed);
    }
    let (left, top, right, bottom) = object_bounds(
        s.selected
            .iter()
            .map(|&i| &s.layer().objects[i])
            .filter(|o| o.visible),
    );
    (left < right && top < bottom).then(|| {
        Cow::Owned(Object::new(
            "Selection",
            Content::Pixels(Default::default()),
            left,
            top,
            right - left,
            bottom - top,
        ))
    })
}

fn resize_type(obj: &mut Object, original: &Object) {
    if let (Content::Text { size, .. }, Content::Text { size: before, .. }) =
        (&mut obj.kind, &original.kind)
    {
        *size = (before * obj.h / original.h).clamp(0.01, 16384.);
    }
}

pub fn adjust_selection(s: &mut State, original: &State, h: Handle, p: Point, shift: bool) {
    let Some(frame) = selection_frame(original) else {
        return;
    };
    if original.selected.len() == 1 {
        if let Some(obj) = s.object_mut() {
            adjust(obj, &frame, h, p, shift);
            if matches!(h, Handle::Corner(_) | Handle::Edge(_)) {
                resize_type(obj, &frame)
            }
        }
        return;
    }
    let mut target = frame.clone().into_owned();
    adjust(&mut target, &frame, h, p, shift);
    let (sx, sy) = (target.w / frame.w, target.h / frame.h);
    for &idx in &original.selected {
        let obj = &mut s.layer_mut().objects[idx];
        if !obj.visible {
            continue;
        }
        let before = &original.layer().objects[idx];
        let pos = world(&target, local(&frame, center(before)));
        obj.w = before.w * sx;
        obj.h = before.h * sy;
        obj.x = pos.0 - obj.w / 2.;
        obj.y = pos.1 - obj.h / 2.;
        obj.angle = before.angle + target.angle;
        resize_type(obj, before)
    }
}

#[cfg(test)]
mod tests;
