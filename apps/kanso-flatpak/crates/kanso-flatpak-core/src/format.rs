//! Image magic detection, byte formatting, URI/app-ID validation, and display helpers.

use std::path::PathBuf;

/// Magic header of a Flatpak single-file bundle (`flatpak\0\x01\0\x89\xe5`).
pub const FLATPAK_BUNDLE_MAGIC: &[u8; 12] = b"flatpak\x00\x01\x00\x89\xe5";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Svg,
    Jpeg,
    Webp,
    Ico,
}

impl ImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Svg => "svg",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Ico => "ico",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LoadedIcon {
    pub bytes: Vec<u8>,
    pub format: ImageFormat,
    pub source: String,
}

/// Detects supported desktop icon image formats from raw bytes.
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

    let head = std::str::from_utf8(&bytes[..bytes.len().min(1024)]).ok()?;
    let trimmed = head.trim_start_matches('\u{feff}').trim_start();
    let lower = head.to_ascii_lowercase();
    if trimmed.starts_with("<svg")
        || (trimmed.starts_with("<?xml") && lower.contains("<svg"))
        || trimmed.starts_with("<!DOCTYPE svg")
        || trimmed.starts_with("<!doctype svg")
        || (trimmed.starts_with("<!--") && lower.contains("<svg"))
    {
        return Some(ImageFormat::Svg);
    }
    None
}

/// Formats a byte count in human-readable units (`118.4 MB`, `940 KB`, etc.).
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

/// Validates a Flatpak / AppStream reverse-DNS application ID (e.g., `com.discordapp.Discord`).
pub fn is_valid_app_id(id: &str) -> bool {
    let trimmed = id.trim();
    if trimmed.len() < 3 || trimmed.len() > 255 {
        return false;
    }
    let parts: Vec<&str> = trimmed.split('.').collect();
    if parts.len() < 2 {
        return false;
    }
    parts.iter().all(|part| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            && part
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    })
}

/// Validates a Flatpak remote name (e.g., `flathub`, `flathub-beta`).
pub fn is_valid_remote_name(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 64
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        && trimmed
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
}

/// Converts arbitrary text into a lowercase Flatpak remote slug.
pub fn slugify_remote_name(raw: &str) -> String {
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
        "custom-remote".to_string()
    } else {
        out
    }
}

/// Produces a friendly fallback app name from a reverse-DNS Flatpak ID.
/// e.g. `com.discordapp.Discord` -> `Discord`, `org.telegram.desktop` -> `Telegram`.
pub fn pretty_name_from_app_id(app_id: &str) -> String {
    let segments: Vec<&str> = app_id.split('.').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return app_id.to_string();
    }
    let mut candidate = *segments.last().unwrap_or(&app_id);
    if segments.len() >= 3
        && matches!(
            candidate.to_ascii_lowercase().as_str(),
            "desktop" | "app" | "client" | "gui" | "linux"
        )
    {
        candidate = segments[segments.len() - 2];
    }
    let spaced = candidate.replace(['_', '-'], " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {
            format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
        }
        _ => spaced,
    }
}

/// Returns true if a remote URL points to Flathub (`dl.flathub.org` or `flathub.org`).
pub fn is_flathub_url(url: &str) -> bool {
    let Some(host) = extract_https_host(url) else {
        return false;
    };
    host.eq_ignore_ascii_case("dl.flathub.org")
        || host.eq_ignore_ascii_case("flathub.org")
        || host.eq_ignore_ascii_case("beta.flathub.org")
}

