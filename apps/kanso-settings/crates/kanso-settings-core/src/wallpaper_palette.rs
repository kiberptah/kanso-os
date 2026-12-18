//! Headless wallpaper color-extraction algorithms for Kanso OS accent picking.
//!
//! Pure Rust with zero external image/ML dependencies: operates directly on sampled 8-bit
//! RGB pixels so both the GTK3 Settings UI (decoding via `gdk-pixbuf`) and headless CLI
//! tests share one deterministic palette engine.

use crate::acrylic::{RgbaColor, ThemeMode};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

pub const DEFAULT_MAX_SWATCHES: usize = 6;
pub const MAX_SWATCHES_LIMIT: usize = 8;
pub const DEFAULT_MAX_SAMPLES: usize = 16_384;

/// Popular wallpaper color-extraction algorithms selectable in the custom accent picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PaletteAlgorithm {
    /// Material You (Android 12+ / matugen): perceptual quantization + hue/chroma scoring
    /// with Dark/Light UI tone adaptation.
    #[default]
    MaterialYou,
    /// Android Palette API / node-vibrant: semantic Vibrant & Muted mood profiles.
    Vibrant,
    /// Deterministic K-Means++ clustering in Björn Ottosson's perceptual OKLab space.
    KMeans,
    /// Paul Heckbert's Modified Median Cut Quantization (MMCQ / Color Thief).
    MedianCut,
    /// Gervautz–Purgathofer hierarchical RGB Octree color reduction.
    Octree,
    /// Saliency-weighted perceptual hue histogram surfacing vivid accent peaks.
    ChromaPeaks,
}

impl PaletteAlgorithm {
    pub const ALL: [Self; 6] = [
        Self::MaterialYou,
        Self::Vibrant,
        Self::KMeans,
        Self::MedianCut,
        Self::Octree,
        Self::ChromaPeaks,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::MaterialYou => "material-you",
            Self::Vibrant => "vibrant",
            Self::KMeans => "kmeans",
            Self::MedianCut => "median-cut",
            Self::Octree => "octree",
            Self::ChromaPeaks => "chroma-peaks",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::MaterialYou => "Material You",
            Self::Vibrant => "Vibrant",
            Self::KMeans => "K-Means",
            Self::MedianCut => "Median Cut",
            Self::Octree => "Octree",
            Self::ChromaPeaks => "Chroma Peaks",
        }
    }

    pub const fn summary(self) -> &'static str {
        match self {
            Self::MaterialYou => "Perceptual hue & chroma scoring adapted for UI accents",
            Self::Vibrant => "Android Palette profiles (Vibrant, Light, Dark, Muted)",
            Self::KMeans => "Dominant wallpaper clusters in perceptual OKLab space",
            Self::MedianCut => "Color Thief (MMCQ) balanced box-splitting palette",
            Self::Octree => "RGB tree quantization preserving crisp highlights",
            Self::ChromaPeaks => "Saliency-weighted vivid accent peaks from focal colors",
        }
    }

    pub const fn tooltip(self) -> &'static str {
        match self {
            Self::MaterialYou => {
                "Material You (HCT / Celebi)\nScores hue neighborhoods and chroma, then adapts tone for Dark/Light UI contrast."
            }
            Self::Vibrant => {
                "Vibrant (Android Palette API)\nExtracts Vibrant, Light Vibrant, Dark Vibrant, Muted, Light Muted, and Dark Muted moods."
            }
            Self::KMeans => {
                "K-Means++ (OKLab)\nFinds dominant wallpaper regions using perceptually uniform OKLab clustering."
            }
            Self::MedianCut => {
                "Median Cut (Color Thief / MMCQ)\nRecursively splits RGB color boxes by population and volume."
            }
            Self::Octree => {
                "Octree (ImageMagick / Gervautz–Purgathofer)\nPrunes a hierarchical RGB color tree to keep crisp highlights intact."
            }
            Self::ChromaPeaks => {
                "Chroma Peaks (Accent Pop)\nWeights perceptual hue bins by chroma saliency to surface bright accents in moody scenes."
            }
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "material-you" | "material_you" | "materialyou" | "material" | "monet" | "hct"
            | "matugen" => Some(Self::MaterialYou),
            "vibrant" | "palette" | "android-palette" | "node-vibrant" => Some(Self::Vibrant),
            "kmeans" | "k-means" | "k_means" | "kmeans++" | "oklab" | "dominant" => {
                Some(Self::KMeans)
            }
            "median-cut" | "median_cut" | "mediancut" | "color-thief" | "colorthief" | "mmcq" => {
                Some(Self::MedianCut)
            }
            "octree" | "oct-tree" | "tree" => Some(Self::Octree),
            "chroma-peaks" | "chroma_peaks" | "chromapeaks" | "chroma" | "salient"
            | "accent-pop" => Some(Self::ChromaPeaks),
            _ => None,
        }
    }
}

/// A single extracted wallpaper color candidate with human-readable role metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtractedSwatch {
    pub color: RgbaColor,
    pub label: String,
    /// Approximate fraction of image pixels represented (`0.0..=1.0`), when population-based.
    pub weight: f64,
}

/// Uniformly subsamples an 8-bit RGB or RGBA image buffer (with arbitrary `rowstride`) into
/// at most `max_samples` RGB triplets, skipping mostly-transparent pixels when an alpha channel
/// is present.
pub fn sample_image_buffer(
    bytes: &[u8],
    width: usize,
    height: usize,
    rowstride: usize,
    channels: usize,
    max_samples: usize,
) -> Vec<[u8; 3]> {
    if width == 0 || height == 0 || channels < 3 || max_samples == 0 {
        return Vec::new();
    }
    let min_row = match width.checked_mul(channels) {
        Some(v) => v,
        None => return Vec::new(),
    };
    if rowstride < min_row {
        return Vec::new();
    }
    let required = match (height - 1)
        .checked_mul(rowstride)
        .and_then(|r| r.checked_add(min_row))
    {
        Some(v) => v,
        None => return Vec::new(),
    };
    if bytes.len() < required {
        return Vec::new();
    }

    let total = width.saturating_mul(height);
    let (cols, rows) = if total <= max_samples {
        (width, height)
    } else {
        let scale = (max_samples as f64 / total as f64).sqrt();
        let c = ((width as f64 * scale).floor() as usize).clamp(1, width);
        let r = ((height as f64 * scale).floor() as usize).clamp(1, height);
        (c, r)
    };

    let has_alpha = channels >= 4;
    let mut opaque = Vec::with_capacity(cols * rows);
    let mut fallback = Vec::new();

    for ry in 0..rows {
        let y = if rows == 1 {
            height / 2
        } else {
            (ry * (height - 1)) / (rows - 1)
        };
        let row_off = y * rowstride;
        for rx in 0..cols {
            let x = if cols == 1 {
                width / 2
            } else {
                (rx * (width - 1)) / (cols - 1)
            };
            let idx = row_off + x * channels;
            let px = [bytes[idx], bytes[idx + 1], bytes[idx + 2]];
            if !has_alpha || bytes[idx + 3] >= 128 {
                opaque.push(px);
            } else if fallback.len() < 256 {
                fallback.push(px);
            }
        }
    }

    if opaque.is_empty() {
        fallback
    } else {
        opaque
    }
}

/// Maps a pointer position `(vx, vy)` inside a center-cropped aspect-fill preview canvas
/// (`view_w × view_h`) back to the corresponding source image pixel `(ix, iy)`.
pub fn aspect_fill_pixel_at(
    view_w: f64,
    view_h: f64,
    img_w: usize,
    img_h: usize,
    vx: f64,
    vy: f64,
) -> Option<(usize, usize)> {
    if view_w <= 0.0 || view_h <= 0.0 || img_w == 0 || img_h == 0 {
        return None;
    }
    let iw = img_w as f64;
    let ih = img_h as f64;
    let scale = (view_w / iw).max(view_h / ih);
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let ox = (view_w - iw * scale) * 0.5;
    let oy = (view_h - ih * scale) * 0.5;
    let ix = ((vx - ox) / scale).floor().clamp(0.0, iw - 1.0) as usize;
    let iy = ((vy - oy) / scale).floor().clamp(0.0, ih - 1.0) as usize;
    Some((ix, iy))
}

