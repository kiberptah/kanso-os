//! Filter parameters belong to the document. Evaluation only mutates the rendered
//! copy of the layer (or the final composite), never a source bitmap.

use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    pub kind: Kind,
    pub enabled: bool,
    /// Fraction of the filtered result, in [0, 1].
    pub strength: f64,
    pub amount: f64,
    /// Levels input endpoints or the two vertical Bézier control positions.
    #[serde(default = "endpoints")]
    pub points: [u8; 2],
    /// Motion blur direction in degrees.
    #[serde(default)]
    pub angle: f64,
}

fn endpoints() -> [u8; 2] {
    [0, 255]
}

impl Filter {
    pub fn is_valid(&self) -> bool {
        let (min, max) = self.kind.range();
        (0.0..=1.).contains(&self.strength)
            && (min..=max).contains(&self.amount)
            && (-90.0..=90.).contains(&self.angle)
            && (self.kind != Kind::Levels || self.points[0] < self.points[1])
    }

    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            enabled: true,
            strength: 1.,
            amount: kind.default_amount(),
            points: if kind == Kind::Curves {
                [85, 170]
            } else {
                endpoints()
            },
            angle: 0.,
        }
    }
}

// The menu, the property editor and the evaluator use the same units and limits.
macro_rules! filters {
    ($($name:ident: $label:literal, $low:expr, $high:expr, $step:expr, $default:expr;)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub enum Kind { $($name,)+ }

        impl Kind {
            pub const ALL: &'static [Self] = &[$(Self::$name,)+];
            pub fn label(self) -> &'static str { match self {$(Self::$name => $label,)+} }
            pub fn range(self) -> (f64,f64) { match self {$(Self::$name => ($low,$high),)+} }
            pub fn step(self) -> f64 { match self {$(Self::$name => $step,)+} }
            fn default_amount(self) -> f64 { match self {$(Self::$name => $default,)+} }
        }
    }
}
filters! {
    Brightness: "Brightness", -100., 100., 1., 10.;
    Contrast: "Contrast", -100., 100., 1., 15.;
    Exposure: "Exposure (EV)", -5., 5., 0.1, 0.5;
    Hue: "Hue (°)", -180., 180., 1., 30.;
    Saturation: "Saturation", -100., 200., 1., 25.;
    Temperature: "Temperature", -100., 100., 1., 15.;
    Tint: "Tint", -100., 100., 1., 15.;
    Highlights: "Highlights", -100., 100., 1., -25.;
    Shadows: "Shadows", -100., 100., 1., 25.;
    BlackWhite: "Black & White", 0., 0., 1., 0.;
    Curves: "Curves", -100., 100., 1., 35.;
    Levels: "Levels", 0.1, 4., 0.05, 1.2;
    GaussianBlur: "Gaussian blur (px)", 1., 100., 1., 4.;
    Sharpen: "Sharpen", 0., 300., 1., 75.;
    Denoise: "Noise reduction", 0., 100., 1., 20.;
    MotionBlur: "Motion blur (px)", 1., 150., 1., 12.;
    Vignette: "Vignette", -100., 100., 1., 65.;
    Sepia: "Sepia", 0., 0., 1., 0.;
    Pixelate: "Pixelate (px)", 2., 200., 1., 12.;
    Invert: "Invert", 0., 0., 1., 0.;
    Posterize: "Posterize · levels", 2., 32., 1., 5.;
}

