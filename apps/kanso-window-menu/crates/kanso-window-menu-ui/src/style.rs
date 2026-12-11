use gtk::gdk::Screen;
use gtk::prelude::{CssProviderExt, ObjectExt};
use gtk::{CssProvider, Settings, StyleContext, STYLE_PROVIDER_PRIORITY_USER};
use kanso_window_menu_core::paths::{read_theme_mode, KansoWindowMenuPaths, ThemeMode};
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

const FALLBACK_EXTRUDED: &str = r#"/* Kanso OS — Shared Extruded Surface Design Primitive
 * System-wide styling for surfaces that grow seamlessly out of a parent surface
 * (taskbar menus, hover previews, volume OSD, volume flyout, notification center,
 * launcher, calendar, and future app headerbar/sidebar/toolbar extrusions).
 *
 * Imported by gtk-3.0/gtk.css, gtk-4.0/gtk.css, sfwbar, and native Kanso apps.
 *
 * Canonical classes:
 *   .kanso-extruded-shell    Transparent outer window/popup chrome host
 *   .kanso-extruded          Extruded surface frame (matches parent fill & border)
 *   .kanso-extruded-bevel    Pass-through bevel overlay for multi-pane surfaces
 *   .seam-bottom             Seam on bottom edge (extrudes upward)
 *   .seam-top                Seam on top edge (extrudes downward)
 *   .seam-left               Seam on left edge (extrudes rightward)
 *   .seam-right              Seam on right edge (extrudes leftward)
 *   .flush-left              Adjacent left edge flush with screen corner
 *   .flush-right             Adjacent right edge flush with screen corner
 *   .flush-top               Adjacent top edge flush with screen corner
 *   .flush-bottom            Adjacent bottom edge flush with screen corner
 *   .compact                 Compact extruded chip/pill variant (8px radius)
 *   .floating                Detached fallback when parent floats (all corners 12px)
 *   .host-window             Parent surface fill override for window/headerbar hosts
 *   .host-elevated           Parent surface fill override for sidebar/rail hosts
 */

window.kanso-extruded-shell,
window.kanso-extruded-shell decoration {
    background-color: transparent;
    background-image: none;
    border: none;
    border-radius: 0px;
    box-shadow: none;
    margin: 0px;
    padding: 0px;
    min-width: 0px;
    min-height: 0px;
}

.kanso-extruded {
    background-color: @kanso_bg_bar;
    color: @kanso_fg;
    border-style: solid;
    border-color: @kanso_shell_outline;
    border-width: 1px;
    border-radius: 10px;
    margin: 0px;
    box-shadow: none;
}

.kanso-extruded.host-window {
    background-color: @kanso_bg;
}

.kanso-extruded.host-elevated {
    background-color: @kanso_bg_elevated;
}

.kanso-extruded-bevel {
    background-color: transparent;
    background-image: none;
    border-style: solid;
    border-color: transparent;
    border-width: 1px;
    border-radius: 10px;
    margin: 0px;
    box-shadow: none;
}

/* Seam-side border removal, squared seam corners, and opposite-edge 2px inset bevel */

.kanso-extruded.seam-bottom {
    border-bottom-width: 0px;
    border-radius: 10px 10px 0px 0px;
    box-shadow: inset 0px 2px 0 @kanso_top_bevel;
}

.kanso-extruded.seam-top {
    border-top-width: 0px;
    border-radius: 0px 0px 10px 10px;
    box-shadow: inset 0px -2px 0 @kanso_top_bevel;
}

.kanso-extruded.seam-left {
    border-left-width: 0px;
    border-radius: 0px 10px 10px 0px;
    box-shadow: inset -2px 0px 0 @kanso_top_bevel;
}

.kanso-extruded.seam-right {
    border-right-width: 0px;
    border-radius: 10px 0px 0px 10px;
    box-shadow: inset 2px 0px 0 @kanso_top_bevel;
}

/* Compact extruded variant (shares unified 10px shell radius; scaled live via geometry.css) */

.kanso-extruded.compact.seam-bottom {
    border-radius: 10px 10px 0px 0px;
}

.kanso-extruded.compact.seam-top {
    border-radius: 0px 0px 10px 10px;
}

.kanso-extruded.compact.seam-left {
    border-radius: 0px 10px 10px 0px;
}

.kanso-extruded.compact.seam-right {
    border-radius: 10px 0px 0px 10px;
}

/* Pass-through bevel overlay variants (for multi-pane surfaces with child fills) */