/// Extracts up to `max_colors` (clamped to `1..=8`) representative accent swatches from
/// sampled 8-bit RGB pixels using `algorithm`.
pub fn extract_palette_from_rgb(
    pixels: &[[u8; 3]],
    algorithm: PaletteAlgorithm,
    mode: ThemeMode,
    max_colors: usize,
) -> Vec<ExtractedSwatch> {
    if pixels.is_empty() {
        return Vec::new();
    }
    let limit = max_colors.clamp(1, MAX_SWATCHES_LIMIT);
    match algorithm {
        PaletteAlgorithm::MaterialYou => extract_material_you(pixels, mode, limit),
        PaletteAlgorithm::Vibrant => extract_vibrant(pixels, mode, limit),
        PaletteAlgorithm::KMeans => extract_kmeans_oklab(pixels, limit),
        PaletteAlgorithm::MedianCut => extract_median_cut(pixels, limit),
        PaletteAlgorithm::Octree => extract_octree(pixels, limit),
        PaletteAlgorithm::ChromaPeaks => extract_chroma_peaks(pixels, mode, limit),
    }
}

// ── Perceptual Color Space Conversions (sRGB <-> OKLab / OKLCH & HSL) ──────

#[derive(Debug, Clone, Copy, Default)]
struct Oklab {
    l: f64,
    a: f64,
    b: f64,
}

#[derive(Debug, Clone, Copy)]
struct Oklch {
    l: f64,
    c: f64,
    h: f64,
}

