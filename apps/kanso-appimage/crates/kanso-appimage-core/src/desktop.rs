//! Freedesktop `.desktop` parsing, rewriting, and Kanso AppImage metadata stamping.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const KEY_APPIMAGE_ID: &str = "X-Kanso-AppImage-Id";
pub const KEY_APPIMAGE_PATH: &str = "X-Kanso-AppImage-Path";
pub const KEY_APPIMAGE_APP_KEY: &str = "X-Kanso-AppImage-AppKey";
pub const KEY_APPIMAGE_ICON: &str = "X-Kanso-AppImage-Icon";
pub const KEY_APPIMAGE_VERSION: &str = "X-Kanso-AppImage-Version";

/// Parsed metadata extracted from an AppImage's embedded `.desktop` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedDesktopMetadata {
    pub name: Option<String>,
    pub generic_name: Option<String>,
    pub comment: Option<String>,
    pub icon: Option<String>,
    pub exec: Option<String>,
    pub categories: Option<String>,
    pub keywords: Option<String>,
    pub mime_type: Option<String>,
    pub startup_wm_class: Option<String>,
    pub startup_notify: Option<String>,
    pub terminal: bool,
    pub single_main_window: Option<String>,
    pub prefers_non_default_gpu: Option<String>,
    pub version: Option<String>,
    /// Preserved localized keys such as `Name[uk]`, `Comment[ja]`, `GenericName[de]`.
    pub localized: Vec<(String, String)>,
}

/// Parsed record of a Kanso-managed `.desktop` entry in `~/.local/share/applications/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedDesktopRecord {
    pub id: String,
    pub app_key: String,
    pub name: String,
    pub version: Option<String>,
    pub comment: Option<String>,
    pub appimage_path: PathBuf,
    pub desktop_path: PathBuf,
    pub icon_path: Option<PathBuf>,
}

/// Parses the `[Desktop Entry]` section of an embedded AppImage `.desktop` file.
pub fn parse_embedded_desktop(content: &str) -> ParsedDesktopMetadata {
    let mut meta = ParsedDesktopMetadata::default();
    let mut in_main = false;
    let mut saw_main = false;
    let mut raw_map: HashMap<String, String> = HashMap::new();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = &line[1..line.len() - 1];
            if section == "Desktop Entry" {
                in_main = true;
                saw_main = true;
            } else {
                if saw_main {
                    break;
                }
                in_main = false;
            }
            continue;
        }
        if !in_main {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if key.is_empty() || val.is_empty() {
                continue;
            }
            if key.contains('[') {
                if key.starts_with("Name[")
                    || key.starts_with("Comment[")
                    || key.starts_with("GenericName[")
                {
                    meta.localized.push((key.to_string(), val.to_string()));
                }
            } else {
                raw_map
                    .entry(key.to_string())
                    .or_insert_with(|| val.to_string());
            }
        }
    }

    meta.name = raw_map.remove("Name");
    meta.generic_name = raw_map.remove("GenericName");
    meta.comment = raw_map.remove("Comment");
    meta.icon = raw_map.remove("Icon");
    meta.exec = raw_map.remove("Exec");
    meta.categories = raw_map.remove("Categories");
    meta.keywords = raw_map.remove("Keywords");
    meta.mime_type = raw_map.remove("MimeType");
    meta.startup_wm_class = raw_map.remove("StartupWMClass");
    meta.startup_notify = raw_map.remove("StartupNotify");
    meta.terminal = raw_map
        .get("Terminal")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"));
    meta.single_main_window = raw_map.remove("SingleMainWindow");
    meta.prefers_non_default_gpu = raw_map.remove("PrefersNonDefaultGPU");
    meta.version = raw_map
        .remove("X-AppImage-Version")
        .or_else(|| raw_map.remove("X-AppImage-BuildId"));
    meta
}

