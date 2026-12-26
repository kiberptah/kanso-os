//! A selection is local to one recording and one physical output.
use crate::sources::{query, Sources};
use anyhow::{ensure, Context, Result};
use std::sync::atomic::AtomicBool;

#[derive(Clone, Debug)]
pub struct Region {
    pub display: String,
    pub gif: bool,
    // Global logical coordinates for positioning the controls, independent of encoding scale.
    pub logical: [i32; 4],
    pub bounds: [u32; 6],
}

impl Region {
    pub fn pick(gif: bool, cancelled: &AtomicBool) -> Result<Option<Self>> {
        let Some(pick) = crate::export::select_area(cancelled, "%x %y %w %h")? else {
            return Ok(None);
        };
        let rect: Vec<i64> = pick
            .split_whitespace()
            .map(str::parse)
            .collect::<Result<_, _>>()?;
        let rect = rect.try_into().ok().context("Invalid region")?;
        let outputs = query("window-rules/list-outputs").context("Cannot locate displays")?;
        let sources = Sources::load()?;
        for output in outputs.as_array().context("Invalid display layout")? {
            let Some(source) = sources.outputs.iter().find(|s| output["name"] == s.name) else {
                continue;
            };
            let g = &output["geometry"];
            let layout = ["x", "y", "width", "height"]
                .map(|k| g[k].as_f64().unwrap_or_default().round() as i64);
            if let Some(bounds) = pixels(rect, layout, source.width, source.height) {
                let [_, _, w, h, ..] = bounds;
                ensure!(
                    w >= 2 && h >= 2 && w <= 8192 && h <= 8192,
                    "Select a region between 2 and 8192 pixels per side"
                );
                return Ok(Some(Self {
                    display: source.name.clone(),
                    gif,
                    logical: rect.map(|n| n as i32),
                    bounds,
                }));
            }
        }
        anyhow::bail!("Select a region entirely within one display")
    }

    pub fn video(
        &self,
        (max_w, max_h, fps): (u32, u32, u32),
        gif_quality: usize,
    ) -> (u32, u32, u32) {
        let [_, _, w, h, ..] = self.bounds;
        if self.gif {
            return match gif_quality {
                0 => (w / 2, h / 2, 10),
                1 => (w, h, 10),
                _ => (w, h, 20),
            };
        }
        let scale = (max_w as f64 / w as f64)
            .min(max_h as f64 / h as f64)
            .min(1.);
        let even = |n| ((n as f64 * scale) as u32 & !1).max(2);
        (even(w), even(h), fps)
    }
}

fn pixels(
    [x, y, w, h]: [i64; 4],
    [left, top, width, height]: [i64; 4],
    pw: u32,
    ph: u32,
) -> Option<[u32; 6]> {
    let (x, y) = (x - left, y - top);
    if x < 0 || y < 0 || w <= 0 || h <= 0 || x + w > width || y + h > height {
        return None;
    }
    // Round the two edges inward so no adjacent pixels enter the recording.
    let axis = |start: i64, len: i64, total: i64, size: u32| {
        let first = (start * size as i64 + total - 1) / total;
        (
            first as u32,
            (((start + len) * size as i64 / total) - first).max(0) as u32,
        )
    };
    let (x, w) = axis(x, w, width, pw);
    let (y, h) = axis(y, h, height, ph);
    Some([x, y, w, h, pw, ph])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scaled_negative_origin_and_cross_display() {
        let display = [-1280, 0, 1280, 720];
        assert_eq!(
            pixels([-1279, 2, 101, 100], display, 1920, 1080),
            Some([2, 3, 151, 150, 1920, 1080])
        );
        assert!(pixels([-10, 0, 15, 20], display, 1920, 1080).is_none());
    }
    #[test]
    fn native_gif_and_bounded_video() {
        let mut r = Region {
            display: String::new(),
            gif: true,
            logical: [0, 0, 2001, 1001],
            bounds: [0, 0, 2001, 1001, 3840, 2160],
        };
        assert_eq!(r.video((1280, 720, 30), 2), (2001, 1001, 20));
        r.gif = false;
        assert_eq!(r.video((1280, 720, 30), 2), (1280, 640, 30));
    }
}