pub fn apply(image: &mut RgbaImage, filters: &[Filter]) {
    if image.is_empty() {
        return;
    }
    for f in filters
        .iter()
        .filter(|f| f.enabled && f.strength > 0. && f.amount.is_finite())
    {
        let (min, max) = f.kind.range();
        let value = f.amount.clamp(min, max) as f32;
        let mix = f.strength.min(1.) as f32;
        match f.kind {
            Kind::GaussianBlur if mix >= 1. => blur(image, value),
            Kind::GaussianBlur => {
                let mut blurred = image.clone();
                blur(&mut blurred, value);
                for (src, pixel) in image.pixels_mut().zip(blurred.pixels()) {
                    mix_pixel(src, *pixel, mix)
                }
            }
            Kind::MotionBlur => motion_blur(image, value as u32, f.angle, mix),
            Kind::Pixelate => pixelate(image, value as u32, mix),
            Kind::Sharpen | Kind::Denoise => {
                let mut blurred = image.clone();
                blur(&mut blurred, 1.);
                for (p, blurred) in image.pixels_mut().zip(blurred.pixels()) {
                    if p[3] == 0 || blurred[3] == 0 {
                        continue;
                    }
                    // Edge-aware denoising keeps high-contrast boundaries.
                    let factor = if f.kind == Kind::Sharpen {
                        -value / 100.
                    } else {
                        let d = (0..3).map(|i| p[i].abs_diff(blurred[i])).max().unwrap() as f32;
                        (value - d).max(0.) / value.max(1.)
                    };
                    for c in 0..3 {
                        let a = p[c] as f32;
                        p[c] = (a + (blurred[c] as f32 - a) * factor * mix).round() as u8;
                    }
                }
            }
            Kind::Vignette => {
                let (w, h) = image.dimensions();
                for (x, y, p) in image.enumerate_pixels_mut() {
                    let dx = (2. * x as f32 + 1.) / w as f32 - 1.;
                    let dy = (2. * y as f32 + 1.) / h as f32 - 1.;
                    let falloff = ((dx * dx + dy * dy) * 0.5).powi(2);
                    let scale = 1. - value / 100. * mix * falloff;
                    for c in &mut p.0[..3] {
                        *c = (*c as f32 * scale).round() as u8
                    }
                }
            }
            _ => color(image, f, value, mix),
        }
    }
}

fn color(image: &mut RgbaImage, filter: &Filter, value: f32, mix: f32) {
    use Kind::*;
    let kind = filter.kind;
    let [low, high] = filter.points.map(|c| c as f32 / 255.);
    // Avoid per-pixel transcendental operations.
    let lut: [u8; 256] = std::array::from_fn(|i| {
        let x = i as f32 / 255.;
        let adjusted = match kind {
            Brightness => x + value / 100.,
            Contrast => 0.5 + (x - 0.5) * (100. + value) / (100. - value).max(1.),
            Exposure => x * value.exp2(),
            Curves => {
                let t = x + value / 100. * (2. * x - 1.) * x * (1. - x);
                t * t * t + 3. * t * (1. - t) * ((1. - t) * low + t * high)
            }
            Levels => ((x - low) / (high - low).max(1. / 255.))
                .clamp(0., 1.)
                .powf(1. / value),
            Invert => 1. - x,
            Posterize => (x * (value - 1.)).round() / (value - 1.),
            _ => x,
        };
        ((x + (adjusted.clamp(0., 1.) - x) * mix) * 255.).round() as u8
    });
    let amount = value / 100.;
    for pixel in image.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        if a == 0 {
            continue;
        }
        let rgb = [r, g, b].map(|c| c as f32);
        let [r, g, b] = rgb;
        let y = r * 0.2126 + g * 0.7152 + b * 0.0722;
        let target = match kind {
            BlackWhite => [y; 3],
            Hue => rotate_hue(rgb, value),
            Saturation => rgb.map(|c| c + amount * (c - y)),
            Temperature => [r + amount * 64., g, b - amount * 64.],
            Tint => [r + amount * 32., g - amount * 64., b + amount * 32.],
            Shadows => rgb.map(|c| c + amount * 128. * (1. - y / 255.).powi(2)),
            Highlights => rgb.map(|c| c + amount * 128. * (y / 255.).powi(2)),
            Sepia => [
                0.393 * r + 0.769 * g + 0.189 * b,
                0.349 * r + 0.686 * g + 0.168 * b,
                0.272 * r + 0.534 * g + 0.131 * b,
            ],
            _ => {
                for ch in &mut pixel.0[..3] {
                    *ch = lut[*ch as usize]
                }
                continue;
            }
        };
        for i in 0..3 {
            pixel[i] = (rgb[i] + (target[i].clamp(0., 255.) - rgb[i]) * mix).round() as u8;
        }
    }
}

// Rotate in HSV space, preserving the original saturation and value.
fn rotate_hue([r, g, b]: [f32; 3], degrees: f32) -> [f32; 3] {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let span = max - min;
    if span == 0. {
        return [r, g, b];
    }
    let h = if max == r {
        (g - b) / span
    } else if max == g {
        2. + (b - r) / span
    } else {
        4. + (r - g) / span
    };
    let h = (h + degrees / 60.).rem_euclid(6.);
    let mid = min + span * (1. - (h % 2. - 1.).abs());
    match h as u8 {
        0 => [max, mid, min],
        1 => [mid, max, min],
        2 => [min, max, mid],
        3 => [min, mid, max],
        4 => [mid, min, max],
        _ => [max, min, mid],
    }
}