/// Parses a Kanso-managed `.desktop` file previously written by `kanso-appimage`.
pub fn parse_managed_desktop(path: &Path, content: &str) -> Option<ManagedDesktopRecord> {
    let mut in_main = false;
    let mut saw_main = false;
    let mut values: HashMap<String, String> = HashMap::new();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = &line[1..line.len() - 1];
            if section == "Desktop Entry" {
                in_main = true;
                saw_main = true;
            } else {
                if saw_main {
                    break;
                }
                in_main = false;
            }
            continue;
        }
        if !in_main {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            if !key.contains('[') {
                values
                    .entry(key.to_string())
                    .or_insert_with(|| v.trim().to_string());
            }
        }
    }

    let id = values.get(KEY_APPIMAGE_ID)?.trim().to_string();
    let appimage_path_raw = values.get(KEY_APPIMAGE_PATH)?.trim();
    if id.is_empty() || appimage_path_raw.is_empty() {
        return None;
    }

    let app_key = values
        .get(KEY_APPIMAGE_APP_KEY)
        .filter(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| id.clone());
    let name = values
        .get("Name")
        .filter(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| id.clone());
    let version = values
        .get(KEY_APPIMAGE_VERSION)
        .filter(|s| !s.is_empty())
        .cloned();
    let comment = values.get("Comment").filter(|s| !s.is_empty()).cloned();
    let icon_path = values
        .get(KEY_APPIMAGE_ICON)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    Some(ManagedDesktopRecord {
        id,
        app_key,
        name,
        version,
        comment,
        appimage_path: PathBuf::from(appimage_path_raw),
        desktop_path: path.to_path_buf(),
        icon_path,
    })
}

/// Parameters used to render a clean Kanso-integrated `.desktop` entry.
pub struct RenderDesktopParams<'a> {
    pub id: &'a str,
    pub app_key: &'a str,
    pub fallback_name: &'a str,
    pub appimage_path: &'a Path,
    pub icon_path: Option<&'a Path>,
    pub embedded: &'a ParsedDesktopMetadata,
}

/// Renders a standards-compliant freedesktop `.desktop` file pointing at the integrated AppImage.
pub fn render_integrated_desktop(params: &RenderDesktopParams<'_>) -> String {
    let mut lines = Vec::with_capacity(28);
    lines.push("[Desktop Entry]".to_string());
    lines.push("Type=Application".to_string());

    let name = params
        .embedded
        .name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(params.fallback_name);
    lines.push(format!("Name={}", sanitize_value(name)));

    if let Some(generic) = params
        .embedded
        .generic_name
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        lines.push(format!("GenericName={}", sanitize_value(generic)));
    }
    if let Some(comment) = params.embedded.comment.as_deref().filter(|s| !s.is_empty()) {
        lines.push(format!("Comment={}", sanitize_value(comment)));
    }
    for (k, v) in &params.embedded.localized {
        lines.push(format!("{k}={}", sanitize_value(v)));
    }

    let exec_line = build_rewritten_exec(params.appimage_path, params.embedded.exec.as_deref());
    lines.push(format!("Exec={exec_line}"));
    lines.push(format!(
        "TryExec={}",
        sanitize_value(&params.appimage_path.to_string_lossy())
    ));

    let icon_val = params
        .icon_path
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "application-x-executable".to_string());
    lines.push(format!("Icon={}", sanitize_value(&icon_val)));

    if params.embedded.terminal {
        lines.push("Terminal=true".to_string());
    } else {
        lines.push("Terminal=false".to_string());
    }

    let categories = params
        .embedded
        .categories
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Utility;");
    let normalized_cats = if categories.ends_with(';') {
        categories.to_string()
    } else {
        format!("{categories};")
    };
    lines.push(format!("Categories={}", sanitize_value(&normalized_cats)));

    if let Some(kw) = params
        .embedded
        .keywords
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        lines.push(format!("Keywords={}", sanitize_value(kw)));
    }
    if let Some(mime) = params
        .embedded
        .mime_type
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        lines.push(format!("MimeType={}", sanitize_value(mime)));
    }
    if let Some(wm) = params
        .embedded
        .startup_wm_class
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        lines.push(format!("StartupWMClass={}", sanitize_value(wm)));
    }
    if let Some(notify) = params
        .embedded
        .startup_notify
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        lines.push(format!("StartupNotify={}", sanitize_value(notify)));
    } else if !params.embedded.terminal {
        lines.push("StartupNotify=true".to_string());
    }
    if let Some(smw) = params
        .embedded
        .single_main_window
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        lines.push(format!("SingleMainWindow={}", sanitize_value(smw)));
    }
    if let Some(gpu) = params
        .embedded
        .prefers_non_default_gpu
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        lines.push(format!("PrefersNonDefaultGPU={}", sanitize_value(gpu)));
    }

    lines.push("Actions=Uninstall;".to_string());
    lines.push(format!("{KEY_APPIMAGE_ID}={}", sanitize_value(params.id)));
    lines.push(format!(
        "{KEY_APPIMAGE_PATH}={}",
        sanitize_value(&params.appimage_path.to_string_lossy())
    ));
    lines.push(format!(
        "{KEY_APPIMAGE_APP_KEY}={}",
        sanitize_value(params.app_key)
    ));
    if let Some(icon_p) = params.icon_path {
        lines.push(format!(
            "{KEY_APPIMAGE_ICON}={}",
            sanitize_value(&icon_p.to_string_lossy())
        ));
    }
    if let Some(ver) = params.embedded.version.as_deref().filter(|s| !s.is_empty()) {
        lines.push(format!("{KEY_APPIMAGE_VERSION}={}", sanitize_value(ver)));
    }

    lines.push(String::new());
    lines.push("[Desktop Action Uninstall]".to_string());
    lines.push("Name=Uninstall AppImage".to_string());
    lines.push(format!(
        "Exec=kanso-appimage uninstall --gui {}",
        escape_exec_arg(params.id)
    ));
    lines.push(String::new());

    lines.join("\n")
}

