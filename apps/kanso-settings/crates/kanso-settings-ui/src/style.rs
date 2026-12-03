use gtk::gdk::Screen;
use gtk::prelude::*;
use gtk::{CssProvider, StyleContext, STYLE_PROVIDER_PRIORITY_USER};
use kanso_settings_core::acrylic::{read_theme_mode, ThemeMode};
use kanso_settings_core::paths::KansoPaths;
use std::fs;

const APP_CSS_BODY: &str = r#"
window.kanso-settings-window {
    background-color: @kanso_bg;
    color: @kanso_fg;
}

.kanso-nav-pane {
    background-color: @kanso_bg_elevated;
    border-right: 1px solid @kanso_border;
    padding: 14px 10px 14px 10px;
}

.kanso-brand-title {
    font-size: 16px;
    font-weight: 700;
    color: @kanso_fg;
}

.kanso-brand-subtitle {
    font-size: 11px;
    color: @kanso_fg_muted;
}

.kanso-nav-section {
    font-size: 10px;
    font-weight: 700;
    color: @kanso_fg_muted;
    margin-top: 12px;
    margin-bottom: 4px;
    margin-left: 10px;
}

list.kanso-nav-list {
    background-color: transparent;
}

list.kanso-nav-list row {
    border-radius: 8px;
    padding: 8px 10px;
    margin: 2px 0;
    background-color: transparent;
    color: @kanso_fg;
}

list.kanso-nav-list row:hover {
    background-color: @kanso_hover;
}

list.kanso-nav-list row:selected {
    background-color: @kanso_active;
    color: @kanso_fg;
    font-weight: 600;
}

list.kanso-nav-list row.kanso-nav-header-row,
list.kanso-nav-list row.kanso-nav-header-row:hover,
list.kanso-nav-list row.kanso-nav-header-row:selected {
    background-color: transparent;
    padding: 2px 0;
    margin: 0;
}

.kanso-content-pane {
    background-color: transparent;
}

.kanso-page-title {
    font-size: 22px;
    font-weight: 700;
    color: @kanso_fg;
}

.kanso-page-subtitle {
    font-size: 12px;
    color: @kanso_fg_muted;
}

.kanso-card {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border;
    border-radius: 12px;
    padding: 16px 18px;
}

.kanso-card-title {
    font-size: 14px;
    font-weight: 700;
    color: @kanso_fg;
}

separator.kanso-card-sep {
    background-color: @kanso_border;
    min-height: 1px;
    margin: 4px 0;
}

.kanso-setting-title {
    font-size: 13px;
    font-weight: 600;
    color: @kanso_fg;
}

.kanso-muted {
    font-size: 12px;
    color: @kanso_fg_muted;
}

.kanso-value-badge {
    font-family: monospace;
    font-size: 12px;
    font-weight: 600;
    color: @kanso_fg;
    background-color: @kanso_hover;
    border: 1px solid @kanso_border;
    border-radius: 6px;
    padding: 2px 8px;
}

entry.kanso-value-entry {
    font-family: monospace;
    font-size: 12px;
    font-weight: 600;
    color: @kanso_fg;
    background-color: @kanso_hover;
    border: 1px solid @kanso_border;
    border-radius: 6px;
    padding: 3px 6px;
    min-height: 24px;
}

entry.kanso-value-entry:focus {
    border-color: @kanso_accent;
}

.kanso-unit-label {
    font-size: 11px;
    color: @kanso_fg_muted;
    min-width: 18px;
}

button.kanso-btn-primary {
    background-image: none;
    background-color: @kanso_accent;
    color: @kanso_accent_fg;
    border: 1px solid @kanso_accent;
    border-radius: 8px;
    padding: 7px 14px;
    font-weight: 600;
}

button.kanso-btn-primary:hover {
    opacity: 0.92;
}

scale highlight,
progressbar progress,
switch:checked,
checkbutton check:checked,
radiobutton radio:checked {
    background-color: @kanso_accent;
    border-color: @kanso_accent;
}

button.kanso-accent-circle-btn,
button.kanso-accent-circle-btn:hover,
button.kanso-accent-circle-btn:active,
button.kanso-accent-circle-btn:checked,
button.kanso-accent-circle-btn:focus {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    outline: none;
    min-width: 26px;
    min-height: 26px;
    padding: 0;
    margin: 0;
    border-radius: 999px;
}

separator.kanso-accent-sep {
    background-color: @kanso_border_hi;
    min-width: 1px;
    min-height: 18px;
    margin: 0 2px;
}

.kanso-color-trigger-hex {
    font-family: monospace;
    font-size: 12px;
    font-weight: 600;
    color: @kanso_fg_muted;
    margin-left: 2px;
}

.kanso-color-scope-title {
    font-size: 12px;
    font-weight: 600;
    color: @kanso_fg;
}

.kanso-color-scope-sub {
    font-size: 11px;
    color: @kanso_fg_muted;
}

popover.kanso-color-popover {
    padding: 0;
}

entry.kanso-color-hex-entry {
    min-height: 26px;
    padding: 3px 8px;
}

entry.kanso-hex-invalid,
entry.kanso-hex-invalid:focus {
    border-color: @kanso_urgent;
}

button.kanso-color-mode-btn {
    padding: 4px 10px;
    font-size: 12px;
    min-height: 24px;
}

.kanso-color-chan-label {
    font-family: monospace;
    font-size: 12px;
    font-weight: 700;
    color: @kanso_fg_muted;
}

button.kanso-btn-secondary {
    background-image: none;
    background-color: @kanso_hover;
    color: @kanso_fg;
    border: 1px solid @kanso_border;
    border-radius: 8px;
    padding: 6px 12px;
}

