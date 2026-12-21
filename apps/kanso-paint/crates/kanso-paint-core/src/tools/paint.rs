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

/// System clipboards carry only the cropped image. Keep its document origin
/// separately for Paint-to-Paint paste and for moving a pixel selection.
pub struct PixelCopy {
    pub image: RgbaImage,
    pub origin: (u32, u32),
}

impl PixelCopy {
    fn masked(mut image: RgbaImage, selection: &Selection, x: u32, y: u32) -> Self {
        for (dx, dy, p) in image.enumerate_pixels_mut() {
            if !selection.contains(x + dx, y + dy) {
                *p = Rgba([0; 4])
            }
        }
        Self {
            image,
            origin: (x, y),
        }
    }
}

pub fn copy_pixels(s: &State, merged: bool) -> Result<PixelCopy, String> {
    let (w, h) = (s.doc.width, s.doc.height);
    let image = if merged {
        crate::try_render(&s.doc)
    } else if s.selected.is_empty() {
        crate::try_render_layer(s.layer(), w, h)
    } else {
        let mut layer = s.layer().clone();
        layer.objects = s.selection_objects();
        crate::try_render_layer(&layer, w, h)
    }
    .map_err(|e| e.to_string())?;
    if let Some(sel) = &s.selection {
        let (x, y, w, h) = sel.bounds().ok_or("Select an area to copy.")?;
        let crop = image::imageops::crop_imm(&image, x, y, w, h).to_image();
        Ok(PixelCopy::masked(crop, sel, x, y))
    } else {
        Ok(PixelCopy {
            image,
            origin: (0, 0),
        })
    }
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
    mut update: impl FnMut(Point, (u32, u32), &mut Rgba<u8>),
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
            update(p, (x, y), dest);
            changed |= *dest != before;
        }
    }
    changed
}

fn edit_canvas(s: &mut State, mut f: impl FnMut(Point, &mut Rgba<u8>)) -> bool {
    edit(
        s,
        (0., 0.),
        (s.doc.width as f64, s.doc.height as f64),
        |p, _, dst| f(p, dst),
    )
}

/// A cut operates on exactly the pixels it removes. Render in document
/// coordinates so magnified or rotated sources leave no holes in the result.
/// Only bake a bitmap's transform when removing actual pixels, retaining ink
/// beyond the canvas. Editable siblings and layer effects remain untouched.
pub fn extract_selection(s: &mut State, remove: bool) -> Result<PixelCopy, String> {
    let i = pixel_idx(s).ok_or("Select a visible, unlocked pixel object.")?;
    let selection = s.selection.as_ref().ok_or("Select an area first.")?;
    let (x, y, w, h) = selection.bounds().ok_or("The selection is empty.")?;
    let mut obj = s.layer().objects[i].clone();
    obj.x -= f64::from(x);
    obj.y -= f64::from(y);
    let image = crate::try_render_object(&obj, w, h).map_err(|e| e.to_string())?;
    let pixels = PixelCopy::masked(image, selection, x, y);
    if !pixels.image.pixels().any(|p| p[3] != 0) {
        return Err("No visible pixels in this selection.".into());
    }
    if remove {
        let raster = crate::try_rasterize(&s.layer().objects[i])?;
        s.layer_mut().objects[i] = raster;
        edit_canvas(s, |_, dst| *dst = Rgba([0; 4]));
    }
    Ok(pixels)
}

pub fn clear_pixels(s: &mut State) -> bool {
    extract_selection(s, true).is_ok()
}

