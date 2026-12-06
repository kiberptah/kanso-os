//! Kanso OS shared dynamic typography loader and CSS scale parser.
//!
//! Reads `~/.config/kanso/typography.css` (falling back to
//! `/etc/skel/.config/kanso/typography.css`, then the compiled canonical fallback)
//! so GTK3/GTK4 UI styling and non-CSS consumers such as Wayfire `pixdecor`
//! stay anchored to a single source of truth.

use crate::paths::KansoPaths;
use std::fs;

/// Canonical `.kanso-title-4` rem multiplier (10pt UI font -> 13pt Bold).
pub const DEFAULT_TITLE_4_SCALE: f64 = 1.3;

/// Canonical `.kanso-window-title` rem multiplier for CSD headers and Wayfire `pixdecor`
/// (10pt UI font -> 10pt Bold at 0.35 opacity; same size as default text).
pub const DEFAULT_WINDOW_TITLE_SCALE: f64 = 1.0;

/// Compiled fallback matching `configs/skel/.config/kanso/typography.css`.
pub const FALLBACK_TYPOGRAPHY_CSS: &str = r#"
.kanso-large-title,
.large-title {
    font-size: 2.4rem;
    font-weight: 300;
}

.kanso-title-1,
.title-1 {
    font-size: 2.0rem;
    font-weight: 800;
}

.kanso-page-title {
    font-size: 1.65rem;
    font-weight: 700;
}

.kanso-title-2,
.title-2 {
    font-size: 1.5rem;
    font-weight: 800;
}

.kanso-title-3,
.title-3 {
    font-size: 1.5rem;
    font-weight: 700;
}

.kanso-title-4,
.title-4 {
    font-size: 1.3rem;
    font-weight: 700;
}

.kanso-window-title,
headerbar .title,
.titlebar .title,
windowtitle > .title {
    font-size: 1.0rem;
    font-weight: 700;
    opacity: 0.35;
}

.kanso-subtitle {
    font-size: 1.2rem;
    font-weight: 700;
}

.kanso-heading,
.heading {
    font-size: 1.1rem;
    font-weight: 700;
}

.kanso-subheading {
    font-size: 1.05rem;
    font-weight: 700;
}

.kanso-body-lg,
.body {
    font-size: 1.1rem;
    font-weight: 400;
}

.kanso-body {
    font-size: 1.0rem;
    font-weight: 400;
}

.kanso-body-medium {
    font-size: 1.0rem;
    font-weight: 500;
}

.kanso-body-strong {
    font-size: 0.975rem;
    font-weight: 600;
}

.kanso-caption-heading,
.caption-heading {
    font-size: 0.9rem;
    font-weight: 700;
}

.kanso-caption-strong {
    font-size: 0.9rem;
    font-weight: 600;
}

.kanso-caption,
.caption {
    font-size: 0.9rem;
    font-weight: 400;
}

.kanso-micro-heading {
    font-size: 0.825rem;
    font-weight: 700;
}

.kanso-micro-strong {
    font-size: 0.825rem;
    font-weight: 600;
}

.kanso-micro-medium {
    font-size: 0.825rem;
    font-weight: 500;
}

.kanso-micro {
    font-size: 0.825rem;
    font-weight: 400;
}

.kanso-overline {
    font-size: 0.75rem;
    font-weight: 700;
}

.kanso-monospace,
.monospace {
    font-family: monospace;
}

.h1 {
    font-size: 2.0rem;
}

.h2 {
    font-size: 1.6rem;
}

.h3 {
    font-size: 1.1rem;
}

.welcome {
    font-size: 1.0rem;
}
"#;

/// Loads `~/.config/kanso/typography.css`, falling back to `/etc/skel` and then
/// the compiled canonical fallback so Kanso apps always have the full type scale.
pub fn load_typography_css(paths: &KansoPaths) -> String {
    fs::read_to_string(paths.typography_css())
        .or_else(|_| fs::read_to_string(paths.skel_typography_css()))
        .unwrap_or_else(|_| FALLBACK_TYPOGRAPHY_CSS.to_string())
}

/// Resolves the active `.kanso-title-4` rem multiplier from `typography.css`
/// (with `.title-4` fallback and `DEFAULT_TITLE_4_SCALE` default).
pub fn title_4_scale(paths: &KansoPaths) -> f64 {
    let css = load_typography_css(paths);
    parse_role_scale_rem(&css, "kanso-title-4")
        .or_else(|| parse_role_scale_rem(&css, "title-4"))
        .map(|v| v.clamp(0.5, 4.0))
        .unwrap_or(DEFAULT_TITLE_4_SCALE)
}