.kanso-extruded.bevel-overlay-host {
    box-shadow: none;
}

.kanso-extruded-bevel.seam-bottom {
    border-bottom-width: 0px;
    border-radius: 10px 10px 0px 0px;
    box-shadow: inset 0px 2px 0 @kanso_top_bevel;
}

.kanso-extruded-bevel.seam-top {
    border-top-width: 0px;
    border-radius: 0px 0px 10px 10px;
    box-shadow: inset 0px -2px 0 @kanso_top_bevel;
}

.kanso-extruded-bevel.seam-left {
    border-left-width: 0px;
    border-radius: 0px 10px 10px 0px;
    box-shadow: inset -2px 0px 0 @kanso_top_bevel;
}

.kanso-extruded-bevel.seam-right {
    border-right-width: 0px;
    border-radius: 10px 0px 0px 10px;
    box-shadow: inset 2px 0px 0 @kanso_top_bevel;
}

/* Adjacent screen-edge flush modifiers (corner-anchored extruded surfaces) */

.kanso-extruded.flush-left,
.kanso-extruded-bevel.flush-left {
    border-left-width: 0px;
    border-top-left-radius: 0px;
    border-bottom-left-radius: 0px;
}

.kanso-extruded.flush-right,
.kanso-extruded-bevel.flush-right {
    border-right-width: 0px;
    border-top-right-radius: 0px;
    border-bottom-right-radius: 0px;
}

.kanso-extruded.flush-top,
.kanso-extruded-bevel.flush-top {
    border-top-width: 0px;
    border-top-left-radius: 0px;
    border-top-right-radius: 0px;
}

.kanso-extruded.flush-bottom,
.kanso-extruded-bevel.flush-bottom {
    border-bottom-width: 0px;
    border-bottom-left-radius: 0px;
    border-bottom-right-radius: 0px;
}

/* Detached floating fallback (when parent host is floating with outer margin) */

.kanso-extruded.floating {
    background-color: @kanso_bg_popover;
    border-color: @kanso_shell_outline;
    border-width: 1px;
    border-radius: 10px;
}

.kanso-extruded-bevel.floating {
    border-width: 1px;
    border-radius: 10px;
}
"#;