#[inline]
fn srgb_u8_to_linear(v: u8) -> f64 {
    let c = f64::from(v) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn linear_to_srgb_u8(c: f64) -> u8 {
    let clamped = c.clamp(0.0, 1.0);
    let s = if clamped <= 0.0031308 {
        12.92 * clamped
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    (s.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[inline]
fn rgb_to_oklab(rgb: [u8; 3]) -> Oklab {
    let lr = srgb_u8_to_linear(rgb[0]);
    let lg = srgb_u8_to_linear(rgb[1]);
    let lb = srgb_u8_to_linear(rgb[2]);

    let l_ = (0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb).cbrt();
    let m_ = (0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb).cbrt();
    let s_ = (0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb).cbrt();

    Oklab {
        l: 0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
        a: 1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
        b: 0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_,
    }
}

#[inline]
fn oklab_to_linear_rgb(lab: Oklab) -> (f64, f64, f64) {
    let l_ = lab.l + 0.3963377774 * lab.a + 0.2158037573 * lab.b;
    let m_ = lab.l - 0.1055613458 * lab.a - 0.0638541728 * lab.b;
    let s_ = lab.l - 0.0894841775 * lab.a - 1.2914855480 * lab.b;

    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;

    (
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    )
}

#[inline]
fn linear_in_srgb_gamut(rgb: (f64, f64, f64)) -> bool {
    rgb.0 >= -1e-6
        && rgb.0 <= 1.0 + 1e-6
        && rgb.1 >= -1e-6
        && rgb.1 <= 1.0 + 1e-6
        && rgb.2 >= -1e-6
        && rgb.2 <= 1.0 + 1e-6
}

fn oklab_to_oklch(lab: Oklab) -> Oklch {
    let c = (lab.a * lab.a + lab.b * lab.b).sqrt();
    let h = if c <= 1e-9 {
        0.0
    } else {
        lab.b.atan2(lab.a).to_degrees().rem_euclid(360.0)
    };
    Oklch { l: lab.l, c, h }
}

/// Converts OKLCH back to 8-bit sRGB while preserving perceptual hue and lightness via
/// binary-search chroma gamut mapping when out of sRGB gamut.
fn oklch_to_rgb_gamut_mapped(l: f64, c: f64, h_deg: f64) -> [u8; 3] {
    let l = l.clamp(0.0, 1.0);
    let c = c.max(0.0);
    let rad = h_deg.rem_euclid(360.0) * (PI / 180.0);
    let cos_h = rad.cos();
    let sin_h = rad.sin();

    let eval = |chroma: f64| {
        oklab_to_linear_rgb(Oklab {
            l,
            a: chroma * cos_h,
            b: chroma * sin_h,
        })
    };

    let direct = eval(c);
    if linear_in_srgb_gamut(direct) {
        return [
            linear_to_srgb_u8(direct.0),
            linear_to_srgb_u8(direct.1),
            linear_to_srgb_u8(direct.2),
        ];
    }

    let mut lo = 0.0;
    let mut hi = c;
    for _ in 0..18 {
        let mid = 0.5 * (lo + hi);
        if linear_in_srgb_gamut(eval(mid)) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let mapped = eval(lo);
    [
        linear_to_srgb_u8(mapped.0),
        linear_to_srgb_u8(mapped.1),
        linear_to_srgb_u8(mapped.2),
    ]
}

fn oklab_to_rgb(lab: Oklab) -> [u8; 3] {
    let lch = oklab_to_oklch(lab);
    oklch_to_rgb_gamut_mapped(lch.l, lch.c, lch.h)
}

#[inline]
fn oklab_dist2(a: Oklab, b: Oklab) -> f64 {
    let dl = a.l - b.l;
    let da = a.a - b.a;
    let db = a.b - b.b;
    dl * dl + da * da + db * db
}

#[inline]
fn hue_diff_deg(a: f64, b: f64) -> f64 {
    let d = (a - b).abs().rem_euclid(360.0);
    d.min(360.0 - d)
}

#[inline]
fn rgb_to_hsl(rgb: [u8; 3]) -> (f64, f64, f64) {
    let r = f64::from(rgb[0]) / 255.0;
    let g = f64::from(rgb[1]) / 255.0;
    let b = f64::from(rgb[2]) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = 0.5 * (max + min);
    let delta = max - min;
    if delta <= 1e-9 {
        return (0.0, 0.0, l);
    }
    let s = delta / (1.0 - (2.0 * l - 1.0).abs()).max(1e-9);
    let h = if (max - r).abs() <= 1e-9 {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if (max - g).abs() <= 1e-9 {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };
    (h.rem_euclid(360.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

fn rgba_from_u8(rgb: [u8; 3]) -> RgbaColor {
    RgbaColor::from_rgb_u8(rgb[0], rgb[1], rgb[2])
}

fn is_too_close_oklab(cand: Oklab, chosen: &[Oklab], min_dist: f64) -> bool {
    let thresh2 = min_dist * min_dist;
    chosen.iter().any(|&c| oklab_dist2(cand, c) < thresh2)
}

fn format_pct(weight: f64) -> u32 {
    (weight.clamp(0.0, 1.0) * 100.0).round() as u32
}

// ── Shared 5-bit RGB Histogram & Weighted OKLab K-Means ─────────────────────

#[derive(Clone, Copy)]
struct WeightedPoint {
    lab: Oklab,
    rgb: [u8; 3],
    count: u64,
}

#[derive(Clone, Copy)]
struct HistogramCell {
    r_sum: u64,
    g_sum: u64,
    b_sum: u64,
    count: u64,
}

impl HistogramCell {
    const EMPTY: Self = Self {
        r_sum: 0,
        g_sum: 0,
        b_sum: 0,
        count: 0,
    };

    #[inline]
    fn mean_rgb(self) -> [u8; 3] {
        if self.count == 0 {
            return [0, 0, 0];
        }
        let c = self.count as f64;
        [
            (self.r_sum as f64 / c).round().clamp(0.0, 255.0) as u8,
            (self.g_sum as f64 / c).round().clamp(0.0, 255.0) as u8,
            (self.b_sum as f64 / c).round().clamp(0.0, 255.0) as u8,
        ]
    }
}

#[inline]
fn hist_index(r5: usize, g5: usize, b5: usize) -> usize {
    (r5 << 10) | (g5 << 5) | b5
}

fn build_rgb5_histogram(pixels: &[[u8; 3]]) -> Vec<HistogramCell> {
    let mut hist = vec![HistogramCell::EMPTY; 32 * 32 * 32];
    for &[r, g, b] in pixels {
        let idx = hist_index((r >> 3) as usize, (g >> 3) as usize, (b >> 3) as usize);
        let cell = &mut hist[idx];
        cell.r_sum += u64::from(r);
        cell.g_sum += u64::from(g);
        cell.b_sum += u64::from(b);
        cell.count += 1;
    }
    hist
}

fn histogram_to_weighted_points(pixels: &[[u8; 3]], cap: usize) -> Vec<WeightedPoint> {
    let hist = build_rgb5_histogram(pixels);
    let mut points: Vec<WeightedPoint> = hist
        .into_iter()
        .filter(|c| c.count > 0)
        .map(|c| {
            let rgb = c.mean_rgb();
            WeightedPoint {
                lab: rgb_to_oklab(rgb),
                rgb,
                count: c.count,
            }
        })
        .collect();
    points.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.rgb.cmp(&b.rgb)));
    if points.len() > cap {
        points.truncate(cap);
    }
    points
}

#[derive(Clone, Copy)]
struct OklabCluster {
    lab: Oklab,
    rgb: [u8; 3],
    count: u64,
}

/// Deterministic farthest-weighted-distance K-Means++ clustering in perceptual OKLab space.
fn run_oklab_kmeans(points: &[WeightedPoint], k: usize, iterations: usize) -> Vec<OklabCluster> {
    if points.is_empty() || k == 0 {
        return Vec::new();
    }
    let k = k.min(points.len());

    // Deterministic seeding: first centroid is highest-weight point; each subsequent centroid
    // maximizes (weight * min_dist2_to_existing_centroids).
    let mut centroids: Vec<Oklab> = Vec::with_capacity(k);
    centroids.push(points[0].lab);
    let mut min_d2: Vec<f64> = points
        .iter()
        .map(|p| oklab_dist2(p.lab, centroids[0]))
        .collect();

    while centroids.len() < k {
        let mut best_idx = 0usize;
        let mut best_score = -1.0f64;
        for (i, p) in points.iter().enumerate() {
            let score = min_d2[i] * (p.count as f64);
            if score > best_score {
                best_score = score;
                best_idx = i;
            }
        }
        if best_score <= 1e-12 {
            break;
        }
        let next = points[best_idx].lab;
        centroids.push(next);
        for (i, p) in points.iter().enumerate() {
            let d2 = oklab_dist2(p.lab, next);
            if d2 < min_d2[i] {
                min_d2[i] = d2;
            }
        }
    }

    let c_len = centroids.len();
    let mut assignments = vec![0usize; points.len()];

    for _ in 0..iterations {
        let mut sums = vec![(0.0f64, 0.0f64, 0.0f64, 0u64); c_len];
        for (pi, p) in points.iter().enumerate() {
            let mut best_c = 0usize;
            let mut best_d2 = f64::INFINITY;
            for (ci, &cent) in centroids.iter().enumerate() {
                let d2 = oklab_dist2(p.lab, cent);
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_c = ci;
                }
            }
            assignments[pi] = best_c;
            let w = p.count as f64;
            let slot = &mut sums[best_c];
            slot.0 += p.lab.l * w;
            slot.1 += p.lab.a * w;
            slot.2 += p.lab.b * w;
            slot.3 += p.count;
        }

        let mut max_shift2 = 0.0f64;
        for (ci, cent) in centroids.iter_mut().enumerate() {
            let (sl, sa, sb, cnt) = sums[ci];
            if cnt > 0 {
                let inv = 1.0 / (cnt as f64);
                let updated = Oklab {
                    l: sl * inv,
                    a: sa * inv,
                    b: sb * inv,
                };
                max_shift2 = max_shift2.max(oklab_dist2(*cent, updated));
                *cent = updated;
            }
        }
        if max_shift2 < 1e-9 {
            break;
        }
    }

    let mut totals = vec![(0.0f64, 0.0f64, 0.0f64, 0u64); c_len];
    for (pi, p) in points.iter().enumerate() {
        let ci = assignments[pi];
        let w = p.count as f64;
        let slot = &mut totals[ci];
        slot.0 += p.lab.l * w;
        slot.1 += p.lab.a * w;
        slot.2 += p.lab.b * w;
        slot.3 += p.count;
    }

    let mut clusters: Vec<OklabCluster> = totals
        .into_iter()
        .filter(|t| t.3 > 0)
        .map(|(sl, sa, sb, count)| {
            let inv = 1.0 / (count as f64);
            let lab = Oklab {
                l: sl * inv,
                a: sa * inv,
                b: sb * inv,
            };
            OklabCluster {
                lab,
                rgb: oklab_to_rgb(lab),
                count,
            }
        })
        .collect();
    clusters.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.rgb.cmp(&b.rgb)));
    clusters
}

// ── 1. Material You (Celebi-style OKLab Clustering + Material Score) ────────

fn adapt_material_accent_tone(lch: Oklch, mode: ThemeMode) -> [u8; 3] {
    // Preserve authentic hue while adapting lightness & chroma into clean Dark/Light UI ranges.
    let (target_l, min_c, max_c) = match mode {
        ThemeMode::Dark => (lch.l.clamp(0.71, 0.83), 0.095, 0.195),
        ThemeMode::Light => (lch.l.clamp(0.45, 0.57), 0.105, 0.210),
    };
    let adapted_c = if lch.c < 0.032 {
        // Near-neutral seed: stay clean grayscale/subtle tint without inventing fake neon chroma.
        lch.c.min(0.025)
    } else {
        (lch.c * 1.08).clamp(min_c, max_c)
    };
    oklch_to_rgb_gamut_mapped(target_l, adapted_c, lch.h)
}

fn extract_material_you(pixels: &[[u8; 3]], mode: ThemeMode, limit: usize) -> Vec<ExtractedSwatch> {
    let points = histogram_to_weighted_points(pixels, 512);
    let clusters = run_oklab_kmeans(&points, 32, 12);
    if clusters.is_empty() {
        return Vec::new();
    }

    let total_count: f64 = clusters
        .iter()
        .map(|c| c.count as f64)
        .sum::<f64>()
        .max(1.0);
    let mut hue_pop = [0.0f64; 360];
    let mut cluster_lch = Vec::with_capacity(clusters.len());
    for c in &clusters {
        let lch = oklab_to_oklch(c.lab);
        let h_bin = (lch.h.floor() as usize) % 360;
        if lch.c >= 0.025 {
            hue_pop[h_bin] += c.count as f64;
        }
        cluster_lch.push((c, lch));
    }

    // Material Score's 31-degree (±15°) smoothed hue proportion curve.
    let mut excited = [0.0f64; 360];
    for (h, slot) in excited.iter_mut().enumerate() {
        let mut sum = 0.0;
        for d in -15isize..=15isize {
            let bin = (h as isize + d).rem_euclid(360) as usize;
            sum += hue_pop[bin];
        }
        *slot = sum / total_count;
    }

    // Score chromatic clusters following Material Color Utilities `Score::score`.
    const TARGET_C: f64 = 0.14;
    let mut scored: Vec<(f64, Oklch, f64)> = Vec::new();
    for &(cluster, lch) in &cluster_lch {
        if lch.c < 0.032 {
            continue;
        }
        let h_bin = (lch.h.floor() as usize) % 360;
        let prop = excited[h_bin];
        let prop_score = prop * 100.0 * 0.70;
        let chroma_weight = if lch.c < TARGET_C { 0.10 } else { 0.30 };
        let chroma_score = (lch.c - TARGET_C) * 340.0 * chroma_weight;
        let score = prop_score + chroma_score;
        scored.push((score, lch, cluster.count as f64 / total_count));
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));

    // Material diversity pass: sweep min hue separation from 90° down to 15°.
    let mut chosen_lch: Vec<(Oklch, f64)> = Vec::with_capacity(limit);
    for min_hue_diff in (15..=90).rev() {
        let thresh = min_hue_diff as f64;
        for &(_, lch, weight) in &scored {
            if chosen_lch.len() >= limit {
                break;
            }
            if chosen_lch
                .iter()
                .all(|&(picked, _)| hue_diff_deg(picked.h, lch.h) >= thresh)
            {
                chosen_lch.push((lch, weight));
            }
        }
        if chosen_lch.len() >= limit {
            break;
        }
    }

    const ROLES: [&str; 8] = [
        "Primary",
        "Secondary",
        "Tertiary",
        "Accent 4",
        "Accent 5",
        "Accent 6",
        "Accent 7",
        "Accent 8",
    ];

    let mut out = Vec::with_capacity(limit);
    let mut chosen_labs = Vec::with_capacity(limit);
    for (lch, weight) in chosen_lch {
        let rgb = adapt_material_accent_tone(lch, mode);
        let lab = rgb_to_oklab(rgb);
        if is_too_close_oklab(lab, &chosen_labs, 0.035) {
            continue;
        }
        chosen_labs.push(lab);
        out.push(ExtractedSwatch {
            color: rgba_from_u8(rgb),
            label: ROLES[out.len().min(ROLES.len() - 1)].to_string(),
            weight,
        });
    }

    // Secondary chromatic pass (relaxed hue gap) before falling back to mode-adapted neutrals.
    if out.len() < limit {
        for &(_, lch, weight) in &scored {
            if out.len() >= limit {
                break;
            }
            let rgb = adapt_material_accent_tone(lch, mode);
            let lab = rgb_to_oklab(rgb);
            if !is_too_close_oklab(lab, &chosen_labs, 0.075) {
                chosen_labs.push(lab);
                out.push(ExtractedSwatch {
                    color: rgba_from_u8(rgb),
                    label: ROLES[out.len().min(ROLES.len() - 1)].to_string(),
                    weight,
                });
            }
        }
    }

    // Monochrome / minimal-wallpaper fallback: adapt neutral tones to stay legible in `mode`.
    if out.len() < limit {
        for &(cluster, lch) in &cluster_lch {
            if out.len() >= limit {
                break;
            }
            let rgb = if lch.c >= 0.032 {
                adapt_material_accent_tone(lch, mode)
            } else {
                let neutral_l = match mode {
                    ThemeMode::Dark => 0.64 + lch.l.clamp(0.0, 1.0) * 0.24,
                    ThemeMode::Light => 0.28 + lch.l.clamp(0.0, 1.0) * 0.26,
                };
                oklch_to_rgb_gamut_mapped(neutral_l, lch.c.min(0.02), lch.h)
            };
            let lab = rgb_to_oklab(rgb);
            if !is_too_close_oklab(lab, &chosen_labs, 0.055) {
                chosen_labs.push(lab);
                let label = if lch.c < 0.032 {
                    format!("Neutral {}", out.len() + 1)
                } else {
                    ROLES[out.len().min(ROLES.len() - 1)].to_string()
                };
                out.push(ExtractedSwatch {
                    color: rgba_from_u8(rgb),
                    label,
                    weight: cluster.count as f64 / total_count,
                });
            }
        }
    }

    out
}

// ── 2. Median Cut (Color Thief / MMCQ) ──────────────────────────────────────

#[derive(Clone)]
struct VBox {
    r_min: usize,
    r_max: usize,
    g_min: usize,
    g_max: usize,
    b_min: usize,
    b_max: usize,
    count: u64,
    r_sum: u64,
    g_sum: u64,
    b_sum: u64,
}

impl VBox {
    fn from_bounds(
        hist: &[HistogramCell],
        r0: usize,
        r1: usize,
        g0: usize,
        g1: usize,
        b0: usize,
        b1: usize,
    ) -> Option<Self> {
        let mut r_min = 32usize;
        let mut r_max = 0usize;
        let mut g_min = 32usize;
        let mut g_max = 0usize;
        let mut b_min = 32usize;
        let mut b_max = 0usize;
        let mut count = 0u64;
        let mut r_sum = 0u64;
        let mut g_sum = 0u64;
        let mut b_sum = 0u64;

        for r in r0..=r1 {
            for g in g0..=g1 {
                for b in b0..=b1 {
                    let cell = hist[hist_index(r, g, b)];
                    if cell.count > 0 {
                        r_min = r_min.min(r);
                        r_max = r_max.max(r);
                        g_min = g_min.min(g);
                        g_max = g_max.max(g);
                        b_min = b_min.min(b);
                        b_max = b_max.max(b);
                        count += cell.count;
                        r_sum += cell.r_sum;
                        g_sum += cell.g_sum;
                        b_sum += cell.b_sum;
                    }
                }
            }
        }

        if count == 0 {
            None
        } else {
            Some(Self {
                r_min,
                r_max,
                g_min,
                g_max,
                b_min,
                b_max,
                count,
                r_sum,
                g_sum,
                b_sum,
            })
        }
    }

    fn volume(&self) -> u64 {
        ((self.r_max - self.r_min + 1) as u64)
            * ((self.g_max - self.g_min + 1) as u64)
            * ((self.b_max - self.b_min + 1) as u64)
    }

    fn can_split(&self) -> bool {
        self.count > 1 && self.volume() > 1
    }

    fn mean_rgb(&self) -> [u8; 3] {
        let c = self.count.max(1) as f64;
        [
            (self.r_sum as f64 / c).round().clamp(0.0, 255.0) as u8,
            (self.g_sum as f64 / c).round().clamp(0.0, 255.0) as u8,
            (self.b_sum as f64 / c).round().clamp(0.0, 255.0) as u8,
        ]
    }

    /// Splits this VBox along its widest RGB axis using Color Thief / Leptonica MMCQ's
    /// median-biased cut into two non-empty sub-boxes.
    fn split(&self, hist: &[HistogramCell]) -> Option<(Self, Self)> {
        if !self.can_split() {
            return None;
        }
        let rw = self.r_max - self.r_min;
        let gw = self.g_max - self.g_min;
        let bw = self.b_max - self.b_min;
        let max_w = rw.max(gw).max(bw);
        if max_w == 0 {
            return None;
        }

        let mut partial = [0u64; 32];
        let (axis, lo, hi) = if rw == max_w {
            let mut total = 0u64;
            for r in self.r_min..=self.r_max {
                let mut sum = 0u64;
                for g in self.g_min..=self.g_max {
                    for b in self.b_min..=self.b_max {
                        sum += hist[hist_index(r, g, b)].count;
                    }
                }
                total += sum;
                partial[r] = total;
            }
            (0u8, self.r_min, self.r_max)
        } else if gw == max_w {
            let mut total = 0u64;
            for g in self.g_min..=self.g_max {
                let mut sum = 0u64;
                for r in self.r_min..=self.r_max {
                    for b in self.b_min..=self.b_max {
                        sum += hist[hist_index(r, g, b)].count;
                    }
                }
                total += sum;
                partial[g] = total;
            }
            (1u8, self.g_min, self.g_max)
        } else {
            let mut total = 0u64;
            for b in self.b_min..=self.b_max {
                let mut sum = 0u64;
                for r in self.r_min..=self.r_max {
                    for g in self.g_min..=self.g_max {
                        sum += hist[hist_index(r, g, b)].count;
                    }
                }
                total += sum;
                partial[b] = total;
            }
            (2u8, self.b_min, self.b_max)
        };

        let half = self.count / 2;
        let mut pivot = lo;
        for (i, &cum) in partial.iter().enumerate().take(hi + 1).skip(lo) {
            if cum >= half {
                let left = i.saturating_sub(lo);
                let right = hi.saturating_sub(i);
                // MMCQ wider-half pivot rule (prevents tiny degenerate sliver boxes).
                pivot = if left <= right {
                    (i + right / 2).min(hi.saturating_sub(1))
                } else {
                    i.saturating_sub(1).saturating_sub(left / 2).max(lo)
                };
                break;
            }
        }
        if pivot >= hi {
            pivot = hi.saturating_sub(1);
        }

        // Ensure both halves contain at least one pixel.
        while pivot < hi && partial[pivot] == 0 {
            pivot += 1;
        }
        while pivot > lo && partial[pivot] >= self.count {
            pivot -= 1;
        }
        if pivot >= hi {
            return None;
        }

        let (a, b) = match axis {
            0 => (
                Self::from_bounds(
                    hist, self.r_min, pivot, self.g_min, self.g_max, self.b_min, self.b_max,
                )?,
                Self::from_bounds(
                    hist,
                    pivot + 1,
                    self.r_max,
                    self.g_min,
                    self.g_max,
                    self.b_min,
                    self.b_max,
                )?,
            ),
            1 => (
                Self::from_bounds(
                    hist, self.r_min, self.r_max, self.g_min, pivot, self.b_min, self.b_max,
                )?,
                Self::from_bounds(
                    hist,
                    self.r_min,
                    self.r_max,
                    pivot + 1,
                    self.g_max,
                    self.b_min,
                    self.b_max,
                )?,
            ),
            _ => (
                Self::from_bounds(
                    hist, self.r_min, self.r_max, self.g_min, self.g_max, self.b_min, pivot,
                )?,
                Self::from_bounds(
                    hist,
                    self.r_min,
                    self.r_max,
                    self.g_min,
                    self.g_max,
                    pivot + 1,
                    self.b_max,
                )?,
            ),
        };
        Some((a, b))
    }
}

fn quantize_mmcq(pixels: &[[u8; 3]], target_boxes: usize) -> Vec<([u8; 3], u64)> {
    let hist = build_rgb5_histogram(pixels);
    let Some(root) = VBox::from_bounds(&hist, 0, 31, 0, 31, 0, 31) else {
        return Vec::new();
    };
    let mut boxes = vec![root];
    let pass1_target = ((target_boxes as f64) * 0.75).ceil().max(1.0) as usize;

    // Pass 1: split by population (captures dominant regions).
    let mut guard = 0usize;
    while boxes.len() < pass1_target && guard < 128 {
        guard += 1;
        let Some((idx, _)) = boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.can_split())
            .max_by_key(|(_, b)| b.count)
        else {
            break;
        };
        let vbox = boxes.swap_remove(idx);
        if let Some((a, b)) = vbox.split(&hist) {
            boxes.push(a);
            boxes.push(b);
        } else {
            boxes.push(vbox);
            break;
        }
    }

    // Pass 2: split by population * volume (captures smaller, distinct color pockets).
    guard = 0;
    while boxes.len() < target_boxes && guard < 128 {
        guard += 1;
        let Some((idx, _)) = boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.can_split())
            .max_by_key(|(_, b)| b.count.saturating_mul(b.volume()))
        else {
            break;
        };
        let vbox = boxes.swap_remove(idx);
        if let Some((a, b)) = vbox.split(&hist) {
            boxes.push(a);
            boxes.push(b);
        } else {
            boxes.push(vbox);
            break;
        }
    }

    let mut out: Vec<([u8; 3], u64)> = boxes.into_iter().map(|b| (b.mean_rgb(), b.count)).collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out
}

fn extract_median_cut(pixels: &[[u8; 3]], limit: usize) -> Vec<ExtractedSwatch> {
    let boxes = quantize_mmcq(pixels, (limit + 5).max(10));
    let total = pixels.len().max(1) as f64;
    let mut out = Vec::with_capacity(limit);
    let mut chosen_labs = Vec::with_capacity(limit);

    for (rgb, count) in boxes {
        if out.len() >= limit {
            break;
        }
        let lab = rgb_to_oklab(rgb);
        if is_too_close_oklab(lab, &chosen_labs, 0.04) {
            continue;
        }
        chosen_labs.push(lab);
        let weight = count as f64 / total;
        let label = format!("Cut {} · {}%", out.len() + 1, format_pct(weight));
        out.push(ExtractedSwatch {
            color: rgba_from_u8(rgb),
            label,
            weight,
        });
    }
    out
}

// ── 3. Vibrant (Android Palette API / node-vibrant) ─────────────────────────

#[derive(Clone, Copy)]
struct PaletteTarget {
    name: &'static str,
    min_l: f64,
    target_l: f64,
    max_l: f64,
    min_s: f64,
    target_s: f64,
    max_s: f64,
}

const TARGET_VIBRANT: PaletteTarget = PaletteTarget {
    name: "Vibrant",
    min_l: 0.30,
    target_l: 0.50,
    max_l: 0.70,
    min_s: 0.35,
    target_s: 1.00,
    max_s: 1.00,
};
const TARGET_LIGHT_VIBRANT: PaletteTarget = PaletteTarget {
    name: "Light Vibrant",
    min_l: 0.55,
    target_l: 0.74,
    max_l: 1.00,
    min_s: 0.35,
    target_s: 1.00,
    max_s: 1.00,
};
const TARGET_DARK_VIBRANT: PaletteTarget = PaletteTarget {
    name: "Dark Vibrant",
    min_l: 0.00,
    target_l: 0.26,
    max_l: 0.45,
    min_s: 0.35,
    target_s: 1.00,
    max_s: 1.00,
};
const TARGET_MUTED: PaletteTarget = PaletteTarget {
    name: "Muted",
    min_l: 0.30,
    target_l: 0.50,
    max_l: 0.70,
    min_s: 0.00,
    target_s: 0.30,
    max_s: 0.40,
};
const TARGET_LIGHT_MUTED: PaletteTarget = PaletteTarget {
    name: "Light Muted",
    min_l: 0.55,
    target_l: 0.74,
    max_l: 1.00,
    min_s: 0.00,
    target_s: 0.30,
    max_s: 0.40,
};
const TARGET_DARK_MUTED: PaletteTarget = PaletteTarget {
    name: "Dark Muted",
    min_l: 0.00,
    target_l: 0.26,
    max_l: 0.45,
    min_s: 0.00,
    target_s: 0.30,
    max_s: 0.40,
};

fn extract_vibrant(pixels: &[[u8; 3]], mode: ThemeMode, limit: usize) -> Vec<ExtractedSwatch> {
    let boxes = quantize_mmcq(pixels, 24);
    if boxes.is_empty() {
        return Vec::new();
    }
    let total = pixels.len().max(1) as f64;
    let max_pop = boxes.iter().map(|&(_, c)| c).max().unwrap_or(1).max(1) as f64;
    struct VibrantCandidate {
        rgb: [u8; 3],
        count: u64,
        s: f64,
        l: f64,
        lab: Oklab,
    }
    let candidates: Vec<VibrantCandidate> = boxes
        .into_iter()
        .map(|(rgb, count)| {
            let (_, s, l) = rgb_to_hsl(rgb);
            VibrantCandidate {
                rgb,
                count,
                s,
                l,
                lab: rgb_to_oklab(rgb),
            }
        })
        .collect();

    let targets: [PaletteTarget; 6] = match mode {
        ThemeMode::Dark => [
            TARGET_VIBRANT,
            TARGET_LIGHT_VIBRANT,
            TARGET_MUTED,
            TARGET_LIGHT_MUTED,
            TARGET_DARK_VIBRANT,
            TARGET_DARK_MUTED,
        ],
        ThemeMode::Light => [
            TARGET_VIBRANT,
            TARGET_DARK_VIBRANT,
            TARGET_MUTED,
            TARGET_DARK_MUTED,
            TARGET_LIGHT_VIBRANT,
            TARGET_LIGHT_MUTED,
        ],
    };

    let mut used = vec![false; candidates.len()];
    let mut picked: Vec<Option<usize>> = vec![None; targets.len()];

    // Pass 1: exact Android Palette target window matching.
    for (ti, target) in targets.iter().enumerate() {
        let mut best_idx = None;
        let mut best_score = -1.0f64;
        for (ci, cand) in candidates.iter().enumerate() {
            if used[ci] {
                continue;
            }
            if cand.s < target.min_s
                || cand.s > target.max_s
                || cand.l < target.min_l
                || cand.l > target.max_l
            {
                continue;
            }
            // Android Palette weights: sat=0.24, luma=0.52, population=0.24.
            let sat_score = 0.24 * (1.0 - (cand.s - target.target_s).abs());
            let luma_score = 0.52 * (1.0 - (cand.l - target.target_l).abs());
            let pop_score = 0.24 * (cand.count as f64 / max_pop);
            let score = sat_score + luma_score + pop_score;
            if score > best_score {
                best_score = score;
                best_idx = Some(ci);
            }
        }
        if let Some(ci) = best_idx {
            used[ci] = true;
            picked[ti] = Some(ci);
        }
    }

    let mut out = Vec::with_capacity(limit);
    let mut chosen_labs = Vec::with_capacity(limit);
    for (ti, slot) in picked.iter().enumerate() {
        if out.len() >= limit {
            break;
        }
        if let Some(ci) = *slot {
            let cand = &candidates[ci];
            chosen_labs.push(cand.lab);
            out.push(ExtractedSwatch {
                color: rgba_from_u8(cand.rgb),
                label: targets[ti].name.to_string(),
                weight: cand.count as f64 / total,
            });
        }
    }

    // Pass 2: soft relaxation for unfilled targets so sparse/pastel/dark wallpapers still
    // produce helpful mood choices without repeating identical colors.
    if out.len() < limit {
        for (ti, target) in targets.iter().enumerate() {
            if out.len() >= limit {
                break;
            }
            if picked[ti].is_some() {
                continue;
            }
            let mut best_idx = None;
            let mut best_score = -1.0f64;
            for (ci, cand) in candidates.iter().enumerate() {
                if used[ci] || is_too_close_oklab(cand.lab, &chosen_labs, 0.045) {
                    continue;
                }
                let sat_score = 0.32 * (1.0 - (cand.s - target.target_s).abs()).max(0.0);
                let luma_score = 0.48 * (1.0 - (cand.l - target.target_l).abs()).max(0.0);
                let pop_score = 0.20 * (cand.count as f64 / max_pop);
                let score = sat_score + luma_score + pop_score;
                if score > best_score {
                    best_score = score;
                    best_idx = Some(ci);
                }
            }
            if let Some(ci) = best_idx {
                used[ci] = true;
                let cand = &candidates[ci];
                chosen_labs.push(cand.lab);
                out.push(ExtractedSwatch {
                    color: rgba_from_u8(cand.rgb),
                    label: target.name.to_string(),
                    weight: cand.count as f64 / total,
                });
            }
        }
    }

    out
}

// ── 4. K-Means++ (Perceptual OKLab Dominant Clusters) ───────────────────────

fn extract_kmeans_oklab(pixels: &[[u8; 3]], limit: usize) -> Vec<ExtractedSwatch> {
    let points = histogram_to_weighted_points(pixels, 1024);
    let clusters = run_oklab_kmeans(&points, (limit + 2).min(12), 18);
    let total = pixels.len().max(1) as f64;
    let mut out = Vec::with_capacity(limit);
    let mut chosen_labs = Vec::with_capacity(limit);

    for c in clusters {
        if out.len() >= limit {
            break;
        }
        if is_too_close_oklab(c.lab, &chosen_labs, 0.045) {
            continue;
        }
        chosen_labs.push(c.lab);
        let weight = c.count as f64 / total;
        let label = if out.is_empty() {
            format!("Dominant · {}%", format_pct(weight))
        } else {
            format!("Cluster {} · {}%", out.len() + 1, format_pct(weight))
        };
        out.push(ExtractedSwatch {
            color: rgba_from_u8(c.rgb),
            label,
            weight,
        });
    }
    out
}

// ── 5. Octree (Gervautz–Purgathofer RGB Tree Quantization) ──────────────────

const OCTREE_MAX_DEPTH: usize = 6;

#[derive(Default)]
struct OctreeNode {
    is_leaf: bool,
    r_sum: u64,
    g_sum: u64,
    b_sum: u64,
    count: u64,
    children: [Option<usize>; 8],
}

fn extract_octree(pixels: &[[u8; 3]], limit: usize) -> Vec<ExtractedSwatch> {
    let mut nodes: Vec<OctreeNode> = Vec::with_capacity(4096);
    nodes.push(OctreeNode::default()); // root = 0
    let mut levels: [Vec<usize>; OCTREE_MAX_DEPTH] = Default::default();
    let mut leaf_count = 0usize;
    let target_leaves = (limit * 2 + 4).max(12);

    let reduce_once = |nodes: &mut Vec<OctreeNode>,
                       levels: &mut [Vec<usize>; OCTREE_MAX_DEPTH],
                       leaf_count: &mut usize|
     -> bool {
        for level in (0..OCTREE_MAX_DEPTH).rev() {
            if levels[level].is_empty() {
                continue;
            }
            // Pick the internal node at this deepest level with the fewest accumulated pixels
            // (minimum-error pruning, preserving sharp high-contrast regions).
            let mut best_pos = None;
            let mut best_pixels = u64::MAX;
            for (pos, &node_idx) in levels[level].iter().enumerate() {
                if nodes[node_idx].is_leaf {
                    continue;
                }
                let mut subtotal = 0u64;
                for c in nodes[node_idx].children.into_iter().flatten() {
                    subtotal += nodes[c].count;
                }
                if subtotal < best_pixels {
                    best_pixels = subtotal;
                    best_pos = Some(pos);
                }
            }
            if let Some(pos) = best_pos {
                let node_idx = levels[level].swap_remove(pos);
                let children = nodes[node_idx].children;
                let mut r_sum = 0u64;
                let mut g_sum = 0u64;
                let mut b_sum = 0u64;
                let mut count = 0u64;
                let mut merged = 0usize;
                for c_idx in children.into_iter().flatten() {
                    r_sum += nodes[c_idx].r_sum;
                    g_sum += nodes[c_idx].g_sum;
                    b_sum += nodes[c_idx].b_sum;
                    count += nodes[c_idx].count;
                    if nodes[c_idx].is_leaf {
                        merged += 1;
                    }
                    nodes[c_idx].is_leaf = false;
                    nodes[c_idx].count = 0;
                }
                let node = &mut nodes[node_idx];
                node.children = [None; 8];
                node.is_leaf = true;
                node.r_sum += r_sum;
                node.g_sum += g_sum;
                node.b_sum += b_sum;
                node.count += count;
                *leaf_count = leaf_count.saturating_sub(merged) + 1;
                return true;
            } else {
                levels[level].clear();
            }
        }
        false
    };

    for &[r, g, b] in pixels {
        let mut cur = 0usize;
        for depth in 0..OCTREE_MAX_DEPTH {
            if nodes[cur].is_leaf {
                break;
            }
            let shift = 7 - depth;
            let oct = ((((r >> shift) & 1) << 2) | (((g >> shift) & 1) << 1) | ((b >> shift) & 1))
                as usize;
            let next = if let Some(child_idx) = nodes[cur].children[oct] {
                child_idx
            } else {
                let child_idx = nodes.len();
                let is_leaf = depth + 1 == OCTREE_MAX_DEPTH;
                nodes.push(OctreeNode {
                    is_leaf,
                    ..OctreeNode::default()
                });
                nodes[cur].children[oct] = Some(child_idx);
                if is_leaf {
                    leaf_count += 1;
                } else {
                    levels[depth + 1].push(child_idx);
                }
                child_idx
            };
            cur = next;
        }
        let leaf = &mut nodes[cur];
        leaf.r_sum += u64::from(r);
        leaf.g_sum += u64::from(g);
        leaf.b_sum += u64::from(b);
        leaf.count += 1;

        while leaf_count > target_leaves * 4 {
            if !reduce_once(&mut nodes, &mut levels, &mut leaf_count) {
                break;
            }
        }
    }

    while leaf_count > target_leaves {
        if !reduce_once(&mut nodes, &mut levels, &mut leaf_count) {
            break;
        }
    }

    let total = pixels.len().max(1) as f64;
    let mut leaves: Vec<([u8; 3], u64, Oklab, f64)> = nodes
        .into_iter()
        .filter(|n| n.is_leaf && n.count > 0)
        .map(|n| {
            let c = n.count as f64;
            let rgb = [
                (n.r_sum as f64 / c).round().clamp(0.0, 255.0) as u8,
                (n.g_sum as f64 / c).round().clamp(0.0, 255.0) as u8,
                (n.b_sum as f64 / c).round().clamp(0.0, 255.0) as u8,
            ];
            let lab = rgb_to_oklab(rgb);
            let chroma = oklab_to_oklch(lab).c;
            // Favor substantial nodes while lifting sharp chromatic highlights preserved by the tree.
            let rank = (n.count as f64 / total).powf(0.65) * (0.45 + 3.2 * chroma);
            (rgb, n.count, lab, rank)
        })
        .collect();
    leaves.sort_by(|a, b| b.3.total_cmp(&a.3).then_with(|| b.1.cmp(&a.1)));

    let mut out = Vec::with_capacity(limit);
    let mut chosen_labs = Vec::with_capacity(limit);
    for (rgb, cnt, lab, _) in leaves {
        if out.len() >= limit {
            break;
        }
        if is_too_close_oklab(lab, &chosen_labs, 0.045) {
            continue;
        }
        chosen_labs.push(lab);
        let weight = cnt as f64 / total;
        out.push(ExtractedSwatch {
            color: rgba_from_u8(rgb),
            label: format!("Octree {} · {}%", out.len() + 1, format_pct(weight)),
            weight,
        });
    }
    out
}

// ── 6. Chroma Peaks (Saliency-Weighted Perceptual Hue Histogram) ────────────

fn hue_family_name(hue_deg: f64) -> &'static str {
    let h = hue_deg.rem_euclid(360.0);
    // OKLCH hue angles: ~25° red, ~55° orange, ~85° amber/gold, ~135° green, ~185° teal,
    // ~225° cyan/sky, ~260° azure/cobalt, ~295° violet, ~335° magenta/rose.
    if !(12.0..348.0).contains(&h) {
        "Rose"
    } else if h < 42.0 {
        "Crimson"
    } else if h < 68.0 {
        "Orange"
    } else if h < 95.0 {
        "Amber"
    } else if h < 122.0 {
        "Gold"
    } else if h < 155.0 {
        "Emerald"
    } else if h < 192.0 {
        "Teal"
    } else if h < 228.0 {
        "Cyan"
    } else if h < 262.0 {
        "Azure"
    } else if h < 290.0 {
        "Cobalt"
    } else if h < 320.0 {
        "Violet"
    } else {
        "Magenta"
    }
}

