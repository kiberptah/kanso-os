use gtk::gdk::Screen;
use gtk::prelude::{CssProviderExt, ObjectExt};
use gtk::{CssProvider, Settings, StyleContext, STYLE_PROVIDER_PRIORITY_USER};
use kanso_switcher_core::paths::{read_theme_mode, KansoSwitcherPaths, ThemeMode};
use std::fs;

const FALLBACK_TOKENS: &str = r#"
@define-color kanso_bg           rgba(22, 22, 22, 0.50);
@define-color kanso_bg_elevated  rgba(32, 32, 32, 0.35);
@define-color kanso_bg_popover   rgba(28, 28, 28, 0.50);
@define-color kanso_bg_bar       rgba(22, 22, 22, 0.50);
@define-color kanso_border       rgba(255, 255, 255, 0.11);
@define-color kanso_border_hi    rgba(255, 255, 255, 0.18);
@define-color kanso_outline      rgba(0, 0, 0, 0.00);
@define-color kanso_shell_outline rgba(255, 255, 255, 0.11);
@define-color kanso_top_bevel          rgba(255, 255, 255, 0.15);
@define-color kanso_top_bevel_inactive rgba(255, 255, 255, 0.07);
@define-color kanso_hover        rgba(255, 255, 255, 0.09);
@define-color kanso_active       rgba(231, 154, 212, 0.24);
@define-color kanso_accent       #e79ad4;
@define-color kanso_accent_fg    #141414;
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

const STATIC_SWITCHER_CSS: &str = r#"
window.kanso-switcher-window,
window.kanso-switcher-backdrop {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

.kanso-switcher-frame {
    background-color: @kanso_bg_popover;
    color: @kanso_fg;
    border: 1px solid @kanso_shell_outline;
    border-radius: 20px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    padding: 16px 18px 14px 18px;
}

.kanso-switcher-frame.has-caption {
    padding-bottom: 0px;
}

.kanso-switcher-scroll,
.kanso-switcher-scroll > viewport {
    background-color: transparent;
    border: none;
}

.kanso-switcher-row {
    background-color: transparent;
}

.kanso-switcher-card {
    background-color: transparent;
    border: 1px solid transparent;
    border-radius: 13px;
    padding: 8px 8px 8px 8px;
}

.kanso-switcher-card.hovered {
    background-color: alpha(@kanso_fg, 0.055);
    border-color: alpha(@kanso_fg, 0.14);
}

.kanso-switcher-card.selected {
    background-color: @kanso_active;
    border-color: @kanso_accent;
}

.kanso-switcher-card.selected.hovered {
    background-color: alpha(@kanso_accent, 0.28);
    border-color: @kanso_accent;
}

.kanso-switcher-card.minimized .kanso-switcher-icon {
    opacity: 0.76;
}

.kanso-switcher-icon {
    margin-top: 2px;
}

.kanso-switcher-caption {
    color: @kanso_fg;
    margin-top: 0px;
    margin-bottom: 0px;
    padding: 0px;
}

button.kanso-switcher-nav-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 12px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg_muted;
    min-width: 82px;
    min-height: 80px;
    padding: 8px 8px;
    margin: 0px;
}

button.kanso-switcher-nav-btn:hover {
    background-color: alpha(@kanso_fg, 0.08);
    border-color: alpha(@kanso_fg, 0.14);
    color: @kanso_fg;
}

button.kanso-switcher-nav-btn:active {
    background-color: alpha(@kanso_fg, 0.14);
    color: @kanso_fg;
}

button.kanso-switcher-nav-btn.empty,
button.kanso-switcher-nav-btn.empty:hover {
    opacity: 0;
    background-color: transparent;
    border-color: transparent;
}

.kanso-switcher-nav-count {
    font-size: 1.8rem;
    font-weight: 700;
    color: inherit;
}

.kanso-switcher-scroll scrollbar,
.kanso-switcher-scroll scrollbar:hover,
.kanso-switcher-scroll scrollbar trough,
.kanso-switcher-scroll scrollbar trough:hover {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    margin: 4px 0px 0px 0px;
    padding: 0px;
    min-height: 8px;
    opacity: 1;
    transition: none;
}

.kanso-switcher-scroll scrollbar slider,
.kanso-switcher-scroll scrollbar slider:hover,
.kanso-switcher-scroll scrollbar slider:active {
    min-height: 4px;
    min-width: 36px;
    margin: 2px 4px;
    border: none;
    border-radius: 99px;
    background-color: @kanso_border_hi;
    opacity: 1;
    transition: none;
}

/* ---------------- Vertical List Layout (.kanso-vswitcher-*) ---------------- */