/// Resolves the active `.kanso-window-title` rem multiplier from `typography.css`
/// for Wayfire `pixdecor` titlebars (with `DEFAULT_WINDOW_TITLE_SCALE` default).
pub fn window_title_scale(paths: &KansoPaths) -> f64 {
    let css = load_typography_css(paths);
    parse_role_scale_rem(&css, "kanso-window-title")
        .map(|v| v.clamp(0.5, 4.0))
        .unwrap_or(DEFAULT_WINDOW_TITLE_SCALE)
}

/// Extracts the last `font-size: <num>rem;` declared for a standalone class selector
/// (e.g. `"kanso-title-4"` matching `.kanso-title-4`) in a CSS stylesheet.
pub fn parse_role_scale_rem(css: &str, class_name: &str) -> Option<f64> {
    let cleaned = strip_css_comments(css);
    let target = format!(".{class_name}");
    let mut matched: Option<f64> = None;

    let mut rest = cleaned.as_str();
    while let Some(open_idx) = rest.find('{') {
        let selector_header = &rest[..open_idx];
        let after_open = &rest[open_idx + 1..];
        let Some(close_idx) = after_open.find('}') else {
            break;
        };
        let body = &after_open[..close_idx];
        rest = &after_open[close_idx + 1..];

        let selector_matches = selector_header
            .split(',')
            .any(|sel| sel.trim() == target.as_str());
        if !selector_matches {
            continue;
        }

        if let Some(rem) = parse_font_size_rem(body) {
            matched = Some(rem);
        }
    }

    matched
}

fn strip_css_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("*/") {
            rest = &after[end + 2..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn parse_font_size_rem(body: &str) -> Option<f64> {
    let mut found = None;
    for decl in body.split(';') {
        let Some((prop, val)) = decl.split_once(':') else {
            continue;
        };
        if !prop.trim().eq_ignore_ascii_case("font-size") {
            continue;
        }
        let v = val.trim();
        let lower = v.to_ascii_lowercase();
        if let Some(num_str) = lower.strip_suffix("rem") {
            if let Ok(num) = num_str.trim().parse::<f64>() {
                if num.is_finite() && num > 0.0 {
                    found = Some(num);
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn parses_canonical_roles_from_fallback_css() {
        assert_eq!(
            parse_role_scale_rem(FALLBACK_TYPOGRAPHY_CSS, "kanso-title-4"),
            Some(1.3)
        );
        assert_eq!(
            parse_role_scale_rem(FALLBACK_TYPOGRAPHY_CSS, "title-4"),
            Some(1.3)
        );
        assert_eq!(
            parse_role_scale_rem(FALLBACK_TYPOGRAPHY_CSS, "kanso-window-title"),
            Some(1.0)
        );
        assert_eq!(
            parse_role_scale_rem(FALLBACK_TYPOGRAPHY_CSS, "kanso-page-title"),
            Some(1.65)
        );
        assert_eq!(
            parse_role_scale_rem(FALLBACK_TYPOGRAPHY_CSS, "kanso-caption"),
            Some(0.9)
        );
        assert_eq!(
            parse_role_scale_rem(FALLBACK_TYPOGRAPHY_CSS, "kanso-micro"),
            Some(0.825)
        );
        assert_eq!(
            parse_role_scale_rem(FALLBACK_TYPOGRAPHY_CSS, "kanso-overline"),
            Some(0.75)
        );
    }

    #[test]
    fn ignores_comments_and_respects_later_override() {
        let css = r#"
            /* .kanso-title-4 { font-size: 9.0rem; } */
            .kanso-title-4 { font-size: 1.3rem; font-weight: 700; }
            .kanso-title-4 { font-size: 1.45rem; }
        "#;
        assert_eq!(parse_role_scale_rem(css, "kanso-title-4"), Some(1.45));
    }

    #[test]
    fn title_4_scale_prefers_user_typography_css_over_skel_and_fallback() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("home");
        let sys = tmp.path().join("sys");
        let paths = KansoPaths::new(&home, &sys);

        // 1. Neither user nor skel exists -> compiled fallback
        assert_eq!(title_4_scale(&paths), DEFAULT_TITLE_4_SCALE);

        // 2. Skel file exists -> picked up
        fs::create_dir_all(paths.skel_typography_css().parent().unwrap()).unwrap();
        fs::write(
            paths.skel_typography_css(),
            ".kanso-title-4 { font-size: 1.35rem; font-weight: 700; }\n",
        )
        .unwrap();
        assert_eq!(title_4_scale(&paths), 1.35);

        // 3. User file overrides skel
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::write(
            paths.typography_css(),
            ".kanso-title-4 { font-size: 1.5rem; font-weight: 700; }\n.kanso-window-title { font-size: 1.25rem; font-weight: 700; }\n",
        )
        .unwrap();
        assert_eq!(title_4_scale(&paths), 1.5);
        assert_eq!(window_title_scale(&paths), 1.25);
    }
}
