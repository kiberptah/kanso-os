use gtk::gdk::Screen;
use gtk::prelude::*;
use gtk::{CssProvider, Settings, StyleContext, STYLE_PROVIDER_PRIORITY_APPLICATION};
use kanso_settings_core::acrylic::{
    read_theme_mode, render_default_tokens_css, render_geometry_css, ThemeMode,
};
use kanso_settings_core::paths::KansoPaths;
use kanso_settings_core::typography::load_typography_css;
use std::cell::RefCell;
use std::fs;

const APP_CSS_BODY: &str = r#"
window.kanso-settings-window {
    background-color: @kanso_bg;
    color: @kanso_fg;
}

window.popup,
window.popup.background,
window.menu,
window.menu.background,
window.popup decoration,
window.menu decoration,
window.kanso-dropdown-popup-window,
window.kanso-dropdown-popup-window.background {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

.kanso-nav-pane {
    background-color: @kanso_bg_elevated;
    border-right: 1px solid @kanso_border;
    padding: 14px 10px 14px 10px;
}

.kanso-main-shell.kanso-main-shell-clamped .kanso-nav-pane {
    box-shadow: inset 1px 0 0 @kanso_border;
}

.kanso-main-shell.kanso-main-shell-clamped .kanso-content-pane,
.kanso-main-shell.kanso-main-shell-clamped .kanso-undo-footer {
    box-shadow: inset -1px 0 0 @kanso_border;
}

.kanso-brand-title {
    color: @kanso_fg;
}

.kanso-brand-subtitle {
    color: @kanso_fg_muted;
}

.kanso-nav-section {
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
    color: @kanso_fg;
}

.kanso-page-subtitle {
    color: @kanso_fg_muted;
}

.kanso-card {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border;
    border-radius: 12px;
    padding: 16px 18px;
}

.kanso-card-title {
    color: @kanso_fg;
}

separator.kanso-card-sep {
    background-color: @kanso_border;
    min-height: 1px;
    margin: 4px 0;
}

.kanso-setting-title {
    color: @kanso_fg;
    transition: color 120ms ease-out;
}

.kanso-muted {
    color: @kanso_fg_muted;
    transition: color 120ms ease-out;
}

.kanso-value-badge {
    color: @kanso_fg;
    background-color: @kanso_hover;
    border: 1px solid @kanso_border;
    border-radius: 6px;
    padding: 2px 8px;
}

entry.kanso-value-entry {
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

.kanso-value-field {
    background-color: @kanso_hover;
    border: 1px solid @kanso_border;
    border-radius: 6px;
    padding: 0 7px 0 6px;
    min-height: 28px;
}

.kanso-value-field.kanso-value-field-focused {
    border-color: @kanso_accent;
}

.kanso-value-field.kanso-value-field-disabled {
    opacity: 0.55;
}

entry.kanso-value-field-entry,
entry.kanso-value-field-entry:focus,
entry.kanso-value-field-entry:hover,
entry.kanso-value-field-entry:disabled {
    color: @kanso_fg;
    background-color: transparent;
    background-image: none;
    border: none;
    border-radius: 0;
    box-shadow: none;
    outline: none;
    outline-width: 0;
    padding: 3px 0;
    margin: 0;
    min-height: 22px;
    min-width: 0;
}

.kanso-value-unit {
    color: @kanso_fg_muted;
    padding: 0;
    margin: 0;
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
    color: @kanso_fg_muted;
    margin-left: 2px;
}

.kanso-color-scope-title {
    color: @kanso_fg;
    transition: color 120ms ease-out;
}

.kanso-color-scope-sub {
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
    min-height: 24px;
}

.kanso-color-chan-label {
    color: @kanso_fg_muted;
    transition: color 120ms ease-out;
}

/* Highlighted setting label while its control is hovered, pressed, open, or focused. */
label.kanso-setting-title-active {
    color: @kanso_accent;
    transition: color 120ms ease-out;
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

button.kanso-font-btn:disabled,
button.kanso-font-btn:disabled:hover,
button.kanso-font-btn:disabled:checked {
    background-color: transparent;
    color: @kanso_fg_muted;
    border-color: @kanso_border;
    opacity: 0.45;
}

button.kanso-font-btn:disabled label,
button.kanso-font-btn:disabled image {
    color: @kanso_fg_muted;
}

popover.kanso-font-popover {
    background-color: @kanso_bg_popover;
    border: 1px solid @kanso_shell_outline;
    border-radius: 10px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
}

menu.kanso-dropdown-menu {
    background-color: @kanso_bg_popover;
    border: 1px solid @kanso_shell_outline;
    border-radius: 10px;
    padding: 6px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    min-width: 0px;
}

menuitem.kanso-dropdown-item {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 6px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg;
    min-width: 0px;
    padding: 6px 10px;
    margin: 1px 0px;
}

menuitem.kanso-dropdown-item:hover,
menuitem.kanso-dropdown-item:focus {
    background-color: @kanso_hover;
    border-color: @kanso_border;
}

menuitem.kanso-dropdown-item.kanso-dropdown-item-selected {
    background-color: @kanso_active;
    color: @kanso_fg;
    font-weight: 600;
}

menuitem.kanso-dropdown-item.kanso-dropdown-item-selected:hover,
menuitem.kanso-dropdown-item.kanso-dropdown-item-selected:focus {
    background-color: @kanso_active;
    border-color: @kanso_accent;
}

.kanso-dropdown-surface {
    background-color: @kanso_bg_popover;
    border: 1px solid @kanso_shell_outline;
    border-radius: 10px;
    padding: 8px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
}

scrolledwindow.kanso-font-scroll,
scrolledwindow.kanso-font-scroll > viewport {
    background-color: transparent;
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
}

.kanso-status-warn {
    color: @kanso_urgent;
    font-weight: 600;
}

.kanso-pkg-row {
    padding: 6px 8px;
    border-bottom: 1px solid @kanso_border;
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
    color: @kanso_fg;
}

.kanso-curve-subtitle {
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

.kanso-pill-flow flowboxchild,
.kanso-pill-flow flowboxchild:hover,
.kanso-pill-flow flowboxchild:selected {
    background-color: transparent;
    padding: 0;
    margin: 0;
    border: none;
    outline: none;
}

button.kanso-display-pill {
    background-image: none;
    background-color: @kanso_hover;
    color: @kanso_fg;
    border: 1px solid @kanso_border;
    border-radius: 8px;
    padding: 5px 11px;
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
    background-color: @kanso_bg_popover;
    color: @kanso_fg;
    border: 2px solid @kanso_accent;
    border-radius: 14px;
    padding: 14px 22px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
}

.kanso-identify-number {
    font-size: 2.8rem;
    font-weight: 800;
    color: @kanso_accent;
}

.kanso-identify-name {
    color: @kanso_fg;
}

.kanso-identify-meta {
    color: @kanso_fg_muted;
}

.kanso-lang-row {
    background-color: @kanso_hover;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 9px 12px;
}

.kanso-lang-row.kanso-lang-row-active {
    background-color: @kanso_active;
    border-color: @kanso_accent;
}

.kanso-lang-code-badge {
    background-color: @kanso_bg_elevated;
    color: @kanso_fg;
    border: 1px solid @kanso_border;
    border-radius: 6px;
    padding: 3px 8px;
    min-width: 34px;
}

.kanso-lang-code-badge.kanso-lang-code-active {
    background-color: @kanso_accent;
    color: @kanso_accent_fg;
    border-color: @kanso_accent;
}

.kanso-badge-accent {
    background-color: @kanso_active;
    color: @kanso_accent_text;
    border: 1px solid @kanso_accent_edge;
    border-radius: 999px;
    padding: 1px 8px;
}

.kanso-badge-warn {
    background-color: @kanso_urgent_subtle;
    color: @kanso_urgent;
    border: 1px solid @kanso_urgent_edge;
    border-radius: 999px;
    padding: 1px 8px;
}

.kanso-keycap {
    background-color: @kanso_bg_elevated;
    color: @kanso_fg;
    border: 1px solid @kanso_border_hi;
    border-radius: 6px;
    padding: 2px 8px;
    box-shadow: inset 0 -1px 0 @kanso_border;
}

.kanso-keycap-plus {
    color: @kanso_fg_muted;
}

.kanso-info-banner {
    background-color: @kanso_hover;
    border: 1px solid @kanso_border_hi;
    border-radius: 10px;
    padding: 10px 12px;
}

.kanso-info-banner.kanso-info-banner-warn {
    border-color: @kanso_urgent_edge;
}

.kanso-info-banner.kanso-info-banner-accent {
    background-color: @kanso_accent_subtle;
    border-color: @kanso_accent_edge;
}

.kanso-preview-box {
    background-color: @kanso_hover;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 10px 14px;
}

.kanso-time-hero {
    padding: 12px 16px;
}

.kanso-time-hero-clock {
    font-size: 2.05rem;
    font-weight: 700;
    color: @kanso_fg;
}

.kanso-badge-neutral {
    background-color: @kanso_bg_elevated;
    color: @kanso_fg_muted;
    border: 1px solid @kanso_border;
    border-radius: 999px;
    padding: 1px 8px;
}

.kanso-time-manual-box {
    padding: 12px 14px;
}

spinbutton.kanso-time-spin {
    background-color: @kanso_bg_elevated;
    color: @kanso_fg;
    border: 1px solid @kanso_border;
    border-radius: 7px;
    min-height: 28px;
}

spinbutton.kanso-time-spin:focus-within {
    border-color: @kanso_accent;
}

spinbutton.kanso-time-spin entry {
    background-color: transparent;
    border: none;
    box-shadow: none;
    padding: 2px 4px;
    min-width: 28px;
}

spinbutton.kanso-time-spin button {
    background-color: transparent;
    background-image: none;
    border: none;
    border-left: 1px solid @kanso_border;
    color: @kanso_fg_muted;
    padding: 0 5px;
    min-width: 18px;
}

spinbutton.kanso-time-spin button:hover {
    background-color: @kanso_hover;
    color: @kanso_fg;
}

.kanso-time-sep {
    color: @kanso_fg_muted;
    font-weight: 600;
}

.kanso-tz-time-pill {
    color: @kanso_fg;
    background-color: @kanso_hover;
    border: 1px solid @kanso_border;
    border-radius: 6px;
    padding: 2px 7px;
}

entry.kanso-test-entry {
    background-color: @kanso_hover;
    color: @kanso_fg;
    border: 1px solid @kanso_border;
    border-radius: 8px;
    padding: 6px 10px;
}

entry.kanso-test-entry:focus {
    border-color: @kanso_accent;
}

button.kanso-record-btn.kanso-recording {
    background-image: none;
    background-color: @kanso_accent;
    color: @kanso_accent_fg;
    border: 1px solid @kanso_accent;
    border-radius: 8px;
    padding: 6px 12px;
    font-weight: 600;
}

.kanso-ws-index-badge {
    background-color: @kanso_hover;
    color: @kanso_fg_muted;
    border: 1px solid @kanso_border;
    border-radius: 6px;
    padding: 3px 6px;
    min-width: 28px;
}

.kanso-ws-shortcut-row {
    padding: 2px 0;
}

button.kanso-sound-device-row {
    background-image: none;
    background-color: @kanso_hover;
    color: @kanso_fg;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 9px 12px;
    box-shadow: none;
}

button.kanso-sound-device-row:hover {
    border-color: @kanso_border_hi;
    background-color: @kanso_active;
}

button.kanso-sound-device-row.kanso-sound-device-active,
button.kanso-sound-device-row.kanso-sound-device-active:hover {
    background-color: @kanso_active;
    border-color: @kanso_accent;
}

.kanso-sound-devices-loading {
    opacity: 0.34;
}

.kanso-sound-loading-overlay {
    background-color: @kanso_bg_recessed;
    border-radius: 10px;
}

.kanso-sound-split-tree {
    margin-top: 4px;
}

.kanso-sound-split-tree-header {
    padding: 2px 2px 2px 2px;
}

.kanso-sound-app-row {
    background-color: @kanso_hover;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 10px 12px;
}

button.kanso-sound-mute-btn {
    background-image: none;
    background-color: @kanso_hover;
    color: @kanso_fg;
    border: 1px solid @kanso_border;
    border-radius: 8px;
    padding: 4px 6px;
    min-width: 28px;
    min-height: 28px;
    box-shadow: none;
}

button.kanso-sound-mute-btn:hover {
    border-color: @kanso_accent;
    background-color: @kanso_active;
}

button.kanso-sound-mute-btn.kanso-sound-mute-active {
    background-color: @kanso_urgent_subtle;
    border-color: @kanso_urgent_edge;
    color: @kanso_urgent;
}

.kanso-sound-meter {
    background-color: transparent;
}

.kanso-sound-route-row {
    background-color: @kanso_hover;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 9px 12px;
}

.kanso-sound-hw-row {
    border: 1px solid transparent;
    border-radius: 10px;
    padding: 4px 6px;
    transition: background-color 140ms ease-out, border-color 140ms ease-out;
}

.kanso-sound-hw-row.kanso-sound-parent-highlight {
    background-color: @kanso_accent_subtle;
    border-color: @kanso_accent_edge;
}

.kanso-sound-builder-box {
    background-color: @kanso_hover;
    border: 1px solid @kanso_border_hi;
    border-radius: 10px;
    padding: 12px 14px;
}

.kanso-sound-pair-row {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border;
    border-radius: 8px;
    padding: 8px 10px;
}

button.kanso-sound-test-ch-btn {
    background-image: none;
    background-color: @kanso_hover;
    color: @kanso_fg;
    border: 1px solid @kanso_border;
    border-radius: 6px;
    padding: 3px 7px;
    min-height: 24px;
}

button.kanso-sound-test-ch-btn:hover {
    border-color: @kanso_accent;
    background-color: @kanso_active;
}

button.kanso-sound-template-btn {
    background-image: none;
    background-color: @kanso_bg_elevated;
    color: @kanso_fg;
    border: 1px solid @kanso_border;
    border-radius: 9px;
    padding: 9px 11px;
    box-shadow: none;
}

button.kanso-sound-template-btn:hover {
    border-color: @kanso_accent;
    background-color: @kanso_active;
}

.kanso-sound-diag-row {
    padding: 4px 2px;
}
"#;

thread_local! {
    static LAST_LOADED_CSS: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Returns `true` when `theme_name` is one of Kanso's live-reloading GTK theme wrappers
/// (`Kanso-{a,b}{,-dark}`), which already supply `@kanso_*` tokens directly through GTK's theme
/// cascade so `kanso-settings` does not need to shadow them with a higher-priority copy.
pub fn is_live_kanso_gtk_theme(theme_name: &str) -> bool {
    matches!(
        theme_name.trim(),
        "Kanso-a" | "Kanso-a-dark" | "Kanso-b" | "Kanso-b-dark"
    )
}

fn active_theme_supplies_kanso_tokens() -> bool {
    Settings::default()
        .and_then(|s| s.gtk_theme_name())
        .is_some_and(|name| is_live_kanso_gtk_theme(name.as_str()))
}

pub fn build_stylesheet(paths: &KansoPaths, inherit_theme_tokens: bool) -> String {
    let typography_defs = load_typography_css(paths);
    let geometry_defs = fs::read_to_string(paths.geometry_css())
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .or_else(|| {
            fs::read_to_string("/etc/skel/.config/kanso/geometry.css")
                .ok()
                .filter(|raw| !raw.trim().is_empty())
        })
        .unwrap_or_else(|| render_geometry_css(20));
    if inherit_theme_tokens {
        return format!("{typography_defs}\n{APP_CSS_BODY}\n{geometry_defs}");
    }
    let mode = read_theme_mode(paths);
    let (skel_tokens_path, active_tokens_file) = match mode {
        ThemeMode::Dark => (
            "/etc/skel/.config/kanso/tokens-dark.css",
            paths.tokens_dark_css(),
        ),
        ThemeMode::Light => (
            "/etc/skel/.config/kanso/tokens-light.css",
            paths.tokens_light_css(),
        ),
    };
    let base_tokens = fs::read_to_string(skel_tokens_path)
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .unwrap_or_else(|| render_default_tokens_css(mode));
    let user_tokens = fs::read_to_string(&active_tokens_file)
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .or_else(|| {
            fs::read_to_string(paths.tokens_css())
                .ok()
                .filter(|raw| !raw.trim().is_empty() && !raw.contains("@import"))
        })
        .unwrap_or_default();

    format!("{base_tokens}\n{user_tokens}\n{typography_defs}\n{APP_CSS_BODY}\n{geometry_defs}")
}

pub fn create_provider(paths: &KansoPaths) -> CssProvider {
    let provider = CssProvider::new();
    reload_provider(&provider, paths);
    if let Some(screen) = Screen::default() {
        StyleContext::add_provider_for_screen(
            &screen,
            &provider,
            STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
    if let Some(settings) = Settings::default() {
        let provider_ref = provider.clone();
        let paths_clone = paths.clone();
        settings.connect_notify_local(Some("gtk-theme-name"), move |_, _| {
            reload_provider(&provider_ref, &paths_clone);
        });
    }
    provider
}

pub fn reload_provider(provider: &CssProvider, paths: &KansoPaths) {
    let inherit = active_theme_supplies_kanso_tokens();
    let css = build_stylesheet(paths, inherit);
    let changed = LAST_LOADED_CSS.with(|slot| {
        let mut prev = slot.borrow_mut();
        if *prev == css {
            false
        } else {
            *prev = css.clone();
            true
        }
    });
    if changed {
        let _ = provider.load_from_data(css.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::{build_stylesheet, is_live_kanso_gtk_theme, APP_CSS_BODY};
    use kanso_settings_core::paths::KansoPaths;

    #[test]
    fn dropdown_buttons_define_disabled_style() {
        assert!(
            APP_CSS_BODY.contains("button.kanso-font-btn:disabled"),
            "dropdown buttons must style :disabled state so insensitive dropdowns appear greyed out"
        );
    }

    #[test]
    fn inherits_tokens_from_live_kanso_gtk_themes_and_falls_back_otherwise() {
        assert!(is_live_kanso_gtk_theme("Kanso-a"));
        assert!(is_live_kanso_gtk_theme("Kanso-a-dark"));
        assert!(is_live_kanso_gtk_theme("Kanso-b"));
        assert!(is_live_kanso_gtk_theme("Kanso-b-dark"));
        assert!(!is_live_kanso_gtk_theme("adw-gtk3-dark"));
        assert!(!is_live_kanso_gtk_theme("Adwaita"));

        let missing = std::env::temp_dir().join("kanso-settings-style-unit-test-nonexistent");
        let paths = KansoPaths::new(&missing, missing.join("sys"));

        let inherited = build_stylesheet(&paths, true);
        assert!(
            !inherited.contains("@define-color kanso_bg"),
            "live Kanso GTK themes must not have their @define-color tokens shadowed"
        );
        assert!(inherited.contains("window.kanso-settings-window"));

        let fallback = build_stylesheet(&paths, false);
        assert!(
            fallback.contains("@define-color kanso_bg"),
            "non-Kanso themes must still receive fallback @define-color tokens"
        );
        assert!(fallback.contains("window.kanso-settings-window"));
    }
}
