//! Document-space selections. History can share the immutable mask between edits.
use super::Point;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Combine {
    #[default]
    Replace,
    Add,
    Subtract,
    Intersect,
    Xor,
}

use image::RgbaImage;
use std::sync::{Arc, OnceLock};
type Bounds = (u32, u32, u32, u32);

#[derive(Clone, Debug)]
pub struct Selection {
    width: u32,
    height: u32,
    mask: Arc<Vec<u8>>,
    bounds: OnceLock<Option<Bounds>>,
}

impl PartialEq for Selection {
    fn eq(&self, other: &Self) -> bool {
        self.width == other.width && self.height == other.height && self.mask == other.mask
    }
}

impl Selection {
    pub fn all(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            bounds: OnceLock::new(),
            mask: Arc::new(vec![1; width as usize * height as usize]),
        }
    }

    fn empty(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            bounds: OnceLock::new(),
            mask: Arc::new(vec![0; width as usize * height as usize]),
        }
    }

    pub fn contains(&self, x: u32, y: u32) -> bool {
        x < self.width && y < self.height && self.mask[(y * self.width + x) as usize] != 0
    }

    pub fn inverted(&self) -> Self {
        Self {
            width: self.width,
            height: self.height,
            bounds: OnceLock::new(),
            mask: Arc::new(self.mask.iter().map(|p| 1 - p).collect()),
        }
    }

    pub fn bounds(&self) -> Option<Bounds> {
        // Pointer hit testing must not rescan the mask on every motion.
        *self.bounds.get_or_init(|| self.compute_bounds())
    }
    fn compute_bounds(&self) -> Option<Bounds> {
        let (mut left, mut top, mut right, mut bottom) = (self.width, self.height, 0, 0);
        for (y, row) in self.mask.chunks(self.width.max(1) as usize).enumerate() {
            if let Some(x) = row.iter().position(|&v| v != 0) {
                left = left.min(x as u32);
                right = right.max(row.iter().rposition(|&v| v != 0).unwrap() as u32 + 1);
                top = top.min(y as u32);
                bottom = y as u32 + 1;
            }
        }
        (left < right).then(|| (left, top, right - left, bottom - top))
    }

    /// Combine a completed gesture with the previous region.
    pub fn combine(mut self, old: Option<&Self>, mode: Combine) -> Self {
        if let Some(old) = old.filter(|s| {
            s.width == self.width && s.height == self.height && mode != Combine::Replace
        }) {
            self.bounds.take();
            for (new, &prev) in Arc::make_mut(&mut self.mask)
                .iter_mut()
                .zip(old.mask.iter())
            {
                *new = match mode {
                    Combine::Replace => *new,
                    Combine::Add => prev | *new,
                    Combine::Subtract => prev & (1 - *new),
                    Combine::Intersect => prev & *new,
                    Combine::Xor => prev ^ *new,
                }
            }
        }
        self
    }

    /// Build a rectangle or ellipse whose edges include the pixel under the pointer.
    pub fn area(w: u32, h: u32, a: Point, b: Point, ellipse: bool) -> Self {
        let (x0, y0, x1, y1) = (
            a.0.min(b.0).floor(),
            a.1.min(b.1).floor(),
            a.0.max(b.0).floor() + 1.,
            a.1.max(b.1).floor() + 1.,
        );
        let mut sel = Self::empty(w, h);
        let data = Arc::make_mut(&mut sel.mask);
        let (cx, cy, rx, ry) = (
            (x0 + x1) * 0.5,
            (y0 + y1) * 0.5,
            (x1 - x0) * 0.5,
            (y1 - y0) * 0.5,
        );
        for y in y0 as u32..h.min(y1 as u32) {
            let offset = (y * w) as usize;
            let half = if ellipse {
                rx * (1. - ((y as f64 + 0.5 - cy) / ry).powi(2)).max(0.).sqrt()
            } else {
                rx
            };
            let left = w.min((cx - half - 0.5).ceil() as u32);
            let right = w.min((cx + half + 0.5).floor() as u32);
            if left < right {
                data[offset + left as usize..offset + right as usize].fill(1);
            }
        }
        sel
    }

    /// Even-odd scanline fill handles a self-intersecting lasso and closes the last edge.
    pub fn lasso(w: u32, h: u32, path: &[Point]) -> Self {
        let mut sel = Self::empty(w, h);
        if path.len() < 3 {
            return sel;
        }
        let data = Arc::make_mut(&mut sel.mask);
        let mut cuts = Vec::new();
        for y in 0..h {
            let scan = y as f64 + 0.5;
            cuts.clear();
            let mut prev = *path.last().unwrap();
            for &p in path {
                if (p.1 > scan) != (prev.1 > scan) {
                    let x = prev.0 + (scan - prev.1) * (p.0 - prev.0) / (p.1 - prev.1);
                    cuts.push(w.min((x - 0.5).ceil() as u32));
                }
                prev = p;
            }
            cuts.sort_unstable();
            for pair in cuts.as_chunks::<2>().0 {
                data[(y * w + pair[0]) as usize..(y * w + pair[1]) as usize].fill(1);
            }
        }
        sel
    }

    /// Bucket and Wand use the same alpha-aware comparison. A stack avoids
    /// recursion on large connected backgrounds. Enqueue each pixel at most once.
    pub fn flood(source: &RgbaImage, x: u32, y: u32, tolerance: u8, global: bool) -> Self {
        let (w, h) = source.dimensions();
        let mut sel = Self::empty(w, h);
        if x >= w || y >= h {
            return sel;
        }
        let base = source[(x, y)].0;
        let matches = |color: [u8; 4]| {
            let band = i32::from(tolerance) * 255;
            color[3].abs_diff(base[3]) <= tolerance
                && (0..3).all(|c| {
                    (i32::from(color[c]) * i32::from(color[3])
                        - i32::from(base[c]) * i32::from(base[3]))
                    .abs()
                        <= band
                })
        };
        let data = Arc::make_mut(&mut sel.mask);
        if global {
            for (dst, pixel) in data.iter_mut().zip(source.pixels()) {
                *dst = u8::from(matches(pixel.0));
            }
        } else {
            let mut pending = vec![(x, y)];
            data[(y * w + x) as usize] = 1;
            while let Some((x, y)) = pending.pop() {
                for (nx, ny) in [
                    (x.wrapping_sub(1), y),
                    (x + 1, y),
                    (x, y.wrapping_sub(1)),
                    (x, y + 1),
                ] {
                    if nx < w && ny < h {
                        let v = &mut data[(ny * w + nx) as usize];
                        if *v == 0 && matches(source[(nx, ny)].0) {
                            *v = 1;
                            pending.push((nx, ny));
                        }
                    }
                }
            }
        }
        sel
    }
}

impl Selection {
    pub fn storage(&self) -> (*const u8, usize) {
        (self.mask.as_ptr(), self.mask.len())
    }

    /// Visit boundary segments in row order. Merge horizontal edges and
    /// coalesce vertical edges to keep rectangular selections inexpensive.
    pub fn outline(&self, mut line: impl FnMut(Point, Point)) {
        let mut vertical = vec![None; self.width as usize + 1];
        for y in 0..=self.height {
            let mut horizontal = None;
            for (x, vertical) in vertical.iter_mut().enumerate() {
                let x = x as u32;
                let inside = self.contains(x, y);
                if inside != self.contains(x, y.wrapping_sub(1)) {
                    horizontal.get_or_insert(x);
                } else if let Some(start) = horizontal.take() {
                    line((start as f64, y as f64), (x as f64, y as f64));
                }
                if inside != self.contains(x.wrapping_sub(1), y) {
                    vertical.get_or_insert(y);
                } else if let Some(start) = vertical.take() {
                    line((x as f64, start as f64), (x as f64, y as f64));
                }
            }
        }
    }
}