// Color channels are stored straight. Weight by coverage while averaging to
// avoid halos from the hidden color of completely transparent pixels.
fn weighted(p: Rgba<u8>) -> [u32; 4] {
    let [r, g, b, a] = p.0.map(u32::from);
    [r * a, g * a, b * a, a]
}

fn average(sum: [u32; 4], count: u32) -> Rgba<u8> {
    let [r, g, b, a] = sum;
    if a == 0 {
        return Rgba([0; 4]);
    }
    let div = |val: u32, divisor: u32| ((val + divisor / 2) / divisor) as u8;
    Rgba([div(r, a), div(g, a), div(b, a), div(a, count)])
}

fn mix_pixel(src: &mut Rgba<u8>, result: Rgba<u8>, weight: f32) {
    if weight >= 1. {
        *src = result;
        return;
    }
    let a = src[3] as f32 * (1. - weight);
    let b = result[3] as f32 * weight;
    if a + b > 0. {
        for c in 0..3 {
            src[c] = ((src[c] as f32 * a + result[c] as f32 * b) / (a + b)).round() as u8;
        }
    }
    src[3] = (a + b).round() as u8;
}

fn pixelate(image: &mut RgbaImage, size: u32, mix: f32) {
    let (w, h) = image.dimensions();
    for y in (0..h).step_by(size as usize) {
        for x in (0..w).step_by(size as usize) {
            let right = (x + size).min(w);
            let bottom = (y + size).min(h);
            let mut sum = [0; 4];
            for v in y..bottom {
                for u in x..right {
                    let p = weighted(image[(u, v)]);
                    for i in 0..4 {
                        sum[i] += p[i]
                    }
                }
            }
            let color = average(sum, (right - x) * (bottom - y));
            for v in y..bottom {
                for u in x..right {
                    mix_pixel(&mut image[(u, v)], color, mix)
                }
            }
        }
    }
}

// Three separable box passes approximate a Gaussian. Pick the two closest
// odd widths so the sum of their variances r*(r+1)/3 matches sigma².
fn blur(image: &mut RgbaImage, sigma: f32) {
    let variance = sigma * sigma;
    let r = ((4. * variance + 1.).sqrt() * 0.5 - 0.5).floor();
    let larger = ((variance - r * (r + 1.)) * 1.5 / (r + 1.)).round() as usize;
    for vertical in [false, true] {
        for i in 0..3 {
            let radius = r as u32 + u32::from(i < larger);
            if radius > 0 {
                box_blur(image, radius, vertical, 1.)
            }
        }
    }
}

// March along parallel raster lines one pixel apart on the short axis.
// The monotone offsets let us clip each line once before averaging.
fn motion_blur(image: &mut RgbaImage, radius: u32, degrees: f64, mix: f32) {
    let vertical = degrees.abs() > 45.;
    let angle = if vertical {
        90. - degrees.abs()
    } else {
        degrees.abs()
    };
    if angle == 0. {
        return box_blur(image, radius, vertical, mix);
    }
    let (w, h) = image.dimensions();
    let (len, lines) = if vertical { (h, w) } else { (w, h) };
    let slope = angle.to_radians().tan();
    let offsets: Vec<i32> = (0..len)
        .map(|i| (slope * i as f64).round() as i32)
        .collect();
    let mut row = vec![[0u32; 4]; len as usize];
    let extent = (radius as f64 * angle.to_radians().cos()).round() as u32;
    for line in -offsets[len as usize - 1]..lines as i32 {
        let start = offsets.partition_point(|n| *n < -line);
        let end = offsets.partition_point(|n| *n < lines as i32 - line);
        average_line(image, &mut row[..end - start], extent, mix, |i| {
            let u = start + i;
            let v = (line + offsets[u]) as u32;
            let v = if degrees < 0. { lines - 1 - v } else { v };
            if vertical {
                (v, u as u32)
            } else {
                (u as u32, v)
            }
        });
    }
}

fn box_blur(image: &mut RgbaImage, radius: u32, vertical: bool, mix: f32) {
    let (w, h) = image.dimensions();
    let (len, lines) = if vertical { (h, w) } else { (w, h) };
    let mut row = vec![[0u32; 4]; len as usize];
    for line in 0..lines {
        average_line(image, &mut row, radius, mix, |i| {
            if vertical {
                (line, i as u32)
            } else {
                (i as u32, line)
            }
        });
    }
}

