use gtk::gdk::Screen;
use gtk::prelude::{CssProviderExt, ObjectExt};
use gtk::{CssProvider, Settings, StyleContext, STYLE_PROVIDER_PRIORITY_USER};
use kanso_launcher_core::paths::{read_theme_mode, KansoLauncherPaths, ThemeMode};
use kanso_launcher_core::taskbar::AnchorGeometry;
use std::fs;

const FALLBACK_TOKENS: &str = r#"
@define-color kanso_bg           rgba(22, 22, 22, 0.70);
@define-color kanso_bg_elevated  rgba(32, 32, 32, 0.20);
@define-color kanso_bg_popover   rgba(28, 28, 28, 0.80);
@define-color kanso_bg_bar       rgba(18, 18, 18, 0.68);
@define-color kanso_border       rgba(255, 255, 255, 0.11);
@define-color kanso_border_hi    rgba(255, 255, 255, 0.18);
@define-color kanso_hover        rgba(255, 255, 255, 0.09);
@define-color kanso_active       rgba(53, 132, 228, 0.24);
@define-color kanso_accent       #3584e4;
@define-color kanso_accent_fg    #ffffff;
@define-color kanso_fg           #f2f2f2;
@define-color kanso_fg_muted     #a6a6a6;
@define-color kanso_urgent       #f87171;
@define-color popover_bg_color   #282828;
"#;

const STATIC_LAUNCHER_CSS: &str = r#"
window.kanso-launcher-window,
window.kanso-launcher-backdrop {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

.kanso-search-bar {
    padding: 10px 10px;
    border-bottom: 1px solid @kanso_border;
    background-color: transparent;
}

entry.kanso-search-entry {
    background-color: @kanso_bg_elevated;
    background-image: none;
    color: @kanso_fg;
    caret-color: @kanso_fg;
    border: 1px solid @kanso_border;
    border-radius: 8px;
    padding: 7px 10px;
    min-height: 20px;
    box-shadow: none;
}

entry.kanso-search-entry:focus {
    border-color: @kanso_accent;
    box-shadow: none;
}

entry.kanso-search-entry image {
    color: @kanso_fg_muted;
}

.kanso-launcher-sidebar {
    background-color: @kanso_bg_elevated;
    border-right: 1px solid @kanso_border;
    padding: 8px 8px;
}

list.kanso-category-list {
    background-color: transparent;
    padding: 0px;
}

list.kanso-category-list row {
    border-radius: 8px;
    padding: 6px 10px;
    margin: 1px 0;
    background-color: transparent;
    color: @kanso_fg;
    outline-style: none;
}

list.kanso-category-list row:hover {
    background-color: @kanso_hover;
}

list.kanso-category-list row:selected {
    background-color: @kanso_active;
    color: @kanso_fg;
}

list.kanso-category-list row:selected .kanso-category-label {
    font-weight: 700;
}

.kanso-category-icon {
    color: @kanso_fg_muted;
    margin-right: 8px;
}

list.kanso-category-list row:selected .kanso-category-icon {
    color: @kanso_accent;
}

.kanso-category-label {
    font-weight: 700;
    font-size: 13pt;
    color: @kanso_fg;
}

.kanso-category-count {
    font-size: 11px;
    color: @kanso_fg_muted;
}

.kanso-launcher-content {
    background-color: transparent;
}

.kanso-action-rail {
    background-color: @kanso_bg_elevated;
    border-left: 1px solid @kanso_border;
    padding: 8px 6px;
}

button.kanso-rail-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 8px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg;
    min-width: 34px;
    min-height: 34px;
    padding: 0px;
    margin: 0px;
}

button.kanso-rail-btn:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border;
}

button.kanso-rail-btn:active,
button.kanso-rail-btn.active {
    background-color: @kanso_active;
    border-color: @kanso_accent;
    color: @kanso_fg;
}

popover.kanso-power-popover {
    background-color: alpha(@popover_bg_color, 0.95);
    border: 1px solid @kanso_border_hi;
    border-radius: 10px;
    padding: 6px;
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.42);
}

.kanso-power-menu {
    background-color: transparent;
    min-width: 156px;
}

button.kanso-power-item {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 7px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg;
    padding: 7px 10px;
    margin: 1px 0px;
}

button.kanso-power-item:hover,
button.kanso-power-item:focus {
    background-color: @kanso_hover;
    border-color: @kanso_border;
}

button.kanso-power-item-danger:hover,
button.kanso-power-item-danger:focus {
    background-color: alpha(@kanso_urgent, 0.22);
    border-color: alpha(@kanso_urgent, 0.48);
    color: @kanso_fg;
}

.kanso-power-item-icon {
    color: @kanso_fg_muted;
    margin-right: 10px;
}

button.kanso-power-item-danger:hover .kanso-power-item-icon,
button.kanso-power-item-danger:focus .kanso-power-item-icon {
    color: @kanso_urgent;
}

.kanso-power-item-label {
    font-weight: 500;
    color: @kanso_fg;
}