window.kanso-vswitcher-window,
window.kanso-vswitcher-backdrop {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

.kanso-vswitcher-frame {
    background-color: @kanso_bg_popover;
    color: @kanso_fg;
    border: 1px solid @kanso_shell_outline;
    border-radius: 20px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    padding: 12px 12px;
}

.kanso-vswitcher-frame.scrolling {
    padding: 8px 0px 8px 12px;
}

.kanso-vswitcher-frame.scrolling button.kanso-vswitcher-nav-btn {
    margin-right: 12px;
}

.kanso-vswitcher-scroll,
.kanso-vswitcher-scroll > viewport {
    background-color: transparent;
    border: none;
}

.kanso-vswitcher-list {
    background-color: transparent;
}

.kanso-vswitcher-row {
    background-color: transparent;
    border: 1px solid transparent;
    border-radius: 13px;
    padding: 6px 10px;
}

.kanso-vswitcher-row.hovered {
    background-color: alpha(@kanso_fg, 0.055);
    border-color: alpha(@kanso_fg, 0.14);
}

.kanso-vswitcher-row.selected {
    background-color: @kanso_active;
    border-color: @kanso_accent;
}

.kanso-vswitcher-row.selected.hovered {
    background-color: alpha(@kanso_accent, 0.28);
    border-color: @kanso_accent;
}

.kanso-vswitcher-row.minimized .kanso-vswitcher-icon,
.kanso-vswitcher-row.minimized .kanso-vswitcher-title {
    opacity: 0.76;
}

.kanso-vswitcher-icon {
    margin: 0px;
}

.kanso-vswitcher-title {
    color: @kanso_fg;
    font-weight: 600;
    margin: 0px;
    padding: 0px;
}

.kanso-vswitcher-row.selected .kanso-vswitcher-title {
    font-weight: 700;
}

button.kanso-vswitcher-nav-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 10px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg_muted;
    min-width: 120px;
    min-height: 26px;
    padding: 3px 12px;
    margin: 0px;
}

button.kanso-vswitcher-nav-btn:hover {
    background-color: alpha(@kanso_fg, 0.08);
    border-color: alpha(@kanso_fg, 0.14);
    color: @kanso_fg;
}

button.kanso-vswitcher-nav-btn:active {
    background-color: alpha(@kanso_fg, 0.14);
    color: @kanso_fg;
}

button.kanso-vswitcher-nav-btn.empty,
button.kanso-vswitcher-nav-btn.empty:hover {
    opacity: 0;
    background-color: transparent;
    border-color: transparent;
}

.kanso-vswitcher-nav-count {
    color: inherit;
}

.kanso-vswitcher-scroll scrollbar,
.kanso-vswitcher-scroll scrollbar:hover,
.kanso-vswitcher-scroll scrollbar trough,
.kanso-vswitcher-scroll scrollbar trough:hover {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    margin: 0px;
    padding: 0px;
    min-width: 0px;
    opacity: 1;
    transition: none;
}

.kanso-vswitcher-scroll scrollbar slider,
.kanso-vswitcher-scroll scrollbar slider:hover,
.kanso-vswitcher-scroll scrollbar slider:active {
    min-width: 4px;
    min-height: 36px;
    margin: 4px 7px 4px 7px;
    border: none;
    border-radius: 99px;
    background-color: @kanso_border_hi;
    opacity: 1;
    transition: none;
}
"#;

pub fn create_provider(paths: &KansoSwitcherPaths) -> CssProvider {
    let provider = CssProvider::new();
    reload_provider(&provider, paths);
    if let Some(screen) = Screen::default() {
        StyleContext::add_provider_for_screen(&screen, &provider, STYLE_PROVIDER_PRIORITY_USER + 1);
    }
    provider
}

pub fn reload_provider(provider: &CssProvider, paths: &KansoSwitcherPaths) {
    sync_gtk_settings(paths);

    let active_tokens_file = match read_theme_mode(paths) {
        ThemeMode::Dark => paths.tokens_dark_css(),
        ThemeMode::Light => paths.tokens_light_css(),
    };
    let token_defs = fs::read_to_string(&active_tokens_file)
        .or_else(|_| fs::read_to_string(paths.tokens_css()))
        .unwrap_or_else(|_| FALLBACK_TOKENS.to_string());
    let typography_defs = fs::read_to_string(paths.typography_css())
        .or_else(|_| fs::read_to_string("/etc/skel/.config/kanso/typography.css"))
        .unwrap_or_else(|_| FALLBACK_TYPOGRAPHY.to_string());
    let geometry_defs = fs::read_to_string(paths.geometry_css())
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .or_else(|| {
            fs::read_to_string("/etc/skel/.config/kanso/geometry.css")
                .ok()
                .filter(|raw| !raw.trim().is_empty())
        })
        .unwrap_or_default();

    let css = format!("{token_defs}\n{typography_defs}\n{STATIC_SWITCHER_CSS}\n{geometry_defs}");
    let _ = provider.load_from_data(css.as_bytes());
}

fn sync_gtk_settings(paths: &KansoSwitcherPaths) {
    let Some(settings) = Settings::default() else {
        return;
    };
    let ini_path = paths.config_dir().join("gtk-3.0").join("settings.ini");
    let Ok(raw) = fs::read_to_string(ini_path) else {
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