// A sliding window needs only one auxiliary row regardless of filter radius.
fn average_line(
    image: &mut RgbaImage,
    row: &mut [[u32; 4]],
    radius: u32,
    mix: f32,
    point: impl Fn(usize) -> (u32, u32),
) {
    if row.len() < 2 {
        return;
    }
    for (i, p) in row.iter_mut().enumerate() {
        *p = weighted(image[point(i)]);
    }
    let sample = |i: usize| row[i.min(row.len() - 1)];
    let mut sum = sample(0).map(|v| v * (radius + 1));
    let count = 2 * radius + 1;
    let radius = radius as usize;
    for j in 1..=radius {
        let add = sample(j);
        for c in 0..4 {
            sum[c] += add[c]
        }
    }
    for i in 0..row.len() {
        mix_pixel(&mut image[point(i)], average(sum, count), mix);
        let remove = sample(i.saturating_sub(radius));
        let add = sample(i + radius + 1);
        for c in 0..4 {
            sum[c] = sum[c] - remove[c] + add[c]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn order_scope_and_strength() {
        let mut img = RgbaImage::from_pixel(1, 1, Rgba([100, 120, 170, 127]));
        let mut f = Filter::new(Kind::Brightness);
        f.amount = 20.;
        let g = Filter::new(Kind::Invert);
        apply(&mut img, &[f, g.clone()]);
        assert_eq!(img[(0, 0)].0, [104, 84, 34, 127]);
        apply(&mut img, &[Filter { strength: 0.5, ..g }]);
        assert_eq!(img[(0, 0)].0, [128, 128, 128, 127]);
    }

    #[test]
    fn every_filter_handles_tiny_images_and_bypass() {
        for &kind in Kind::ALL {
            let mut img =
                RgbaImage::from_raw(2, 1, vec![255, 255, 255, 255, 0, 0, 255, 0]).unwrap();
            let original = img.clone();
            let mut f = Filter::new(kind);
            f.enabled = false;
            apply(&mut img, std::slice::from_ref(&f));
            assert_eq!(img, original);
            f.enabled = true;
            f.strength = 0.;
            apply(&mut img, std::slice::from_ref(&f));
            assert_eq!(img, original);
            f.strength = 1.;
            f.amount = f64::MAX;
            apply(&mut img, &[f]);
        }
    }

    #[test]
    fn spatial_filters_respect_alpha() {
        for kind in [Kind::Pixelate, Kind::MotionBlur, Kind::GaussianBlur] {
            let mut img = RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 0]).unwrap();
            apply(&mut img, &[Filter::new(kind)]);
            for p in img.pixels() {
                assert_eq!(&p.0[..3], &[255, 0, 0]);
                assert!((1..255).contains(&p[3]));
            }
        }
    }

    #[test]
    fn levels_and_curves_use_both_control_points() {
        let mut f = Filter::new(Kind::Levels);
        f.amount = 1.;
        f.points = [40, 200];
        let mut image = RgbaImage::from_pixel(1, 1, Rgba([40, 120, 200, 90]));
        apply(&mut image, std::slice::from_ref(&f));
        let [lo, mid, hi, alpha] = image[(0, 0)].0;
        assert_eq!([lo, hi, alpha], [0, 255, 90]);
        assert!(mid.abs_diff(128) <= 1);
        f.points = [50, 50];
        assert!(!f.is_valid());
        f = Filter::new(Kind::Curves);
        f.amount = 0.;
        f.points = [0, 0];
        apply(&mut image, &[f]);
        assert!(image[(0, 0)][1].abs_diff(32) <= 1);
    }

    #[test]
    fn motion_blur_direction_respects_rectangular_bounds() {
        let mut base = RgbaImage::new(17, 9);
        base[(8, 4)] = Rgba([30, 90, 170, 255]);
        for (angle, p, q) in [
            (0., (7, 4), (8, 3)),
            (90., (8, 3), (7, 4)),
            (45., (9, 5), (9, 3)),
            (-45., (9, 3), (9, 5)),
        ] {
            let mut image = base.clone();
            let mut f = Filter::new(Kind::MotionBlur);
            f.angle = angle;
            f.amount = 3.;
            apply(&mut image, &[f]);
            assert!(image[p][3] > 0);
            assert_eq!(image[q][3], 0);
        }
    }
}
