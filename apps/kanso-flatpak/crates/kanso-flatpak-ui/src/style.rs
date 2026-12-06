use gtk::gdk::Screen;
use gtk::prelude::{CssProviderExt, ObjectExt};
use gtk::{CssProvider, Settings, StyleContext, STYLE_PROVIDER_PRIORITY_USER};
use kanso_flatpak_core::paths::KansoFlatpakPaths;
use std::fs;

const FALLBACK_TOKENS: &str = r#"
@define-color kanso_bg           rgba(22, 22, 22, 0.70);
@define-color kanso_bg_elevated  rgba(32, 32, 32, 0.20);
@define-color kanso_bg_popover   rgba(28, 28, 28, 0.80);
@define-color kanso_border       rgba(255, 255, 255, 0.11);
@define-color kanso_border_hi    rgba(255, 255, 255, 0.18);
@define-color kanso_top_bevel          rgba(255, 255, 255, 0.36);
@define-color kanso_top_bevel_inactive rgba(255, 255, 255, 0.16);
@define-color kanso_hover        rgba(255, 255, 255, 0.09);
@define-color kanso_active       rgba(53, 132, 228, 0.24);
@define-color kanso_accent       #3584e4;
@define-color kanso_accent_fg    #ffffff;
@define-color kanso_fg           #f2f2f2;
@define-color kanso_fg_muted     #a6a6a6;
@define-color kanso_urgent       #f87171;
"#;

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

const STATIC_FLATPAK_CSS: &str = r#"
window.kanso-flatpak-window,
window.kanso-flatpak-window.background {
    background-color: @kanso_bg;
    color: @kanso_fg;
}

window.kanso-flatpak-window.csd decoration {
    margin: 0;
    border: none;
    border-radius: 0;
    box-shadow: none;
    background-color: transparent;
}

window.kanso-flatpak-window.csd > headerbar.kanso-flatpak-titlebar,
window.kanso-flatpak-window.csd > headerbar.kanso-flatpak-titlebar:backdrop {
    min-height: 38px;
    padding: 0 4px;
    border: none;
    border-radius: 0;
    background-color: @kanso_bg;
    background-image: none;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
}

window.kanso-flatpak-window.csd:backdrop > headerbar.kanso-flatpak-titlebar {
    box-shadow: inset 0 2px 0 @kanso_top_bevel_inactive;
}

.kanso-flatpak-root {
    background-color: transparent;
}

.kanso-flatpak-icon-badge {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border_hi;
    border-radius: 20px;
    padding: 12px;
}

.kanso-flatpak-icon-badge-compact {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border_hi;
    border-radius: 14px;
    padding: 8px;
}

.kanso-flatpak-icon-fallback {
    color: @kanso_accent;
}

.kanso-flatpak-title,
.kanso-flatpak-meta-primary {
    color: @kanso_fg;
}

.kanso-flatpak-subtitle {
    color: @kanso_fg_muted;
}

.kanso-flatpak-meta-subtle {
    color: @kanso_fg_muted;
    opacity: 0.65;
}

.kanso-flatpak-verified-badge {
    background-color: @kanso_active;
    border: 1px solid @kanso_border_hi;
    border-radius: 999px;
    padding: 2px 8px;
    color: @kanso_fg;
}

.kanso-flatpak-verified-icon {
    color: @kanso_accent;
}

.kanso-flatpak-detail-card {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 10px 12px;
}

.kanso-flatpak-detail-key {
    color: @kanso_fg_muted;
}

.kanso-flatpak-detail-val {
    color: @kanso_fg;
}

.kanso-flatpak-info-box {
    background-color: @kanso_active;
    border: 1px solid @kanso_border_hi;
    border-radius: 8px;
    padding: 8px 10px;
}

.kanso-flatpak-info-icon {
    color: @kanso_accent;
}

.kanso-flatpak-info-label {
    color: @kanso_fg;
}

.kanso-flatpak-warning-box {
    background-color: rgba(248, 113, 113, 0.12);
    border: 1px solid rgba(248, 113, 113, 0.42);
    border-radius: 8px;
    padding: 8px 10px;
}

.kanso-flatpak-warning-icon,
.kanso-flatpak-warning-label {
    color: @kanso_urgent;
}

.kanso-flatpak-sandbox-row {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 8px 12px;
}

.kanso-flatpak-sandbox-high {
    background-color: rgba(248, 113, 113, 0.10);
    border: 1px solid rgba(248, 113, 113, 0.36);
    border-radius: 10px;
    padding: 8px 12px;
}

.kanso-flatpak-sandbox-safe-icon {
    color: @kanso_accent;
}

.kanso-flatpak-sandbox-notice-icon {
    color: @kanso_fg_muted;
}

.kanso-flatpak-sandbox-high-icon {
    color: @kanso_urgent;
}

expander.kanso-flatpak-expander > title {
    color: @kanso_fg_muted;
    padding: 2px 0;
}

expander.kanso-flatpak-expander > title:hover {
    color: @kanso_fg;
}

progressbar.kanso-flatpak-progress trough {
    min-height: 7px;
    border-radius: 999px;
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border;
}

progressbar.kanso-flatpak-progress progress {
    min-height: 7px;
    border-radius: 999px;
    background-color: @kanso_accent;
}

textview.kanso-flatpak-log,
textview.kanso-flatpak-log text {
    background-color: @kanso_bg_elevated;
    color: @kanso_fg_muted;
}

button.kanso-flatpak-secondary {
    background-color: @kanso_bg_elevated;
    background-image: none;
    color: @kanso_fg;
    border: 1px solid @kanso_border_hi;
    border-radius: 8px;
    padding: 7px 14px;
    font-weight: 600;
    box-shadow: none;
}

button.kanso-flatpak-secondary:hover {
    background-color: @kanso_hover;
}

button.kanso-flatpak-primary {
    background-color: @kanso_accent;
    background-image: none;
    color: @kanso_accent_fg;
    border: 1px solid @kanso_accent;
    border-radius: 8px;
    padding: 7px 16px;
    font-weight: 600;
    box-shadow: none;
}

button.kanso-flatpak-danger {
    background-color: @kanso_urgent;
    background-image: none;
    color: #ffffff;
    border: 1px solid @kanso_urgent;
    border-radius: 8px;
    padding: 7px 16px;
    font-weight: 600;
    box-shadow: none;
}
"#;

pub fn install_css(paths: &KansoFlatpakPaths) -> CssProvider {
    let provider = CssProvider::new();
    reload_css(&provider, paths);
    if let Some(screen) = Screen::default() {
        StyleContext::add_provider_for_screen(&screen, &provider, STYLE_PROVIDER_PRIORITY_USER + 1);
    }
    provider
}

pub fn reload_css(provider: &CssProvider, paths: &KansoFlatpakPaths) {
    sync_gtk_settings(paths);

    let token_defs = fs::read_to_string(paths.active_tokens_css())
        .or_else(|_| fs::read_to_string(paths.tokens_css()))
        .or_else(|_| fs::read_to_string("/etc/skel/.config/kanso/tokens-dark.css"))
        .unwrap_or_else(|_| FALLBACK_TOKENS.to_string());
    let typography_defs = fs::read_to_string(paths.typography_css())
        .or_else(|_| fs::read_to_string("/etc/skel/.config/kanso/typography.css"))
        .unwrap_or_else(|_| FALLBACK_TYPOGRAPHY.to_string());

    let css = format!("{token_defs}\n{typography_defs}\n{STATIC_FLATPAK_CSS}");
    let _ = provider.load_from_data(css.as_bytes());
}

fn sync_gtk_settings(paths: &KansoFlatpakPaths) {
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
