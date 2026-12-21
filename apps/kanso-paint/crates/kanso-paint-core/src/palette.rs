//! Paint colors are unassociated RGBA. Theme changes never alter them.
use crate::{files, Color, Content, Document};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_COLORS: usize = 1024;
const MAX_FILE: u64 = 8 * 1024 * 1024;

pub fn hex(c: Color) -> String {
    let [r, g, b, a] = c;
    let mut s = format!("#{r:02X}{g:02X}{b:02X}");
    if a < 255 {
        s.push_str(&format!("{a:02X}"))
    }
    s
}

pub fn parse_hex(s: &str) -> Option<Color> {
    let s = s.trim().strip_prefix('#').unwrap_or(s.trim());
    let mut c = [255; 4];
    if !s.is_ascii() || !matches!(s.len(), 3 | 4 | 6 | 8) {
        return None;
    }
    let step = if s.len() < 5 { 1 } else { 2 };
    for (i, index) in (0..s.len()).step_by(step).enumerate() {
        let part = &s[index..index + step];
        if !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        c[i] = u8::from_str_radix(part, 16).ok()? * if step == 1 { 17 } else { 1 };
    }
    Some(c)
}

/// Keep the previous hue while editing gray, where hue is undefined.
pub fn hsv(c: Color, previous_hue: f64) -> [f64; 3] {
    let [r, g, b, _] = c.map(|channel| f64::from(channel) / 255.);
    let value = r.max(g).max(b);
    let delta = value - r.min(g).min(b);
    if delta == 0. {
        return [previous_hue, 0., value];
    }
    let sector = if r == value {
        (g - b) / delta
    } else if g == value {
        (b - r) / delta + 2.
    } else {
        (r - g) / delta + 4.
    };
    [(sector / 6.).rem_euclid(1.), delta / value, value]
}