separator.kanso-power-sep {
    background-color: @kanso_border;
    min-height: 1px;
    margin: 4px 6px;
}

.kanso-scroll,
.kanso-scroll > viewport {
    background-color: transparent;
}

list.kanso-app-list {
    background-color: transparent;
    padding: 6px 4px 6px 8px;
}

list.kanso-app-list row {
    border-radius: 8px;
    padding: 6px 8px;
    margin: 1px 0;
    background-color: transparent;
    color: @kanso_fg;
    outline-style: none;
}

list.kanso-app-list row:hover {
    background-color: @kanso_hover;
}

list.kanso-app-list row:selected {
    background-color: @kanso_active;
    color: @kanso_fg;
}

list.kanso-app-list row.kanso-section-header-row,
list.kanso-app-list row.kanso-section-header-row:hover,
list.kanso-app-list row.kanso-section-header-row:selected {
    background-color: transparent;
    border-radius: 0px;
    padding: 10px 8px 4px 8px;
    margin: 0px;
}

list.kanso-app-list row.kanso-section-header-row.kanso-section-header-first {
    padding-top: 2px;
}

.kanso-section-header-label {
    font-size: 11px;
    font-weight: 700;
    color: @kanso_fg_muted;
}

.kanso-app-icon {
    margin-right: 10px;
}

.kanso-app-title {
    font-weight: 500;
    color: @kanso_fg;
}

.kanso-app-subtitle {
    font-size: 11px;
    color: @kanso_fg_muted;
}

.kanso-empty-state {
    color: @kanso_fg_muted;
    padding: 24px;
}

.kanso-scroll scrollbar,
.kanso-scroll scrollbar:hover,
.kanso-scroll scrollbar trough,
.kanso-scroll scrollbar trough:hover {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    margin: 0px;
    padding: 0px;
    min-width: 10px;
    opacity: 1;
    transition: none;
}

.kanso-scroll scrollbar slider,
.kanso-scroll scrollbar slider:hover,
.kanso-scroll scrollbar slider:active,
.kanso-scroll scrollbar slider:hover:active {
    min-width: 6px;
    min-height: 36px;
    margin: 4px 2px;
    border: none;
    border-radius: 99px;
    background-clip: border-box;
    background-color: @kanso_border_hi;
    opacity: 1;
    transition: none;
}

.kanso-scroll scrollbar slider:hover {
    background-color: @kanso_fg_muted;
}

.kanso-scroll scrollbar slider:active,
.kanso-scroll scrollbar slider:hover:active {
    background-color: @kanso_fg;
}

.kanso-scroll scrollbar slider:disabled {
    background-color: transparent;
}
"#;

pub fn create_provider(paths: &KansoLauncherPaths, geo: &AnchorGeometry) -> CssProvider {
    let provider = CssProvider::new();
    reload_provider(&provider, paths, geo);
    if let Some(screen) = Screen::default() {
        StyleContext::add_provider_for_screen(&screen, &provider, STYLE_PROVIDER_PRIORITY_USER + 1);
    }
    provider
}

pub fn reload_provider(provider: &CssProvider, paths: &KansoLauncherPaths, geo: &AnchorGeometry) {
    sync_gtk_settings(paths);

    let active_tokens_file = match read_theme_mode(paths) {
        ThemeMode::Dark => paths.tokens_dark_css(),
        ThemeMode::Light => paths.tokens_light_css(),
    };
    let token_defs = fs::read_to_string(&active_tokens_file)
        .or_else(|_| fs::read_to_string(paths.tokens_css()))
        .unwrap_or_else(|_| FALLBACK_TOKENS.to_string());

    let [r_tl, r_tr, r_br, r_bl] = geo.corner_radii;
    let [b_t, b_r, b_b, b_l] = geo.border_widths;

    let frame_css = format!(
        r#"
.kanso-launcher-frame {{
    background-color: @kanso_bg_popover;
    color: @kanso_fg;
    border-style: solid;
    border-color: @kanso_border;
    border-width: {b_t}px {b_r}px {b_b}px {b_l}px;
    border-radius: {r_tl}px {r_tr}px {r_br}px {r_bl}px;
}}
.kanso-search-bar {{
    border-radius: {r_tl}px {r_tr}px 0px 0px;
}}
.kanso-launcher-sidebar {{
    border-radius: 0px 0px 0px {r_bl}px;
}}
.kanso-action-rail {{
    border-radius: 0px 0px {r_br}px 0px;
}}
"#
    );

    let css = format!("{token_defs}\n{STATIC_LAUNCHER_CSS}\n{frame_css}");
    let _ = provider.load_from_data(css.as_bytes());
}

/// Syncs live GTK3 theme, icon theme, font, and dark preference from
/// `~/.config/gtk-3.0/settings.ini` so the resident daemon reflects changes
/// from `kanso-theme-toggle` and `kanso-settings` immediately without restart.
fn sync_gtk_settings(paths: &KansoLauncherPaths) {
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