const STATIC_WINDOW_MENU_CSS: &str = r#"
window.kanso-wmenu-window,
window.kanso-wmenu-backdrop {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

.kanso-wmenu-frame {
    padding: 6px;
    min-width: 176px;
}

.kanso-wmenu-frame:not(.kanso-extruded),
.kanso-wmenu-frame.floating {
    background-color: @kanso_bg_popover;
    color: @kanso_fg;
    border: 1px solid @kanso_shell_outline;
    border-radius: 10px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
}

button.kanso-wmenu-item {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 7px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg;
    min-height: 0px;
    min-width: 0px;
    padding: 6px 10px;
    margin: 1px 0px;
    transition: background-color 110ms ease, border-color 110ms ease, color 110ms ease;
}

button.kanso-wmenu-item:hover,
button.kanso-wmenu-item.kb-selected {
    background-color: @kanso_hover;
    border-color: @kanso_border;
}

button.kanso-wmenu-item:active {
    background-color: alpha(@kanso_fg, 0.14);
    border-color: @kanso_border_hi;
}

button.kanso-wmenu-item:disabled {
    opacity: 0.45;
}

button.kanso-wmenu-item:disabled:hover,
button.kanso-wmenu-item:disabled.kb-selected {
    background-color: transparent;
    border-color: transparent;
}

button.kanso-wmenu-item-danger:hover,
button.kanso-wmenu-item-danger.kb-selected {
    background-color: alpha(@kanso_urgent, 0.22);
    border-color: alpha(@kanso_urgent, 0.48);
    color: @kanso_fg;
}

button.kanso-wmenu-item-danger:active {
    background-color: alpha(@kanso_urgent, 0.32);
    border-color: alpha(@kanso_urgent, 0.62);
    color: @kanso_fg;
}

.kanso-wmenu-item-icon {
    color: @kanso_fg_muted;
    margin-right: 8px;
}

button.kanso-wmenu-item:hover .kanso-wmenu-item-icon,
button.kanso-wmenu-item.kb-selected .kanso-wmenu-item-icon {
    color: @kanso_fg;
}

button.kanso-wmenu-item-danger:hover .kanso-wmenu-item-icon,
button.kanso-wmenu-item-danger.kb-selected .kanso-wmenu-item-icon {
    color: @kanso_urgent;
}

.kanso-wmenu-item-label {
    color: @kanso_fg;
}

separator.kanso-wmenu-sep {
    background-color: @kanso_border;
    min-height: 1px;
    margin: 4px 6px;
}
"#;

fn resolve_tokens_css(paths: &KansoWindowMenuPaths) -> String {
    let tokens_path = paths.tokens_css();
    let Ok(raw) = fs::read_to_string(&tokens_path) else {
        return FALLBACK_TOKENS.to_string();
    };
    let mut out = String::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("@import") {
            let candidate = rest
                .trim()
                .trim_start_matches("url(")
                .trim_end_matches(';')
                .trim_end_matches(')')
                .trim()
                .trim_matches('"')
                .trim_matches('\'');
            let resolved = paths.kanso_dir().join(candidate);
            if let Ok(imported) = fs::read_to_string(&resolved) {
                out.push_str(&imported);
                out.push('\n');
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    if out.contains("@define-color") {
        out
    } else {
        FALLBACK_TOKENS.to_string()
    }
}

fn resolve_typography_css(paths: &KansoWindowMenuPaths) -> String {
    fs::read_to_string(paths.typography_css()).unwrap_or_else(|_| FALLBACK_TYPOGRAPHY.to_string())
}

fn resolve_extruded_css(paths: &KansoWindowMenuPaths) -> String {
    fs::read_to_string(paths.extruded_css()).unwrap_or_else(|_| FALLBACK_EXTRUDED.to_string())
}

pub fn sync_gtk_settings(paths: &KansoWindowMenuPaths) {
    let Some(settings) = Settings::default() else {
        return;
    };
    let mode = read_theme_mode(paths);
    let (theme_name, default_icon_theme, prefer_dark) = match mode {
        ThemeMode::Dark => ("adw-gtk3-dark", "Kanso-Dark", true),
        ThemeMode::Light => ("adw-gtk3", "Kanso-Light", false),
    };
    let mut icon_theme = default_icon_theme.to_string();
    let mut font_name: Option<String> = None;

    if let Ok(ini) = fs::read_to_string(paths.gtk3_dir().join("settings.ini")) {
        for line in ini.lines() {
            let trimmed = line.trim();
            if let Some(val) = trimmed.strip_prefix("gtk-icon-theme-name=") {
                let name = val.trim();
                if !name.is_empty() {
                    icon_theme = name.to_string();
                }
            } else if let Some(val) = trimmed.strip_prefix("gtk-font-name=") {
                let font = val.trim();
                if !font.is_empty() {
                    font_name = Some(font.to_string());
                }
            }
        }
    }

    settings.set_property("gtk-theme-name", theme_name);
    settings.set_property("gtk-icon-theme-name", &icon_theme);
    settings.set_property("gtk-application-prefer-dark-theme", prefer_dark);
    if let Some(font) = font_name {
        settings.set_property("gtk-font-name", font);
    }
}

fn resolve_geometry_css(paths: &KansoWindowMenuPaths) -> String {
    fs::read_to_string(paths.geometry_css())
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .or_else(|| {
            fs::read_to_string("/etc/skel/.config/kanso/geometry.css")
                .ok()
                .filter(|raw| !raw.trim().is_empty())
        })
        .unwrap_or_default()
}

pub fn build_full_css(paths: &KansoWindowMenuPaths) -> String {
    let mut css = resolve_tokens_css(paths);
    css.push('\n');
    css.push_str(&resolve_typography_css(paths));
    css.push('\n');
    css.push_str(&resolve_extruded_css(paths));
    css.push('\n');
    css.push_str(STATIC_WINDOW_MENU_CSS);
    css.push('\n');
    css.push_str(&resolve_geometry_css(paths));
    css
}

pub fn create_provider(paths: &KansoWindowMenuPaths) -> CssProvider {
    sync_gtk_settings(paths);
    let provider = CssProvider::new();
    let css = build_full_css(paths);
    let _ = provider.load_from_data(css.as_bytes());
    if let Some(screen) = Screen::default() {
        StyleContext::add_provider_for_screen(&screen, &provider, STYLE_PROVIDER_PRIORITY_USER + 1);
    }
    provider
}

pub fn reload_provider(provider: &CssProvider, paths: &KansoWindowMenuPaths) {
    sync_gtk_settings(paths);
    let css = build_full_css(paths);
    let _ = provider.load_from_data(css.as_bytes());
}