/// Rewrites an embedded `Exec=` command so the executable becomes `appimage_path`
/// while preserving trailing flags and freedesktop field codes (`%U`, `%F`, etc.).
pub fn build_rewritten_exec(appimage_path: &Path, original_exec: Option<&str>) -> String {
    let mut parts = vec![escape_exec_arg(&appimage_path.to_string_lossy())];

    if let Some(raw) = original_exec.filter(|s| !s.trim().is_empty()) {
        let tokens = tokenize_exec(raw);
        let mut idx = 0usize;
        // Skip leading `env` + `KEY=VAL` prefix if the internal .desktop wrapped AppRun in `env`.
        if tokens
            .first()
            .is_some_and(|t| t == "env" || t == "/usr/bin/env")
        {
            idx += 1;
            while idx < tokens.len() && tokens[idx].contains('=') && !tokens[idx].starts_with('-') {
                idx += 1;
            }
        }
        // Skip the original executable token itself.
        if idx < tokens.len() {
            idx += 1;
        }
        for tok in &tokens[idx..] {
            if tok.is_empty() {
                continue;
            }
            if is_field_code(tok) {
                parts.push(tok.clone());
            } else {
                parts.push(escape_exec_arg(tok));
            }
        }
    }

    parts.join(" ")
}

fn is_field_code(tok: &str) -> bool {
    matches!(
        tok,
        "%f" | "%F" | "%u" | "%U" | "%i" | "%c" | "%k" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m"
    )
}

