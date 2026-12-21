//! Raster edits run in the source image's coordinate system. A transformed
//! bitmap stays transformed, and painting after a crop preserves hidden pixels.
use super::{distance, local, world, Point, Selection};
use crate::{render, render_layer, Color, Content, Object, State};
use image::{Pixel, Rgba, RgbaImage};
use std::sync::Arc;

pub fn sample(s: &State, merged: bool) -> RgbaImage {
    if merged {
        render(&s.doc)
    } else {
        render_layer(s.layer(), s.doc.width, s.doc.height)
    }
}

pub fn copy_pixels(s: &State, merged: bool) -> Option<RgbaImage> {
    let (w, h) = (s.doc.width, s.doc.height);
    let mut img = if merged || s.selected.is_empty() {
        sample(s, merged)
    } else {
        let mut layer = s.layer().clone();
        layer.objects = layer
            .objects
            .into_iter()
            .enumerate()
            .filter_map(|(i, o)| s.selected.contains(&i).then_some(o))
            .collect();
        render_layer(&layer, w, h)
    };
    if let Some(sel) = &s.selection {
        let (x, y, w, h) = sel.bounds()?;
        img = image::imageops::crop_imm(&img, x, y, w, h).to_image();
        for (dx, dy, p) in img.enumerate_pixels_mut() {
            if !sel.contains(x + dx, y + dy) {
                *p = Rgba([0; 4])
            }
        }
    }
    Some(img)
}

fn pixel_idx(s: &State) -> Option<usize> {
    let i = s
        .selected
        .last()
        .copied()
        .or_else(|| s.layer().objects.len().checked_sub(1))?;
    let obj = s.layer().objects.get(i)?;
    (s.editable() && obj.visible && !obj.locked && matches!(obj.kind, Content::Pixels(_)))
        .then_some(i)
}

/// Start a stroke above the target object without rasterizing text or shapes.
pub fn begin_paint(s: &mut State, erase: bool) -> bool {
    if !s.editable() {
        return false;
    }
    let i = if let Some(i) = pixel_idx(s) {
        i
    } else {
        if erase {
            return false;
        }
        let i = s.selected.last().map_or(s.layer().objects.len(), |i| i + 1);
        let mut obj = Object::pixels(RgbaImage::new(s.doc.width, s.doc.height));
        obj.name = "Paint".to_owned();
        s.layer_mut().objects.insert(i, obj);
        i
    };
    s.selected = vec![i];
    true
}

fn edit(
    s: &mut State,
    from: Point,
    to: Point,
    mut update: impl FnMut(Point, &mut Rgba<u8>),
) -> bool {
    let Some(i) = pixel_idx(s) else { return false };
    let (width, height) = (s.doc.width as f64, s.doc.height as f64);
    let sel = &s.selection;
    let obj = &mut s.doc.layers[s.layer].objects[i];
    let Content::Pixels(data) = &obj.kind else {
        return false;
    };
    let (w, h) = data.dimensions();
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
    for corner in [from, (from.0, to.1), to, (to.0, from.1)] {
        let (x, y) = local(obj, corner);
        let (x, y) = (x * w as f64, y * h as f64);
        left = left.min(x.floor() as u32);
        top = top.min(y.floor() as u32);
        right = right.max(x.ceil() as u32);
        bottom = bottom.max(y.ceil() as u32);
    }
    let origin = world(obj, (0.5 / w as f64, 0.5 / h as f64));
    let (sin, cos) = obj.angle.to_radians().sin_cos();
    let (sx, sy) = (obj.w / w as f64, obj.h / h as f64);
    let Content::Pixels(data) = &mut obj.kind else {
        return false;
    };
    let img = Arc::make_mut(data);
    let mut changed = false;
    for y in top..bottom.min(h) {
        let row = (
            origin.0 - sin * y as f64 * sy,
            origin.1 + cos * y as f64 * sy,
        );
        for x in left..right.min(w) {
            let p = (row.0 + cos * x as f64 * sx, row.1 + sin * x as f64 * sx);
            if p.0 < 0.
                || p.1 < 0.
                || p.0 >= width
                || p.1 >= height
                || sel
                    .as_ref()
                    .is_some_and(|m| !m.contains(p.0 as u32, p.1 as u32))
            {
                continue;
            }
            let dest = img.get_pixel_mut(x, y);
            let before = *dest;
            update(p, dest);
            changed |= *dest != before;
        }
    }
    changed
}

fn edit_canvas(s: &mut State, f: impl FnMut(Point, &mut Rgba<u8>)) -> bool {
    edit(s, (0., 0.), (s.doc.width as f64, s.doc.height as f64), f)
}

pub fn clear_pixels(s: &mut State) -> bool {
    s.selection.is_some() && edit_canvas(s, |_, dst| *dst = Rgba([0; 4]))
}