button.kanso-btn-secondary:hover {
    border-color: @kanso_accent;
}

button.kanso-btn-active {
    background-image: none;
    background-color: @kanso_active;
    color: @kanso_fg;
    border: 1px solid @kanso_accent;
    border-radius: 8px;
    padding: 6px 12px;
    font-weight: 600;
}

.kanso-undo-footer {
    background-color: @kanso_bg_elevated;
    border-top: 1px solid @kanso_border;
    padding: 6px 24px;
}

.kanso-footer-status {
    font-size: 11px;
}

button.kanso-icon-btn-sm {
    background-image: none;
    background-color: @kanso_hover;
    color: @kanso_fg;
    border: 1px solid @kanso_border;
    border-radius: 6px;
    padding: 3px 7px;
    min-width: 24px;
    min-height: 24px;
}

button.kanso-icon-btn-sm:hover {
    border-color: @kanso_accent;
    background-color: @kanso_active;
}

button.kanso-icon-btn-sm:disabled {
    opacity: 0.34;
}

.kanso-wallpaper-preview {
    border-radius: 10px;
    border: 1px solid @kanso_border;
}

button.kanso-wallpaper-tile {
    background-image: none;
    background-color: @kanso_hover;
    color: @kanso_fg;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 8px;
}

button.kanso-wallpaper-tile:hover {
    border-color: @kanso_accent;
    background-color: @kanso_active;
}

button.kanso-font-btn {
    background-image: none;
    background-color: @kanso_hover;
    color: @kanso_fg;
    border: 1px solid @kanso_border;
    border-radius: 8px;
    padding: 5px 10px;
}

button.kanso-font-btn:hover,
button.kanso-font-btn:checked {
    border-color: @kanso_accent;
}

popover.kanso-font-popover {
    background-color: @kanso_bg_popover;
    border: 1px solid @kanso_border_hi;
    border-radius: 10px;
}

entry.kanso-font-search {
    background-color: @kanso_hover;
    color: @kanso_fg;
    border: 1px solid @kanso_border;
    border-radius: 7px;
    padding: 4px 8px;
}

entry.kanso-font-search:focus {
    border-color: @kanso_accent;
}

list.kanso-font-list {
    background-color: transparent;
}

list.kanso-font-list row {
    border-radius: 6px;
    padding: 6px 10px;
    margin: 1px 0;
    color: @kanso_fg;
}

list.kanso-font-list row:hover {
    background-color: @kanso_hover;
}

list.kanso-font-list row:selected {
    background-color: @kanso_active;
    color: @kanso_fg;
    font-weight: 600;
}

.kanso-status-ok {
    color: @kanso_accent;
    font-weight: 600;
    font-size: 12px;
}

.kanso-status-warn {
    color: @kanso_urgent;
    font-weight: 600;
    font-size: 12px;
}

.kanso-pkg-row {
    padding: 6px 8px;
    border-bottom: 1px solid @kanso_border;
}

.kanso-mono {
    font-family: monospace;
    font-size: 12px;
}
"#;

const FALLBACK_TOKENS: &str = r#"
@define-color kanso_bg           rgba(22, 22, 22, 0.50);
@define-color kanso_bg_elevated  rgba(32, 32, 32, 0.40);
@define-color kanso_bg_popover   rgba(28, 28, 28, 0.60);
@define-color kanso_bg_bar       rgba(18, 18, 18, 0.48);
@define-color kanso_border       rgba(255, 255, 255, 0.11);
@define-color kanso_border_hi    rgba(255, 255, 255, 0.18);
@define-color kanso_hover        rgba(255, 255, 255, 0.09);
@define-color kanso_active       rgba(96, 165, 250, 0.24);
@define-color kanso_accent       #60a5fa;
@define-color kanso_accent_fg    #141414;
@define-color kanso_fg           #f2f2f2;
@define-color kanso_fg_muted     #a6a6a6;
@define-color kanso_urgent       #f87171;
@define-color window_bg_color    #1c1c1c;
@define-color view_bg_color      #181818;
@define-color headerbar_bg_color #161616;
@define-color sidebar_bg_color   #242424;
@define-color dialog_bg_color    #282828;
@define-color popover_bg_color   #282828;
@define-color accent_bg_color    @kanso_accent;
@define-color accent_color       @kanso_accent;
@define-color accent_fg_color    @kanso_accent_fg;
@define-color theme_selected_bg_color @kanso_accent;
@define-color theme_selected_fg_color @kanso_accent_fg;
"#;

pub fn create_provider(paths: &KansoPaths) -> CssProvider {
    let provider = CssProvider::new();
    reload_provider(&provider, paths);
    if let Some(screen) = Screen::default() {
        // Priority must exceed STYLE_PROVIDER_PRIORITY_USER (800) so live reloads
        // override startup @define-color tokens loaded from ~/.config/gtk-3.0/gtk.css.
        StyleContext::add_provider_for_screen(&screen, &provider, STYLE_PROVIDER_PRIORITY_USER + 1);
    }
    provider
}

pub fn reload_provider(provider: &CssProvider, paths: &KansoPaths) {
    let active_tokens_file = match read_theme_mode(paths) {
        ThemeMode::Dark => paths.tokens_dark_css(),
        ThemeMode::Light => paths.tokens_light_css(),
    };
    let token_defs = fs::read_to_string(&active_tokens_file)
        .or_else(|_| fs::read_to_string(paths.tokens_css()))
        .unwrap_or_else(|_| FALLBACK_TOKENS.to_string());

    let css = format!("{token_defs}\n{APP_CSS_BODY}");
    let _ = provider.load_from_data(css.as_bytes());
}
