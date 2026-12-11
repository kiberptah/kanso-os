use gtk::gdk::Screen;
use gtk::prelude::{CssProviderExt, ObjectExt};
use gtk::{CssProvider, Settings, StyleContext, STYLE_PROVIDER_PRIORITY_USER};
use kanso_appimage_core::paths::{KansoAppImagePaths, ThemeMode};
use std::fs;

const FALLBACK_TYPOGRAPHY: &str = r#"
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
    opacity: 0.6;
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

const STATIC_APPIMAGE_CSS: &str = r#"
window.kanso-appimage-window,
window.kanso-appimage-window.background {
    background-color: @kanso_bg;
    color: @kanso_fg;
}

.kanso-appimage-root {
    background-color: transparent;
}

.kanso-appimage-icon-badge {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border_hi;
    border-radius: 20px;
    padding: 12px;
}

.kanso-appimage-icon-badge-compact {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border_hi;
    border-radius: 14px;
    padding: 8px;
}

.kanso-appimage-icon-fallback {
    color: @kanso_accent;
}

.kanso-appimage-title,
.kanso-appimage-meta-size {
    color: @kanso_fg;
}

.kanso-appimage-subtitle {
    color: @kanso_fg_muted;
}

.kanso-appimage-meta-subtle {
    color: @kanso_fg_muted;
    opacity: 0.65;
}

.kanso-appimage-detail-card {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 10px 12px;
}

.kanso-appimage-detail-key {
    color: @kanso_fg_muted;
}

.kanso-appimage-detail-val {
    color: @kanso_fg;
}

.kanso-appimage-info-box {
    background-color: @kanso_active;
    border: 1px solid @kanso_border_hi;
    border-radius: 8px;
    padding: 8px 10px;
}

.kanso-appimage-info-icon {
    color: @kanso_accent;
}

.kanso-appimage-info-label {
    color: @kanso_fg;
}

.kanso-appimage-warning-box {
    background-color: @kanso_urgent_subtle;
    border: 1px solid @kanso_urgent_edge;
    border-radius: 8px;
    padding: 8px 10px;
}

.kanso-appimage-warning-icon,
.kanso-appimage-warning-label {
    color: @kanso_urgent;
}

button.kanso-appimage-secondary {
    background-color: @kanso_bg_elevated;
    background-image: none;
    color: @kanso_fg;
    border: 1px solid @kanso_border_hi;
    border-radius: 8px;
    padding: 7px 14px;
    font-weight: 600;
    box-shadow: none;
}

button.kanso-appimage-secondary:hover {
    background-color: @kanso_hover;
}

button.kanso-appimage-primary {
    background-color: @kanso_accent;
    background-image: none;
    color: @kanso_accent_fg;
    border: 1px solid @kanso_accent;
    border-radius: 8px;
    padding: 7px 16px;
    font-weight: 600;
    box-shadow: none;
}

button.kanso-appimage-danger {
    background-color: @kanso_close_hover;
    background-image: none;
    color: @kanso_close_fg;
    border: 1px solid @kanso_close_hover;
    border-radius: 8px;
    padding: 7px 16px;
    font-weight: 600;
    box-shadow: none;
}

button.kanso-appimage-danger:hover,
button.kanso-appimage-danger:active {
    background-color: @kanso_close_pressed;
    border-color: @kanso_close_pressed;
}
"#;

pub fn install_css(paths: &KansoAppImagePaths) -> CssProvider {
    let provider = CssProvider::new();
    reload_css(&provider, paths);
    if let Some(screen) = Screen::default() {
        StyleContext::add_provider_for_screen(&screen, &provider, STYLE_PROVIDER_PRIORITY_USER + 1);
    }
    provider
}

fn load_tokens_css(paths: &KansoAppImagePaths) -> String {
    let skel_path = match paths.read_theme_mode() {
        ThemeMode::Dark => "/etc/skel/.config/kanso/tokens-dark.css",
        ThemeMode::Light => "/etc/skel/.config/kanso/tokens-light.css",
    };
    let mut combined = String::new();
    if let Ok(base) = fs::read_to_string(skel_path) {
        if !base.trim().is_empty() {
            combined.push_str(&base);
            combined.push('\n');
        }
    }
    let user = fs::read_to_string(paths.active_tokens_css())
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .or_else(|| {
            fs::read_to_string(paths.tokens_css())
                .ok()
                .filter(|raw| !raw.trim().is_empty() && !raw.contains("@import"))
        });
    if let Some(user_css) = user {
        combined.push_str(&user_css);
        combined.push('\n');
    }
    combined
}

pub fn reload_css(provider: &CssProvider, paths: &KansoAppImagePaths) {
    sync_gtk_settings(paths);

    let token_defs = load_tokens_css(paths);
    let typography_defs = fs::read_to_string(paths.typography_css())
        .or_else(|_| fs::read_to_string("/etc/skel/.config/kanso/typography.css"))
        .unwrap_or_else(|_| FALLBACK_TYPOGRAPHY.to_string());

    let css = format!("{token_defs}\n{typography_defs}\n{STATIC_APPIMAGE_CSS}");
    let _ = provider.load_from_data(css.as_bytes());
}

fn sync_gtk_settings(paths: &KansoAppImagePaths) {
    let Some(settings) = Settings::default() else {
        return;
    };
    let Ok(raw) = fs::read_to_string(paths.gtk3_settings_ini()) else {
        return;
    };
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            match key {
                "gtk-theme-name" | "gtk-icon-theme-name" | "gtk-font-name" => {
                    if !val.is_empty() {
                        settings.set_property(key, val);
                    }
                }
                "gtk-application-prefer-dark-theme" => {
                    let prefer_dark = val == "1" || val.eq_ignore_ascii_case("true");
                    settings.set_property(key, prefer_dark);
                }
                _ => {}
            }
        }
    }
}