/// Escapes an argument for a Freedesktop `Exec=` line per the Desktop Entry Specification.
pub fn escape_exec_arg(raw: &str) -> String {
    let needs_quotes = raw.is_empty()
        || raw.chars().any(|c| {
            c.is_ascii_whitespace()
                || matches!(
                    c,
                    '"' | '\''
                        | '\\'
                        | '`'
                        | '$'
                        | '>'
                        | '<'
                        | '~'
                        | '|'
                        | '&'
                        | ';'
                        | '*'
                        | '?'
                        | '#'
                        | '('
                        | ')'
                )
        });

    // Escape `%` as `%%` so filenames containing `%` aren't treated as field codes.
    let pct_escaped = raw.replace('%', "%%");
    if !needs_quotes {
        return pct_escaped;
    }

    let mut out = String::with_capacity(pct_escaped.len() + 4);
    out.push('"');
    for ch in pct_escaped.chars() {
        match ch {
            '"' | '`' | '$' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn sanitize_value(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ").trim().to_string()
}

fn tokenize_exec(exec: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = exec.chars();

    while let Some(ch) = chars.next() {
        if in_quotes {
            match ch {
                '"' => in_quotes = false,
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                _ => current.push(ch),
            }
        } else {
            match ch {
                '"' => in_quotes = true,
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                c if c.is_ascii_whitespace() => {
                    if !current.is_empty() {
                        tokens.push(std::mem::take(&mut current));
                    }
                }
                _ => current.push(ch),
            }
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_exec_preserving_args_and_quoting_spaces() {
        let path = Path::new("/home/test/Applications/My App 100%.AppImage");
        let exec = build_rewritten_exec(path, Some("env FOO=1 AppRun --enable-features=foo %U"));
        assert_eq!(
            exec,
            "\"/home/test/Applications/My App 100%%.AppImage\" --enable-features=foo %U"
        );
    }

    #[test]
    fn renders_and_round_trips_managed_desktop() {
        let embedded = parse_embedded_desktop(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=Obsidian\n\
             Name[uk]=Обсидіан\n\
             Comment=Knowledge base\n\
             Exec=obsidian %U\n\
             Icon=obsidian\n\
             Categories=Office;\n\
             StartupWMClass=obsidian\n\
             X-AppImage-Version=1.8.0\n",
        );
        let app_path = PathBuf::from("/home/test/Applications/Obsidian-1.8.0.AppImage");
        let icon_path = PathBuf::from(
            "/home/test/.local/share/icons/kanso-appimage/obsidian-12345678-deadbeef.png",
        );
        let rendered = render_integrated_desktop(&RenderDesktopParams {
            id: "obsidian-12345678",
            app_key: "obsidian",
            fallback_name: "Obsidian",
            appimage_path: &app_path,
            icon_path: Some(&icon_path),
            embedded: &embedded,
        });

        assert!(rendered.contains("TryExec=/home/test/Applications/Obsidian-1.8.0.AppImage"));
        assert!(rendered.contains("Actions=Uninstall;"));
        assert!(rendered.contains("Exec=kanso-appimage uninstall --gui obsidian-12345678"));
        assert!(rendered.contains("Name[uk]=Обсидіан"));
        assert!(rendered.contains("StartupNotify=true"));

        let parsed = parse_managed_desktop(
            Path::new(
                "/home/test/.local/share/applications/kanso-appimage-obsidian-12345678.desktop",
            ),
            &rendered,
        )
        .expect("should parse managed desktop record");
        assert_eq!(parsed.id, "obsidian-12345678");
        assert_eq!(parsed.app_key, "obsidian");
        assert_eq!(parsed.name, "Obsidian");
        assert_eq!(parsed.version.as_deref(), Some("1.8.0"));
        assert_eq!(parsed.appimage_path, app_path);
        assert_eq!(parsed.icon_path.as_deref(), Some(icon_path.as_path()));
    }

    #[test]
    fn startup_notify_preserves_explicit_value_and_skips_terminal_default() {
        let explicit_false = parse_embedded_desktop(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=Explicit\n\
             Exec=explicit %U\n\
             StartupNotify=false\n",
        );
        let app_path = PathBuf::from("/home/test/Applications/Explicit.AppImage");
        let rendered_false = render_integrated_desktop(&RenderDesktopParams {
            id: "explicit-12345678",
            app_key: "explicit",
            fallback_name: "Explicit",
            appimage_path: &app_path,
            icon_path: None,
            embedded: &explicit_false,
        });
        assert!(rendered_false.contains("StartupNotify=false"));
        assert!(!rendered_false.contains("StartupNotify=true"));

        let terminal_app = parse_embedded_desktop(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=CliTool\n\
             Exec=clitool\n\
             Terminal=true\n",
        );
        let rendered_term = render_integrated_desktop(&RenderDesktopParams {
            id: "clitool-12345678",
            app_key: "clitool",
            fallback_name: "CliTool",
            appimage_path: &app_path,
            icon_path: None,
            embedded: &terminal_app,
        });
        assert!(rendered_term.contains("Terminal=true"));
        assert!(!rendered_term.contains("StartupNotify="));
    }
}