pub fn rgb([h, s, v]: [f64; 3], alpha: u8) -> Color {
    let basis = h.rem_euclid(1.) * 6.;
    let chan = |offset: f64| {
        let t = (basis + offset) % 6.;
        (255. * v * (1. - s * t.min(4. - t).clamp(0., 1.))).round() as u8
    };
    [chan(5.), chan(3.), chan(1.), alpha]
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Swatch {
    pub name: String,
    pub color: Color,
}
impl Swatch {
    pub fn plain(color: Color) -> Self {
        Self {
            name: hex(color),
            color,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Palette {
    pub name: String,
    pub colors: Vec<Swatch>,
}

fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let mut bytes = vec![];
    let file = File::open(path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Choose a palette file.".into());
    }
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_FILE {
        return Err("Palette file exceeds 8 MiB.".into());
    }
    Ok(bytes)
}

fn valid_name(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control) && s.chars().count() <= 128
}

impl Palette {
    pub fn new(name: &str, colors: impl IntoIterator<Item = Color>) -> Self {
        Self {
            name: name.into(),
            colors: colors
                .into_iter()
                .take(MAX_COLORS)
                .map(Swatch::plain)
                .collect(),
        }
    }
    fn validate(&self) -> Result<(), String> {
        if !valid_name(&self.name) || self.colors.iter().any(|s| !valid_name(&s.name)) {
            return Err("Use a palette or swatch name between 1 and 128 characters.".into());
        }
        if self.colors.len() > MAX_COLORS {
            return Err(format!("A palette can hold {MAX_COLORS} colors."));
        }
        Ok(())
    }
    pub fn import(path: &Path) -> Result<Self, String> {
        let bytes = read_file(path)?;
        let palette = if bytes.starts_with(b"GIMP Palette") {
            let mut pal = Self::new("Imported", []);
            let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
            for line in text.lines().skip(1).map(str::trim) {
                if line.is_empty() || line.starts_with('#') || line.starts_with("Columns:") {
                    continue;
                }
                if let Some(name) = line.strip_prefix("Name:") {
                    pal.name = name.trim().to_string();
                    continue;
                }
                let mut fields = line.split_whitespace();
                let mut color = [255; 4];
                for channel in &mut color[..3] {
                    *channel = fields
                        .next()
                        .and_then(|s| s.parse().ok())
                        .ok_or("Invalid GIMP palette color.")?;
                }
                let name = fields.collect::<Vec<_>>().join(" ");
                pal.colors.push(if name.is_empty() {
                    Swatch::plain(color)
                } else {
                    Swatch { name, color }
                });
                if pal.colors.len() > MAX_COLORS {
                    return Err("Palette has too many colors.".into());
                }
            }
            pal
        } else {
            serde_json::from_slice(&bytes)
                .map_err(|e| format!("Choose a Paint JSON or GIMP palette. {e}"))?
        };
        palette.validate()?;
        Ok(palette)
    }
    pub fn export(&self, path: &Path, mode: files::WriteMode) -> Result<PathBuf, String> {
        self.validate()?;
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        files::write_palette(path, &bytes, mode)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Library {
    pub palettes: Vec<Palette>,
    pub active: usize,
    pub recent: Vec<Color>,
}
impl Default for Library {
    fn default() -> Self {
        Self {
            palettes: vec![
                Palette::new(
                    "Coast",
                    [
                        [255, 152, 102, 255],
                        [255, 214, 127, 255],
                        [255, 235, 210, 255],
                        [162, 221, 211, 255],
                        [135, 201, 235, 255],
                        [207, 183, 242, 255],
                        [30, 45, 62, 255],
                        [255; 4],
                    ],
                ),
                Palette::new(
                    "Essentials",
                    [
                        [0, 0, 0, 255],
                        [120, 120, 120, 255],
                        [255; 4],
                        [237, 59, 56, 255],
                        [249, 169, 32, 255],
                        [78, 182, 105, 255],
                        [57, 114, 242, 255],
                        [185, 79, 231, 255],
                    ],
                ),
            ],
            active: 0,
            recent: vec![],
        }
    }
}

impl Library {
    pub fn load(path: &Path) -> Result<Self, String> {
        let bytes = read_file(path)?;
        let lib: Self = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        lib.validate()?;
        Ok(lib)
    }
    fn validate(&self) -> Result<(), String> {
        if self.active >= self.palettes.len() || self.recent.len() > 64 {
            return Err("Invalid active palette or recent list.".into());
        }
        let mut names = HashSet::new();
        for p in &self.palettes {
            p.validate()?;
            if !names.insert(&p.name) || p.name == "Recent" || p.name == "Document" {
                return Err("Choose a unique palette name.".into());
            }
        }
        Ok(())
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        let data = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        if data.len() as u64 > MAX_FILE {
            return Err("The palette library exceeds 8 MiB.".into());
        }
        files::write_settings(path, &data)
    }
    pub fn active_mut(&mut self) -> &mut Palette {
        &mut self.palettes[self.active]
    }
    pub fn remember(&mut self, color: Color) {
        self.recent.retain(|&c| c != color);
        self.recent.insert(0, color);
        self.recent.truncate(64);
    }
}

pub fn document(doc: &Document) -> Palette {
    let mut colors = HashSet::new();
    let items = doc
        .layers
        .iter()
        .flat_map(|l| &l.objects)
        .flat_map(|obj| match &obj.kind {
            Content::Pixels(_) => [None, None],
            Content::Text { .. } => [Some(obj.color), None],
            Content::Shape { fill, stroke, .. } => [*fill, *stroke],
        })
        .flatten()
        .filter(|&c| colors.insert(c));
    Palette::new("Document", items)
}

/// Sample visible colors in quantized RGB bins and retain each bin's
/// mean. Transparent pixels do not contribute a hidden background color.
pub fn extract(image: &image::RgbaImage) -> Vec<Color> {
    let mut bins = [[0u64; 4]; 512];
    let step = (image.as_raw().len() / 4 / 100_000).max(1);
    for p in image.pixels().step_by(step) {
        let [r, g, b, a] = p.0;
        if a < 16 {
            continue;
        }
        let idx = usize::from(r >> 5) * 64 + usize::from(g >> 5) * 8 + usize::from(b >> 5);
        for (sum, channel) in bins[idx].iter_mut().zip([r, g, b, 1]) {
            *sum += u64::from(channel) * u64::from(a)
        }
    }
    bins.sort_by_key(|bin| std::cmp::Reverse(bin[3]));
    bins.into_iter()
        .take(16)
        .take_while(|bin| bin[3] != 0)
        .map(|[r, g, b, n]| [(r / n) as u8, (g / n) as u8, (b / n) as u8, 255])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rgba_and_hsv_round_trip() {
        for c in [
            [255, 0, 0, 255],
            [0, 255, 0, 16],
            [0, 0, 255, 88],
            [34, 12, 211, 0],
            [0; 4],
            [120, 120, 120, 255],
        ] {
            assert_eq!(parse_hex(&hex(c)), Some(c));
            assert_eq!(rgb(hsv(c, 0.3), c[3]), c)
        }
        assert_eq!(parse_hex("#123a"), Some([17, 34, 51, 170]));
        assert!(parse_hex("123💛4").is_none());
        assert_eq!(hsv([0; 4], 0.25)[0], 0.25);
    }

    #[test]
    fn saved_palettes_and_recents_are_validated_and_persistent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kanso-paint/palettes.json");
        let mut lib = Library {
            active: 1,
            ..Library::default()
        };
        lib.active_mut().colors.push(Swatch::plain([10; 4]));
        lib.remember([0; 4]);
        lib.remember([255; 4]);
        lib.remember([0; 4]);
        assert_eq!(lib.recent.len(), 2);
        lib.save(&path).unwrap();
        assert_eq!(Library::load(&path).unwrap(), lib);
        lib.active_mut().name = "Coast".into();
        assert!(lib.save(&path).is_err());
        assert_eq!(Library::load(&path).unwrap().active, 1);
    }

    #[test]
    fn gimp_import_and_json_export_preserve_swatch_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("colors.gpl");
        std::fs::write(
            &path,
            "GIMP Palette\nName: Night\nColumns: 4\n# comment\n17 26 42 Midnight blue",
        )
        .unwrap();
        let mut pal = Palette::import(&path).unwrap();
        assert_eq!(pal.colors[0].name, "Midnight blue");
        pal.colors[0].color[3] = 50;
        let dest = pal
            .export(&path.with_extension("json"), files::WriteMode::New)
            .unwrap();
        assert_eq!(Palette::import(&dest).unwrap(), pal);
    }
}