/// Validates a strict HTTPS URL (no control characters, whitespace, or credentials) and returns its host.
pub fn extract_https_host(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
        || trimmed.len() > 2048
    {
        return None;
    }
    let rest = trimmed.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = if authority.starts_with('[') {
        // IPv6 literal not expected for public Flatpak remotes
        return None;
    } else {
        authority.split(':').next().unwrap_or("")
    };
    if host.is_empty() || !host.contains('.') || host.starts_with('.') || host.ends_with('.') {
        return None;
    }
    if !host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
    {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

/// Normalizes a Flatpak repo URL for comparison (lowercase host, trimmed trailing slashes).
pub fn normalize_repo_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_ascii_lowercase()
}

/// Decodes a `file://` URI into a local filesystem path (supports percent-encoded UTF-8).
pub fn parse_file_uri(input: &str) -> Option<PathBuf> {
    let rest = input
        .strip_prefix("file://localhost/")
        .map(|p| format!("/{p}"))
        .or_else(|| input.strip_prefix("file:///").map(|p| format!("/{p}")))?;
    let path_part = rest.split(['?', '#']).next().unwrap_or(&rest);
    let decoded = percent_decode(path_part)?;
    Some(PathBuf::from(decoded))
}

fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Parses an `appstream://` or `appstream:` URI into a validated reverse-DNS AppStream ID.
///
/// Preserves legitimate `.desktop` app IDs like `org.telegram.desktop` while normalizing
/// double suffixes like `org.telegram.desktop.desktop` -> `org.telegram.desktop`.
pub fn parse_appstream_uri(input: &str) -> Result<String, String> {
    let trimmed = input.trim();
    let rest = trimmed
        .strip_prefix("appstream://")
        .or_else(|| trimmed.strip_prefix("appstream:"))
        .ok_or_else(|| format!("Not an appstream:// URI: '{trimmed}'"))?;
    let cleaned = rest
        .trim_start_matches('/')
        .split(['?', '#', '/'])
        .next()
        .unwrap_or("")
        .trim();
    let app_id = if cleaned.ends_with(".desktop.desktop") {
        cleaned.strip_suffix(".desktop").unwrap_or(cleaned)
    } else {
        cleaned
    };
    if !is_valid_app_id(app_id) {
        return Err(format!("Invalid AppStream application ID: '{cleaned}'"));
    }
    Ok(app_id.to_string())
}

/// Parses a `flatpak+https://` URI into a validated strict `https://` URL.
pub fn parse_flatpak_https_uri(input: &str) -> Result<String, String> {
    let trimmed = input.trim();
    if trimmed.to_ascii_lowercase().starts_with("flatpak+http://") {
        return Err(
            "Insecure flatpak+http:// links are blocked for security. Use flatpak+https:// instead."
                .to_string(),
        );
    }
    let https_url = if let Some(rest) = trimmed.strip_prefix("flatpak+") {
        rest.to_string()
    } else if let Some(rest) = trimmed
        .get(..8)
        .filter(|p| p.eq_ignore_ascii_case("flatpak+"))
        .map(|_| &trimmed[8..])
    {
        rest.to_string()
    } else {
        return Err(format!("Not a flatpak+https:// URI: '{trimmed}'"));
    };

    if extract_https_host(&https_url).is_none() {
        return Err(format!("Invalid or non-HTTPS Flatpak link: '{trimmed}'"));
    }
    Ok(https_url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_app_ids_and_remote_names() {
        assert!(is_valid_app_id("com.discordapp.Discord"));
        assert!(is_valid_app_id("org.desktop_plus.desktop-plus"));
        assert!(!is_valid_app_id("discord"));
        assert!(!is_valid_app_id("../evil.App"));
        assert!(!is_valid_app_id("com.foo..Bar"));
        assert!(is_valid_remote_name("flathub"));
        assert!(is_valid_remote_name("flathub-beta"));
        assert!(!is_valid_remote_name("-bad"));
    }

    #[test]
    fn parses_flatpak_https_and_rejects_http() {
        let url = parse_flatpak_https_uri(
            "flatpak+https://dl.flathub.org/repo/appstream/com.discordapp.Discord.flatpakref",
        )
        .expect("valid flatpak+https");
        assert_eq!(
            url,
            "https://dl.flathub.org/repo/appstream/com.discordapp.Discord.flatpakref"
        );
        assert!(is_flathub_url(&url));

        assert!(parse_flatpak_https_uri("flatpak+http://dl.flathub.org/a.flatpakref").is_err());
        assert!(parse_flatpak_https_uri("flatpak+https://user:pass@evil.example/a").is_err());
    }

    #[test]
    fn parses_appstream_and_file_uris() {
        assert_eq!(
            parse_appstream_uri("appstream://com.discordapp.Discord").unwrap(),
            "com.discordapp.Discord"
        );
        assert_eq!(
            parse_appstream_uri("appstream://org.telegram.desktop").unwrap(),
            "org.telegram.desktop"
        );
        assert_eq!(
            parse_appstream_uri("appstream:org.telegram.desktop.desktop?foo=1").unwrap(),
            "org.telegram.desktop"
        );
        assert!(parse_appstream_uri("appstream://../etc/passwd").is_err());

        assert_eq!(
            parse_file_uri("file:///home/test/Downloads/My%20App.flatpakref"),
            Some(PathBuf::from("/home/test/Downloads/My App.flatpakref"))
        );
    }

    #[test]
    fn generates_pretty_fallback_names() {
        assert_eq!(pretty_name_from_app_id("com.discordapp.Discord"), "Discord");
        assert_eq!(pretty_name_from_app_id("org.telegram.desktop"), "Telegram");
        assert_eq!(
            pretty_name_from_app_id("org.desktop_plus.desktop-plus"),
            "Desktop plus"
        );
    }

    #[test]
    fn detects_image_magic_bytes() {
        assert_eq!(
            detect_image_format(b"\x89PNG\r\n\x1a\n0000"),
            Some(ImageFormat::Png)
        );
        assert_eq!(
            detect_image_format(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"),
            Some(ImageFormat::Svg)
        );
        assert_eq!(detect_image_format(b"<html>not an icon</html>"), None);
    }
}
