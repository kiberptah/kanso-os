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
    background: @kanso_bg;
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

.settings-symbol { color: @kanso_accent_text; }
.ku-sidebar viewport, .ku-sidebar scrolledwindow, .kanso-content-pane > viewport {
    background: transparent;
    border: 0;
}

.kanso-content-pane {
    background-color: transparent;
}

.kanso-page-title {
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

progressbar progress {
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

/* In-window pickers cannot receive compositor blur behind their labels. */
popover.kanso-color-popover {
    background: @ku_dropdown_face;
    border: 1px solid @kanso_border;
    padding: 0;
}

entry.kanso-hex-invalid,
entry.kanso-hex-invalid:focus {
    border-color: @kanso_urgent;
}

.kanso-color-chan-label {
    color: @kanso_fg_muted;
    transition: color 120ms ease-out;
}

/* Highlighted setting label while its control is hovered, pressed, open, or focused. */
label.kanso-setting-title-active {
    color: @kanso_accent_text;
    transition: color 120ms ease-out;
}

.kanso-undo-footer {
    background-color: @kanso_bg_elevated;
    border-top: 1px solid @kanso_border;
    padding: 6px 24px;
}
.kanso-undo-footer label.kanso-status-ok { color: @kanso_fg_muted; font-weight: 400; }
.kanso-undo-footer button.ku-button:disabled { background: transparent; opacity: 0.55; }

.kanso-wallpaper-strip-host {
    border: 1px solid transparent;
    border-radius: 12px;
    box-shadow: none;
    outline: none;
    transition: border-color 140ms ease-out, background-color 140ms ease-out;
}

.kanso-wallpaper-strip-host:drop(active),
.kanso-wallpaper-strip-host:drop(active):focus {
    box-shadow: none;
    outline: none;
}

.kanso-wallpaper-strip-host.kanso-wallpaper-drop-active {
    border: 1px dashed @kanso_accent;
    background-color: @kanso_accent_subtle;
    box-shadow: none;
    padding: 4px;
}

scrolledwindow.kanso-wallpaper-scroller,
scrolledwindow.kanso-wallpaper-scroller > viewport {
    background-color: transparent;
    border: none;
}

button.kanso-wallpaper-nav-btn {
    min-width: 28px;
    min-height: 28px;
    padding: 0;
    margin: 0;
    border-radius: 999px;
    border: 1px solid @kanso_border_hi;
    background-color: @kanso_bg_popover;
    background-image: none;
    color: @kanso_fg;
    opacity: 0.92;
    transition: opacity 120ms ease-out, background-color 120ms ease-out, border-color 120ms ease-out;
}

button.kanso-wallpaper-nav-btn:hover {
    opacity: 1;
    border-color: @kanso_accent_edge;
    background-color: @kanso_bg_elevated;
}

button.kanso-wallpaper-tile-btn,
button.kanso-wallpaper-tile-btn:hover,
button.kanso-wallpaper-tile-btn:active,
button.kanso-wallpaper-tile-btn:checked,
button.kanso-wallpaper-tile-btn:focus {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    outline: none;
    padding: 0;
    margin: 0;
    border-radius: 8px;
}

button.kanso-wallpaper-tile-btn.ku-key-target:focus,
window.keyboard-focus button.kanso-wallpaper-tile-btn:focus {
    box-shadow: 0 0 0 2px @kanso_focus_ring;
}

button.kanso-wallpaper-remove-btn {
    min-width: 20px;
    min-height: 20px;
    padding: 0;
    margin: 0;
    border-radius: 999px;
    border: 1px solid @kanso_border_hi;
    background-color: @kanso_bg_popover;
    background-image: none;
    color: @kanso_fg;
    opacity: 0;
    transition: opacity 120ms ease-out, background-color 120ms ease-out, color 120ms ease-out;
}

.kanso-wallpaper-tile-wrap:hover button.kanso-wallpaper-remove-btn,
button.kanso-wallpaper-remove-btn:focus {
    opacity: 0.94;
}

button.kanso-wallpaper-remove-btn:hover {
    opacity: 1;
    background-color: @kanso_close_hover;
    border-color: transparent;
    color: @kanso_close_fg;
}

button.kanso-wallpaper-add-tile {
    background-color: @kanso_control_bg;
    background-image: none;
    border: 1px dashed @kanso_border_hi;
    border-radius: 8px;
    box-shadow: none;
    padding: 6px;
    transition: background-color 140ms ease-out, border-color 140ms ease-out;
}

button.kanso-wallpaper-add-tile:hover {
    background-color: @kanso_hover;
    border-color: @kanso_accent_edge;
}

button.kanso-wallpaper-add-tile:hover label,
button.kanso-wallpaper-add-tile:hover image {
    color: @kanso_fg;
}

button.kanso-wallpaper-add-tile:active {
    background-color: @kanso_pressed;
}

button.kanso-wallpaper-add-tile.ku-key-target:focus,
window.keyboard-focus button.kanso-wallpaper-add-tile:focus {
    border-color: @kanso_focus_ring;
    box-shadow: 0 0 0 2px @kanso_focus_ring;
}
button.kanso-accent-circle-btn.ku-key-target:focus,
window.keyboard-focus button.kanso-accent-circle-btn:focus {
    box-shadow: 0 0 7px 2px @ku_control_focus;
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

.kanso-dropdown-surface {
    background-color: @ku_dropdown_face;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 8px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
}

scrolledwindow.kanso-font-scroll,
scrolledwindow.kanso-font-scroll > viewport {
    background-color: transparent;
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
    border-radius: 9px;
    padding: 9px 12px;
}
.kanso-lang-row.kanso-lang-row-active { background: @kanso_active; }
.kanso-lang-code-badge {
    color: @kanso_fg_muted;
    padding: 3px 6px;
    min-width: 34px;
}
.kanso-lang-code-badge.kanso-lang-code-active { color: @kanso_accent_text; }

.kanso-badge-accent {
    background-color: @kanso_active;
    color: @kanso_accent_text;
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

spinbutton.ku-entry, .ku-settings .kanso-value-field {
    min-height: 34px;
    border-radius: 9px;
    background: @kanso_bg_recessed;
    box-shadow: inset 0 2px 3px @ku_field_shadow, inset 0 -1px @kanso_top_bevel;
}
spinbutton.ku-entry:focus, .ku-settings .kanso-value-field.kanso-value-field-focused {
    border-color: @kanso_focus_ring;
}
.ku-settings label.kanso-value-badge {
    border: 0;
    background: transparent;
    padding: 0;
}
.ku-settings button.ku-button.kanso-display-pill-active,
.ku-settings button.ku-button.kanso-btn-active {
    background: @kanso_active;
    color: @kanso_accent_text;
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
    padding: 8px 0;
}

button.ku-button.kanso-sound-mute-active {
    background-color: @kanso_urgent_subtle;
    color: @kanso_urgent;
}

.kanso-sound-meter {
    background-color: transparent;
}

.kanso-sound-route-row { padding: 8px 0; }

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

button.ku-button.kanso-sound-template-btn {
    padding: 9px 11px;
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
    let mode = read_theme_mode(paths);
    let controls = kanso_ui::stylesheet(mode == ThemeMode::Dark);
    let app = format!("{typography_defs}\n{controls}\n{APP_CSS_BODY}\n{geometry_defs}");
    if inherit_theme_tokens {
        return app;
    }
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

    format!("{base_tokens}\n{user_tokens}\n{app}")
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
pub(crate) mod tests {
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
        assert!(
            fallback.contains("window.kanso-settings-window"),
            "fallback stylesheet must include settings window rules"
        );
        for required in [
            "scrollbar.vertical slider",
            "scrollbar.horizontal slider",
            "min-width: 4px;",
            "min-height: 4px;",
        ] {
            assert!(
                inherited.contains(required),
                "settings stylesheet must inherit kanso-ui static 4px scrollbar rule: missing {required}"
            );
        }
    }

    pub(crate) fn assert_static_scrollbars_on_hover_and_drag() {
        use gtk::cairo::{Context, Format, ImageSurface};
        use gtk::gdk::EventType;
        use gtk::glib::translate::ToGlibPtr;
        use gtk::prelude::*;
        use gtk::{
            Box as GtkBox, OffscreenWindow, Orientation, PolicyType, Range, ScrolledWindow,
            StateFlags,
        };

        let win = OffscreenWindow::new();
        win.set_default_size(240, 200);
        let root = GtkBox::new(Orientation::Vertical, 0);
        let sw = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        kanso_ui::style_scroll(&sw);
        sw.set_policy(PolicyType::Always, PolicyType::Always);
        sw.set_size_request(240, 200);
        let content = GtkBox::new(Orientation::Vertical, 0);
        content.set_size_request(600, 600);
        sw.add(&content);
        root.pack_start(&sw, true, true, 0);
        win.add(&root);
        win.show_all();
        while gtk::events_pending() {
            gtk::main_iteration();
        }
        win.check_resize();

        for (label, horizontal, bar) in [
            ("vertical", false, sw.vscrollbar().unwrap()),
            ("horizontal", true, sw.hscrollbar().unwrap()),
        ] {
            let render = || {
                win.check_resize();
                let w = bar.allocated_width().max(1);
                let h = bar.allocated_height().max(1);
                let surface = ImageSurface::create(Format::ARgb32, w, h).unwrap();
                let cr = Context::new(&surface).unwrap();
                bar.draw(&cr);
                drop(cr);
                surface.take_data().unwrap().to_vec()
            };
            let rest = render();
            assert!(
                rest.iter().any(|&b| b != 0),
                "{label} scrollbar must render visible thumb"
            );
            for state in [StateFlags::PRELIGHT, StateFlags::ACTIVE] {
                bar.set_state_flags(state, false);
                assert_eq!(
                    render(),
                    rest,
                    "{label} scrollbar changed pixels on {state:?}"
                );
                bar.unset_state_flags(state);
            }

            // Verify global grab/grabbing cursors and offset-preserving drag on both axes.
            let range = bar.clone().downcast::<Range>().unwrap();
            let target = range.window().unwrap();
            let send = |kind: EventType, x: f64, y: f64| {
                let mut event = gtk::gdk::Event::new(kind);
                if let Some(b) = event.downcast_mut::<gtk::gdk::EventButton>() {
                    let b = b.as_mut();
                    b.window = target.to_glib_full();
                    b.button = 1;
                    b.x = x;
                    b.y = y;
                } else if let Some(m) = event.downcast_mut::<gtk::gdk::EventMotion>() {
                    let m = m.as_mut();
                    m.window = target.to_glib_full();
                    m.x = x;
                    m.y = y;
                } else {
                    event
                        .downcast_mut::<gtk::gdk::EventCrossing>()
                        .unwrap()
                        .as_mut()
                        .window = target.to_glib_full();
                }
                if matches!(kind, EventType::ButtonPress | EventType::ButtonRelease)
                    || (kind == EventType::MotionNotify && range.has_grab())
                {
                    assert!(
                        range.emit_by_name::<bool>("event", &[&event]),
                        "{label} scrollbar_drag must handle {kind:?}"
                    );
                }
                range.emit_by_name::<()>("event-after", &[&event]);
                win.check_resize();
                target.cursor()
            };
            let (start, end) = range.slider_range();
            let mid = f64::from(start + end) / 2.;
            let cross = f64::from(if horizontal {
                range.allocated_height()
            } else {
                range.allocated_width()
            }) / 2.;
            let coords = |pos: f64| {
                if horizontal {
                    (pos, cross)
                } else {
                    (cross, pos)
                }
            };

            let (hx, hy) = coords(mid);
            let open = send(EventType::MotionNotify, hx, hy)
                .unwrap_or_else(|| panic!("{label} scrollbar must show grab cursor on thumb"));
            let (ox, oy) = coords(f64::from(end) + 12.);
            assert!(
                send(EventType::MotionNotify, ox, oy).is_none(),
                "{label} scrollbar must clear cursor off thumb"
            );
            let grab_pos = f64::from(end - 2);
            let (gx, gy) = coords(grab_pos);
            let before = range.slider_range();
            let closed = send(EventType::ButtonPress, gx, gy)
                .unwrap_or_else(|| panic!("{label} scrollbar must show grabbing cursor on drag"));
            assert_ne!(
                open, closed,
                "{label} scrollbar grab and grabbing cursors must differ"
            );
            assert_eq!(
                range.slider_range(),
                before,
                "{label} scrollbar press on thumb must not jump"
            );
            let (dx, dy) = coords(grab_pos + 24.);
            assert_eq!(send(EventType::MotionNotify, dx, dy), Some(closed));
            assert_eq!(send(EventType::ButtonRelease, dx, dy), Some(open));
            assert_eq!(
                range.slider_range(),
                (before.0 + 24, before.1 + 24),
                "{label} scrollbar drag must preserve thumb grab offset"
            );
            assert!(send(EventType::LeaveNotify, 0., 0.).is_none());
        }
        win.close();

        // Verify .ku-sidebar scrolledwindow never clips its vertical scrollbar with negative margins.
        let sb_win = OffscreenWindow::new();
        sb_win.set_size_request(244, 300);
        let sidebar = kanso_ui::sidebar(244);
        let list = kanso_ui::choice_list();
        for i in 0..20 {
            list.add(&kanso_ui::category::row(
                "preferences-system-symbolic",
                &format!("Category {i}"),
            ));
        }
        let rail = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        kanso_ui::style_scroll(&rail);
        rail.set_policy(PolicyType::Never, PolicyType::Automatic);
        rail.add(&list);
        sidebar.pack_start(&rail, true, true, 0);
        sb_win.add(&sidebar);
        sb_win.show_all();
        while gtk::events_pending() {
            gtk::main_iteration();
        }
        sb_win.check_resize();

        let margin = rail.style_context().margin(StateFlags::NORMAL);
        assert!(
            margin.left >= 0 && margin.right >= 0,
            ".ku-sidebar scrolledwindow must not use negative horizontal margins"
        );
        let vbar = rail.vscrollbar().unwrap();
        let valloc = vbar.allocation();
        assert!(
            valloc.x() >= 0 && valloc.x() + valloc.width() <= rail.allocated_width(),
            "sidebar vscrollbar ({}, w={}) must remain unclipped within ScrolledWindow (w={})",
            valloc.x(),
            valloc.width(),
            rail.allocated_width()
        );
        sb_win.close();
    }
}
