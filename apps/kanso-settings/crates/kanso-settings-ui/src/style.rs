use gtk::gdk::Screen;
use gtk::prelude::*;
use gtk::{CssProvider, StyleContext, STYLE_PROVIDER_PRIORITY_USER};
use kanso_settings_core::acrylic::{read_theme_mode, render_default_tokens_css, ThemeMode};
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

.title-4 {
    font-size: 1.3rem;
}

.kanso-brand-title {
    font-size: 1.2rem;
    font-weight: 700;
    color: @kanso_fg;
}

.kanso-brand-subtitle {
    font-size: 0.825rem;
    color: @kanso_fg_muted;
}

.kanso-nav-section {
    font-size: 0.75rem;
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
    font-size: 1.65rem;
    font-weight: 700;
    color: @kanso_fg;
}

.kanso-page-subtitle {
    font-size: 0.9rem;
    color: @kanso_fg_muted;
}

.kanso-card {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border;
    border-radius: 12px;
    padding: 16px 18px;
}

.kanso-card-title {
    font-size: 1.05rem;
    font-weight: 700;
    color: @kanso_fg;
}

separator.kanso-card-sep {
    background-color: @kanso_border;
    min-height: 1px;
    margin: 4px 0;
}

.kanso-setting-title {
    font-size: 0.975rem;
    font-weight: 600;
    color: @kanso_fg;
}

.kanso-muted {
    font-size: 0.9rem;
    color: @kanso_fg_muted;
}

.kanso-value-badge {
    font-family: monospace;
    font-size: 0.9rem;
    font-weight: 600;
    color: @kanso_fg;
    background-color: @kanso_hover;
    border: 1px solid @kanso_border;
    border-radius: 6px;
    padding: 2px 8px;
}

entry.kanso-value-entry {
    font-family: monospace;
    font-size: 0.9rem;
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
    font-size: 0.825rem;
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
    font-size: 0.9rem;
    font-weight: 600;
    color: @kanso_fg_muted;
    margin-left: 2px;
}

.kanso-color-scope-title {
    font-size: 0.9rem;
    font-weight: 600;
    color: @kanso_fg;
}

.kanso-color-scope-sub {
    font-size: 0.825rem;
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
    font-size: 0.9rem;
    min-height: 24px;
}

.kanso-color-chan-label {
    font-family: monospace;
    font-size: 0.9rem;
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
    font-size: 0.825rem;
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
    border: 1px solid @kanso_outline;
    border-radius: 10px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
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
    font-size: 0.9rem;
}

.kanso-status-warn {
    color: @kanso_urgent;
    font-weight: 600;
    font-size: 0.9rem;
}

.kanso-pkg-row {
    padding: 6px 8px;
    border-bottom: 1px solid @kanso_border;
}

.kanso-mono {
    font-family: monospace;
    font-size: 0.9rem;
}

button.kanso-curve-option {
    background-image: none;
    background-color: @kanso_hover;
    color: @kanso_fg;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 8px 12px;
    box-shadow: none;
}

button.kanso-curve-option:hover {
    border-color: @kanso_border_hi;
    background-color: @kanso_active;
}

button.kanso-curve-option.kanso-curve-option-active,
button.kanso-curve-option.kanso-curve-option-active:hover {
    background-color: @kanso_active;
    border-color: @kanso_accent;
}

.kanso-curve-title {
    font-size: 0.975rem;
    font-weight: 600;
    color: @kanso_fg;
}

.kanso-curve-subtitle {
    font-size: 0.825rem;
    color: @kanso_fg_muted;
}

.kanso-curve-plot-frame {
    background-color: @kanso_hover;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 6px;
}

.kanso-display-canvas-frame {
    background-color: @kanso_hover;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 4px;
}

.kanso-display-pending-bar {
    background-color: @kanso_active;
    border: 1px solid @kanso_accent;
    border-radius: 10px;
    padding: 10px 14px;
}

button.kanso-display-pill {
    background-image: none;
    background-color: @kanso_hover;
    color: @kanso_fg;
    border: 1px solid @kanso_border;
    border-radius: 8px;
    padding: 5px 11px;
    font-size: 0.9rem;
}

button.kanso-display-pill:hover {
    border-color: @kanso_border_hi;
    background-color: @kanso_active;
}

button.kanso-display-pill.kanso-display-pill-active {
    background-color: @kanso_accent;
    color: @kanso_accent_fg;
    border-color: @kanso_accent;
    font-weight: 600;
}

window.kanso-identify-window {
    background-color: transparent;
}

.kanso-identify-badge {
    background-color: rgba(20, 20, 22, 0.90);
    color: #f4f4f6;
    border: 2px solid @kanso_accent;
    border-radius: 14px;
    padding: 14px 22px;
}

.kanso-identify-number {
    font-size: 2.8rem;
    font-weight: 800;
    color: @kanso_accent;
}

.kanso-identify-name {
    font-size: 1.05rem;
    font-weight: 700;
    color: #f4f4f6;
}

.kanso-identify-meta {
    font-size: 0.85rem;
    color: rgba(244, 244, 246, 0.72);
}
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
    let mode = read_theme_mode(paths);
    let active_tokens_file = match mode {
        ThemeMode::Dark => paths.tokens_dark_css(),
        ThemeMode::Light => paths.tokens_light_css(),
    };
    let token_defs = fs::read_to_string(&active_tokens_file)
        .or_else(|_| fs::read_to_string(paths.tokens_css()))
        .unwrap_or_else(|_| render_default_tokens_css(mode));

    let css = format!("{token_defs}\n{APP_CSS_BODY}");
    let _ = provider.load_from_data(css.as_bytes());
}