/// Lift selected pixels to their own editable element for Move. Keep all
/// untouched source pixels (including any outside the document) in place.
pub fn lift(s: &mut State, copy: bool) -> bool {
    let Some(i) = pixel_idx(s) else { return false };
    let Some((x, y, w, h)) = s.selection.as_ref().and_then(Selection::bounds) else {
        return false;
    };
    let mut img = RgbaImage::new(w, h);
    let mut found = false;
    edit_canvas(s, |(dx, dy), p| {
        if p[3] != 0 {
            img.put_pixel(dx as u32 - x, dy as u32 - y, *p);
            found = true;
            if !copy {
                *p = Rgba([0; 4])
            }
        }
    });
    if !found {
        return false;
    }
    let mut obj = Object::pixels(img);
    obj.x = x as f64;
    obj.y = y as f64;
    obj.name = "Selection".to_owned();
    s.layer_mut().objects.insert(i + 1, obj);
    s.selected = vec![i + 1];
    s.selection = None;
    true
}

pub fn fill(s: &mut State, region: &Selection, color: Color) -> bool {
    edit_canvas(s, |(x, y), dst| {
        if region.contains(x as u32, y as u32) {
            dst.blend(&Rgba(color))
        }
    })
}

pub fn gradient(s: &mut State, a: Point, b: Point, pair: [Color; 2], radial: bool) -> bool {
    let len = distance(a, b);
    if len < 0.5 {
        return false;
    }
    edit_canvas(s, |p, dst| {
        let t = if radial {
            distance(a, p) / len
        } else {
            ((p.0 - a.0) * (b.0 - a.0) + (p.1 - a.1) * (b.1 - a.1)) / (len * len)
        }
        .clamp(0., 1.);
        let color = std::array::from_fn(|i| {
            (pair[0][i] as f64 * (1. - t) + pair[1][i] as f64 * t).round() as u8
        });
        dst.blend(&Rgba(color));
    })
}

pub struct Brush {
    pub color: Color,
    pub size: f64,
    pub hardness: f64,
    pub opacity: f64,
    pub erase: bool,
    pub pencil: bool,
    /// Immutable source captured on Ctrl-click, plus the aligned offset.
    pub clone: Option<(Arc<RgbaImage>, Point)>,
}

impl Brush {
    /// Cover the entire swept segment, including when events are coalesced.
    /// Keep work bounded to tiles near the line even for long diagonal strokes.
    pub fn stroke(&self, s: &mut State, a: Point, b: Point, pressure: f64) -> bool {
        let r = self.size.max(1.) / 2.;
        let align = |(x, y): Point| {
            if self.pencil || self.size <= 1. {
                (x.floor() + 0.5, y.floor() + 0.5)
            } else {
                (x, y)
            }
        };
        let (a, b) = (align(a), align(b));
        let steps = (distance(a, b) / r.max(24.)).ceil().clamp(1., 4096.) as usize;
        let mut changed = false;
        for step in 0..steps {
            let dx = (b.0 - a.0) / steps as f64;
            let dy = (b.1 - a.1) / steps as f64;
            let start = (a.0 + dx * step as f64, a.1 + dy * step as f64);
            let from = (start.0 + dx.min(0.) - r - 1., start.1 + dy.min(0.) - r - 1.);
            let to = (start.0 + dx.max(0.) + r + 1., start.1 + dy.max(0.) + r + 1.);
            changed |= edit(s, from, to, |p, dst| {
                let u =
                    ((p.0 - start.0) * dx + (p.1 - start.1) * dy) / (dx * dx + dy * dy).max(1e-12);
                if (u < 0. && step != 0) || (u >= 1. && step + 1 < steps) {
                    return;
                }
                let t = u.clamp(0., 1.);
                let dist = distance((start.0 + dx * t, start.1 + dy * t), p);
                let cover = if self.pencil {
                    if dist > r {
                        return;
                    }
                    1.
                } else {
                    ((r + 0.5 - dist) / (r * (1. - self.hardness) + 1.)).clamp(0., 1.)
                };
                let alpha = (cover * pressure * self.opacity).clamp(0., 1.);
                if alpha == 0. {
                    return;
                }
                if self.erase {
                    dst[3] = (dst[3] as f64 * (1. - alpha)).round() as u8;
                    if dst[3] == 0 {
                        *dst = Rgba([0; 4])
                    }
                } else {
                    let mut color = if let Some((source, offset)) = &self.clone {
                        let (x, y) = (p.0 + offset.0, p.1 + offset.1);
                        if x < 0. || y < 0. {
                            return;
                        }
                        let Some(sample) = source.get_pixel_checked(x as u32, y as u32) else {
                            return;
                        };
                        sample.0
                    } else {
                        self.color
                    };
                    color[3] = (color[3] as f64 * alpha).round() as u8;
                    dst.blend(&Rgba(color));
                }
            })
        }
        changed
    }
}