pub fn lift(s: &mut State, copy: bool) -> bool {
    let Some(i) = pixel_idx(s) else { return false };
    let Ok(pixels) = extract_selection(s, !copy) else {
        return false;
    };
    let mut obj = Object::pixels(pixels.image);
    obj.x = f64::from(pixels.origin.0);
    obj.y = f64::from(pixels.origin.1);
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

/// One pointer gesture. Retain at most half a sample so the next motion can
/// round the join, and paint the remaining distance on button release.
pub struct BrushStroke {
    brush: Brush,
    control: Point,
    end: Point,
    lag: f64,
    pressure: f64,
    coverage: Coverage,
}

struct Coverage {
    original: Arc<RgbaImage>,
    mask: image::GrayImage,
}

impl BrushStroke {
    /// The previous pointer sample is the shared tangent of the adjacent
    /// quadratic Béziers. A release has no new pressure reading.
    pub fn advance(&mut self, s: &mut State, p: Point, pressure: Option<f64>) -> bool {
        let from = self.end;
        let control = self.control;
        let to = if let Some(value) = pressure {
            if distance(control, p) < 0.01 {
                return false;
            }
            self.pressure = value;
            (
                p.0 + (control.0 - p.0) * self.lag,
                p.1 + (control.1 - p.1) * self.lag,
            )
        } else {
            p
        };
        self.control = p;
        self.end = to;
        let incoming = (control.0 - from.0, control.1 - from.1);
        let outgoing = (to.0 - control.0, to.1 - control.1);
        // A straight, forward path needs just one sweep even if the
        // pointer accelerated and the samples are very unevenly spaced.
        if incoming.0 * outgoing.1 == incoming.1 * outgoing.0
            && incoming.0 * outgoing.0 + incoming.1 * outgoing.1 >= 0.
        {
            return from != to
                && self
                    .brush
                    .sweep(s, from, to, self.pressure, Some(&mut self.coverage));
        }
        // The midpoint error of a quadratic falls as 1 / steps². Aim for
        // a quarter pixel, bounding work even when dragging far off canvas.
        let mid = ((from.0 + to.0) / 2., (from.1 + to.1) / 2.);
        let steps = (2. * distance(control, mid)).sqrt().ceil().clamp(1., 128.) as usize;
        let mut last = from;
        let mut changed = false;
        for i in 1..=steps {
            let t = i as f64 / steps as f64;
            let u = 1. - t;
            let next = (
                u * u * from.0 + 2. * u * t * control.0 + t * t * to.0,
                u * u * from.1 + 2. * u * t * control.1 + t * t * to.1,
            );
            changed |= self
                .brush
                .sweep(s, last, next, self.pressure, Some(&mut self.coverage));
            last = next;
        }
        changed
    }
}

impl Brush {
    pub fn start(
        self,
        s: &mut State,
        p: Point,
        pressure: f64,
        smoothing: f64,
    ) -> Option<(BrushStroke, bool)> {
        if !begin_paint(s, self.erase) {
            return None;
        }
        let Content::Pixels(data) = &s.object()?.kind else {
            return None;
        };
        let mut coverage = Coverage {
            original: data.clone(),
            mask: image::GrayImage::new(data.width(), data.height()),
        };
        let changed = self.sweep(s, p, p, pressure, Some(&mut coverage));
        let lag = if self.pencil {
            0.
        } else {
            smoothing.clamp(0., 1.).sqrt() * 0.5
        };
        Some((
            BrushStroke {
                brush: self,
                control: p,
                end: p,
                lag,
                pressure,
                coverage,
            },
            changed,
        ))
    }

    /// Cover the entire swept segment, including when events are coalesced.
    /// Keep work bounded to tiles near the line even for long diagonal strokes.
    pub fn stroke(&self, s: &mut State, a: Point, b: Point, pressure: f64) -> bool {
        self.sweep(s, a, b, pressure, None)
    }

    fn sweep(
        &self,
        s: &mut State,
        a: Point,
        b: Point,
        pressure: f64,
        mut coverage: Option<&mut Coverage>,
    ) -> bool {
        let r = self.size.max(1.) / 2.;
        let align = |(x, y): Point| {
            if self.pencil {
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
            changed |= edit(s, from, to, |p, xy, dst| {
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
                // A stroke has one opacity even with dense samples or
                // overlapping curve segments. Blend from the unmodified pixel.
                if let Some(c) = &mut coverage {
                    let strength = (alpha * 255.).round() as u8;
                    if c.mask[xy][0] >= strength {
                        return;
                    }
                    c.mask[xy][0] = strength;
                    *dst = c.original[xy];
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