fn extract_chroma_peaks(pixels: &[[u8; 3]], mode: ThemeMode, limit: usize) -> Vec<ExtractedSwatch> {
    const BINS: usize = 72; // 5° per bin
    let mut bin_sal = [0.0f64; BINS];
    let mut bin_count = [0u64; BINS];
    let mut bin_l = [0.0f64; BINS];
    let mut bin_a = [0.0f64; BINS];
    let mut bin_b = [0.0f64; BINS];

    for &rgb in pixels {
        let lab = rgb_to_oklab(rgb);
        let lch = oklab_to_oklch(lab);
        if lch.c < 0.035 || lch.l < 0.12 || lch.l > 0.96 {
            continue;
        }
        // Bell curve peaking near mid-bright tones, strongly amplifying vivid chroma pockets.
        let l_bell = (1.0 - (2.0 * (lch.l - 0.58)).powi(2).min(0.85)).max(0.15);
        let sal = lch.c.powf(2.2) * l_bell;
        let idx = ((lch.h / 5.0).floor() as usize) % BINS;
        bin_sal[idx] += sal;
        bin_count[idx] += 1;
        bin_l[idx] += lab.l * sal;
        bin_a[idx] += lab.a * sal;
        bin_b[idx] += lab.b * sal;
    }

    let mut smooth = [0.0f64; BINS];
    for i in 0..BINS {
        let prev = (i + BINS - 1) % BINS;
        let next = (i + 1) % BINS;
        smooth[i] = 0.25 * bin_sal[prev] + 0.50 * bin_sal[i] + 0.25 * bin_sal[next];
    }

    let mut peaks: Vec<(bool, f64, usize)> = (0..BINS)
        .filter(|&i| bin_sal[i] > 1e-9)
        .map(|i| {
            let prev = (i + BINS - 1) % BINS;
            let next = (i + 1) % BINS;
            let is_local_max = smooth[i] >= smooth[prev] && smooth[i] >= smooth[next];
            (is_local_max, smooth[i], i)
        })
        .collect();
    peaks.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.total_cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    let total = pixels.len().max(1) as f64;
    let mut chosen_hues: Vec<f64> = Vec::with_capacity(limit);
    let mut chosen_labs: Vec<Oklab> = Vec::with_capacity(limit);
    let mut out: Vec<ExtractedSwatch> = Vec::with_capacity(limit);

    for min_hue_gap in [32.0f64, 18.0f64] {
        for &(_, _, idx) in &peaks {
            if out.len() >= limit {
                break;
            }
            let w = bin_sal[idx];
            if w <= 1e-9 {
                continue;
            }
            let mean_lab = Oklab {
                l: bin_l[idx] / w,
                a: bin_a[idx] / w,
                b: bin_b[idx] / w,
            };
            let lch = oklab_to_oklch(mean_lab);
            if chosen_hues
                .iter()
                .any(|&h| hue_diff_deg(h, lch.h) < min_hue_gap)
            {
                continue;
            }
            // Gently keep peak accents legible for the current theme mode while preserving vividness.
            let adapted_l = match mode {
                ThemeMode::Dark => lch.l.clamp(0.62, 0.85),
                ThemeMode::Light => lch.l.clamp(0.36, 0.60),
            };
            let rgb = oklch_to_rgb_gamut_mapped(adapted_l, lch.c.clamp(0.08, 0.26), lch.h);
            let out_lab = rgb_to_oklab(rgb);
            if is_too_close_oklab(out_lab, &chosen_labs, 0.04) {
                continue;
            }
            chosen_hues.push(lch.h);
            chosen_labs.push(out_lab);
            out.push(ExtractedSwatch {
                color: rgba_from_u8(rgb),
                label: format!("{} Peak", hue_family_name(lch.h)),
                weight: bin_count[idx] as f64 / total,
            });
        }
        if out.len() >= limit {
            break;
        }
    }

    // Monochrome fallback: return distinct tonal clusters from the image.
    if out.is_empty() {
        return extract_kmeans_oklab(pixels, limit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_sunset_image() -> Vec<[u8; 3]> {
        let mut pixels = Vec::with_capacity(64 * 64);
        for y in 0..64 {
            for x in 0..64 {
                let px = if y < 22 {
                    // Deep twilight indigo sky
                    [26 + (x % 8) as u8, 34 + (y % 6) as u8, 88 + (y as u8)]
                } else if y < 38 {
                    // Warm amber-coral horizon
                    [236, 118 + ((y - 22) * 3) as u8, 64]
                } else if x > 46 && y > 44 {
                    // Small vivid emerald-teal glow pocket (~5% of image)
                    [28, 208, 176]
                } else {
                    // Dark slate mountain silhouette
                    [34, 42, 52]
                };
                pixels.push(px);
            }
        }
        pixels
    }

    #[test]
    fn algorithm_parse_and_metadata_round_trip() {
        for algo in PaletteAlgorithm::ALL {
            assert_eq!(PaletteAlgorithm::parse(algo.id()), Some(algo));
            assert!(!algo.name().is_empty());
            assert!(!algo.summary().is_empty());
            assert!(!algo.tooltip().is_empty());
        }
        assert_eq!(
            PaletteAlgorithm::parse("color-thief"),
            Some(PaletteAlgorithm::MedianCut)
        );
        assert_eq!(
            PaletteAlgorithm::parse("monet"),
            Some(PaletteAlgorithm::MaterialYou)
        );
        assert_eq!(
            PaletteAlgorithm::parse("k-means"),
            Some(PaletteAlgorithm::KMeans)
        );
        assert_eq!(PaletteAlgorithm::parse("unknown-algo"), None);
    }

    #[test]
    fn all_algorithms_are_deterministic_and_extract_valid_swatches() {
        let pixels = synthetic_sunset_image();
        for algo in PaletteAlgorithm::ALL {
            for mode in [ThemeMode::Dark, ThemeMode::Light] {
                let first = extract_palette_from_rgb(&pixels, algo, mode, 6);
                let second = extract_palette_from_rgb(&pixels, algo, mode, 6);
                assert_eq!(first, second, "{algo:?} must be 100% deterministic");
                assert!(
                    !first.is_empty() && first.len() <= 6,
                    "{algo:?} ({mode:?}) returned {} swatches",
                    first.len()
                );
                for sw in &first {
                    assert!(!sw.label.is_empty());
                    assert!(sw.color.r.is_finite() && (0.0..=1.0).contains(&sw.color.r));
                    assert!(sw.color.g.is_finite() && (0.0..=1.0).contains(&sw.color.g));
                    assert!(sw.color.b.is_finite() && (0.0..=1.0).contains(&sw.color.b));
                }
            }
        }
    }

    #[test]
    fn material_you_adapts_luminance_between_dark_and_light_modes() {
        let pixels = synthetic_sunset_image();
        let dark =
            extract_palette_from_rgb(&pixels, PaletteAlgorithm::MaterialYou, ThemeMode::Dark, 6);
        let light =
            extract_palette_from_rgb(&pixels, PaletteAlgorithm::MaterialYou, ThemeMode::Light, 6);
        assert!(!dark.is_empty() && !light.is_empty());
        let dark_l = rgb_to_oklab(dark[0].color.to_rgb_u8().into()).l;
        let light_l = rgb_to_oklab(light[0].color.to_rgb_u8().into()).l;
        assert!(
            dark_l > light_l + 0.10,
            "Material You Dark primary (L={dark_l:.2}) should be brighter than Light primary (L={light_l:.2})"
        );
    }

    #[test]
    fn vibrant_returns_named_android_palette_profiles() {
        let pixels = synthetic_sunset_image();
        let swatches =
            extract_palette_from_rgb(&pixels, PaletteAlgorithm::Vibrant, ThemeMode::Dark, 6);
        assert!(swatches.len() >= 3);
        let known = [
            "Vibrant",
            "Light Vibrant",
            "Dark Vibrant",
            "Muted",
            "Light Muted",
            "Dark Muted",
        ];
        for sw in &swatches {
            assert!(
                known.contains(&sw.label.as_str()),
                "unexpected Vibrant swatch label: {}",
                sw.label
            );
        }
    }

    #[test]
    fn chroma_peaks_surfaces_small_vivid_accent_pocket() {
        let pixels = synthetic_sunset_image();
        let peaks =
            extract_palette_from_rgb(&pixels, PaletteAlgorithm::ChromaPeaks, ThemeMode::Dark, 6);
        // Should surface BOTH the warm coral/orange horizon AND the small emerald-teal pocket!
        let has_warm = peaks.iter().any(|s| {
            let (r, _g, b) = s.color.to_rgb_u8();
            r > 180 && b < 140
        });
        let has_teal = peaks.iter().any(|s| {
            let (r, g, b) = s.color.to_rgb_u8();
            g > 150 && b > 120 && r < 140
        });
        assert!(has_warm, "Chroma Peaks missed warm horizon: {peaks:?}");
        assert!(has_teal, "Chroma Peaks missed vivid teal pocket: {peaks:?}");
    }

    #[test]
    fn handles_edge_cases_empty_solid_and_grayscale_gracefully() {
        assert!(
            extract_palette_from_rgb(&[], PaletteAlgorithm::MaterialYou, ThemeMode::Dark, 6)
                .is_empty()
        );

        let solid_blue = vec![[32u8, 110u8, 220u8]; 100];
        let monochrome = (0..100u8)
            .map(|i| [i * 2, i * 2, i * 2])
            .collect::<Vec<_>>();
        let single_px = vec![[200u8, 80u8, 120u8]];

        for algo in PaletteAlgorithm::ALL {
            assert!(
                !extract_palette_from_rgb(&solid_blue, algo, ThemeMode::Dark, 6).is_empty(),
                "{algo:?} failed on solid blue"
            );
            assert!(
                !extract_palette_from_rgb(&monochrome, algo, ThemeMode::Dark, 6).is_empty(),
                "{algo:?} failed on monochrome gradient"
            );
            assert!(
                !extract_palette_from_rgb(&single_px, algo, ThemeMode::Light, 6).is_empty(),
                "{algo:?} failed on 1-pixel input"
            );
        }
    }

    #[test]
    fn sample_image_buffer_handles_rgba_rowstride_and_downsampling() {
        // 4×4 RGBA image with padded rowstride (20 bytes/row instead of 16)
        let mut buf = vec![0u8; 4 * 20];
        for y in 0..4 {
            for x in 0..4 {
                let off = y * 20 + x * 4;
                buf[off] = (x * 60) as u8;
                buf[off + 1] = (y * 60) as u8;
                buf[off + 2] = 180;
                buf[off + 3] = if x == 0 { 0 } else { 255 }; // col 0 is transparent
            }
        }
        let sampled = sample_image_buffer(&buf, 4, 4, 20, 4, 100);
        assert_eq!(sampled.len(), 12, "transparent pixels must be skipped");
        assert!(sampled.iter().all(|px| px[0] >= 60 && px[2] == 180));

        // Invalid dimensions/bounds fail safely without panicking.
        assert!(sample_image_buffer(&buf, 0, 4, 20, 4, 100).is_empty());
        assert!(sample_image_buffer(&buf, 4, 4, 10, 4, 100).is_empty());
        assert!(sample_image_buffer(&buf[..10], 4, 4, 20, 4, 100).is_empty());
    }

    #[test]
    fn oklab_roundtrip_preserves_srgb_colors() {
        for rgb in [
            [0, 0, 0],
            [255, 255, 255],
            [68, 153, 255],
            [237, 31, 77],
            [148, 234, 153],
            [128, 128, 128],
        ] {
            let back = oklab_to_rgb(rgb_to_oklab(rgb));
            for ch in 0..3 {
                assert!(
                    (i16::from(rgb[ch]) - i16::from(back[ch])).abs() <= 1,
                    "OKLab roundtrip drift for {rgb:?} -> {back:?}"
                );
            }
        }
    }

    #[test]
    fn aspect_fill_pixel_mapping_handles_center_crop_and_bounds() {
        // 200×100 image drawn into 100×100 square -> scale = 1.0, horizontally cropped [50..150)
        assert_eq!(
            aspect_fill_pixel_at(100.0, 100.0, 200, 100, 0.0, 0.0),
            Some((50, 0))
        );
        assert_eq!(
            aspect_fill_pixel_at(100.0, 100.0, 200, 100, 50.0, 50.0),
            Some((100, 50))
        );
        assert_eq!(
            aspect_fill_pixel_at(100.0, 100.0, 200, 100, 99.9, 99.9),
            Some((149, 99))
        );
        assert_eq!(aspect_fill_pixel_at(0.0, 100.0, 200, 100, 10.0, 10.0), None);
        assert_eq!(aspect_fill_pixel_at(100.0, 100.0, 0, 100, 10.0, 10.0), None);
    }
}
