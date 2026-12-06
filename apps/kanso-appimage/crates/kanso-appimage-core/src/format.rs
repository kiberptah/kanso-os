//! Deterministic identifiers, slugification, image magic detection, and formatting helpers.

use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Svg,
    Jpeg,
    Webp,
    Ico,
    Xpm,
}

impl ImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Svg => "svg",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Ico => "ico",
            Self::Xpm => "xpm",
        }
    }
}

/// Detects supported desktop icon image formats from raw bytes (zero reliance on filename).
pub fn detect_image_format(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.len() >= 8 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        return Some(ImageFormat::Png);
    }
    if bytes.len() >= 3 && bytes[..3] == [0xFF, 0xD8, 0xFF] {
        return Some(ImageFormat::Jpeg);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImageFormat::Webp);
    }
    if bytes.len() >= 4 && bytes[..4] == [0x00, 0x00, 0x01, 0x00] {
        return Some(ImageFormat::Ico);
    }

    // Text-based image formats (SVG, XPM): inspect up to the first 1024 bytes safely.
    let head = std::str::from_utf8(&bytes[..bytes.len().min(1024)]).ok()?;
    let trimmed = head.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with("<svg")
        || (trimmed.starts_with("<?xml") && head.to_ascii_lowercase().contains("<svg"))
        || (trimmed.starts_with("<!DOCTYPE svg") || trimmed.starts_with("<!doctype svg"))
        || trimmed.starts_with("<!--") && head.to_ascii_lowercase().contains("<svg")
    {
        return Some(ImageFormat::Svg);
    }
    if trimmed.starts_with("/* XPM */") {
        return Some(ImageFormat::Xpm);
    }
    None
}

/// Converts arbitrary text into a lowercase ASCII hyphenated slug suitable for filenames/IDs.
pub fn slugify(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.len() > 40 {
        out.truncate(40);
        while out.ends_with('-') {
            out.pop();
        }
    }
    if out.is_empty() {
        "app".to_string()
    } else {
        out
    }
}

/// Strips trailing version/arch tokens from a filename stem so `Obsidian-1.8.0-x86_64` -> `obsidian`.
pub fn strip_filename_version(stem: &str) -> String {
    let mut base = stem.trim().to_string();
    // Strip repeated `.appimage` suffix if present
    while base.to_ascii_lowercase().ends_with(".appimage") {
        let new_len = base.len() - ".appimage".len();
        base.truncate(new_len);
    }

    let tokens: Vec<&str> = base
        .split(['-', '_', ' '])
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return "app".to_string();
    }

    let mut end = tokens.len();
    while end > 1 {
        let tok = tokens[end - 1].to_ascii_lowercase();
        let is_arch = matches!(
            tok.as_str(),
            "x86"
                | "64"
                | "x86_64"
                | "amd64"
                | "x64"
                | "aarch64"
                | "arm64"
                | "linux"
                | "gnu"
                | "appimage"
                | "portable"
        );
        let is_version = tok
            .trim_start_matches('v')
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit())
            && tok
                .trim_start_matches('v')
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '+');
        if is_arch || is_version {
            end -= 1;
        } else {
            break;
        }
    }

    slugify(&tokens[..end].join("-"))
}

/// Computes a short 8-hex-character SHA-256 prefix.
pub fn short_hash_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    format!(
        "{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    )
}

/// Builds a deterministic Kanso AppImage ID (`<slug>-<8hex>`) from the normalized app identity key.
pub fn deterministic_app_id(app_key: &str) -> String {
    let normalized = app_key.trim().to_ascii_lowercase();
    let slug = slugify(&normalized);
    let hash = short_hash_hex(normalized.as_bytes());
    format!("{slug}-{hash}")
}

/// Sanitizes a filename for placement inside `~/Applications/`.
pub fn sanitize_storage_filename(raw_name: &str) -> String {
    let trimmed = raw_name.trim();
    let mut cleaned: String = trimmed
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c == '\0' || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    while cleaned.starts_with('.') {
        cleaned.remove(0);
    }
    if cleaned.is_empty() {
        cleaned = "Application.AppImage".to_string();
    }
    if !cleaned.to_ascii_lowercase().ends_with(".appimage") {
        cleaned.push_str(".AppImage");
    }
    cleaned
}

/// Formats a byte count in human-readable IEC/SI units (`118.4 MB`, `940 KB`, etc.).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_png_and_svg_magic() {
        assert_eq!(
            detect_image_format(b"\x89PNG\r\n\x1a\n\x00\x00"),
            Some(ImageFormat::Png)
        );
        assert_eq!(
            detect_image_format(b"<?xml version=\"1.0\"?><svg viewBox=\"0 0 24 24\"></svg>"),
            Some(ImageFormat::Svg)
        );
        assert_eq!(detect_image_format(b"not an image"), None);
    }

    #[test]
    fn strips_version_and_arch_for_stable_upgrade_keys() {
        assert_eq!(strip_filename_version("Obsidian-1.7.4-x86_64"), "obsidian");
        assert_eq!(strip_filename_version("Obsidian-1.8.0-amd64"), "obsidian");
        assert_eq!(
            strip_filename_version("FreeCAD_0.21.2-Linux-x86_64"),
            "freecad"
        );
        assert_eq!(
            deterministic_app_id("obsidian"),
            deterministic_app_id("OBSIDIAN")
        );
    }

    #[test]
    fn sanitizes_storage_filenames() {
        assert_eq!(
            sanitize_storage_filename("Obsidian-1.8.AppImage"),
            "Obsidian-1.8.AppImage"
        );
        assert_eq!(
            sanitize_storage_filename("..secret/app"),
            "secret-app.AppImage"
        );
    }

    #[test]
    fn formats_byte_sizes() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "2 KB");
        assert_eq!(format_bytes(10 * 1024 * 1024), "10.0 MB");
    }
}
