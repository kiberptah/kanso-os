use gtk::gdk::Screen;
use gtk::prelude::{CssProviderExt, ObjectExt};
use gtk::{CssProvider, Settings, StyleContext, STYLE_PROVIDER_PRIORITY_USER};
use kanso_launcher_core::paths::{read_theme_mode, KansoLauncherPaths, ThemeMode};
use kanso_launcher_core::taskbar::{AnchorGeometry, BevelSide};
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
@define-color card_bg_color      rgba(255, 255, 255, 0.08);
@define-color popover_bg_color   #282828;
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

const STATIC_LAUNCHER_CSS: &str = r#"
window.kanso-launcher-window,
window.kanso-launcher-backdrop,
window.popup,
window.popup.background,
window.menu,
window.menu.background,
window.popup decoration,
window.menu decoration {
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

.kanso-action-rail {
    background-color: @kanso_bg_elevated;
    border-right: 1px solid @kanso_border;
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

.kanso-apps-pane {
    background-color: transparent;
    border-right: 1px solid @kanso_border;
    transition: background-color 110ms ease, box-shadow 110ms ease;
}

.kanso-apps-pane.unpin-target {
    background-color: alpha(@kanso_urgent, 0.08);
    box-shadow: inset 0 0 0 1px alpha(@kanso_urgent, 0.48);
}

.kanso-pinned-pane {
    background-color: transparent;
    transition: background-color 110ms ease, box-shadow 110ms ease;
}

.kanso-pinned-pane.drop-target {
    background-color: alpha(@kanso_accent, 0.06);
    box-shadow: inset 0 0 0 1px alpha(@kanso_accent, 0.45);
}

.kanso-drag-overlay {
    background-color: transparent;
}

.kanso-pane-header {
    background-color: transparent;
    border-bottom: 1px solid alpha(@kanso_border, 0.7);
    padding: 5px 10px 5px 12px;
    min-height: 26px;
}

.kanso-pinned-header {
    padding: 5px 12px 5px 14px;
}

.kanso-pane-title {
    color: @kanso_fg_muted;
}

.kanso-icon-switch-group {
    background-color: alpha(@kanso_fg, 0.04);
    border: 1px solid @kanso_border;
    border-radius: 7px;
    padding: 2px;
}

button.kanso-header-icon-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 5px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg_muted;
    min-width: 24px;
    min-height: 22px;
    padding: 0px 4px;
    margin: 0px;
}

button.kanso-header-icon-btn:hover {
    background-color: @kanso_hover;
    color: @kanso_fg;
}

button.kanso-header-icon-btn.active {
    background-color: @kanso_active;
    border-color: alpha(@kanso_accent, 0.50);
    color: @kanso_accent;
}

button.kanso-grid-toggle-btn {
    background-color: alpha(@kanso_fg, 0.03);
    background-image: none;
    border: 1px solid @kanso_border;
    border-radius: 7px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg_muted;
    min-height: 24px;
    padding: 1px 8px;
    margin: 0px;
}

button.kanso-grid-toggle-btn:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
    color: @kanso_fg;
}

button.kanso-grid-toggle-btn.active {
    background-color: @kanso_active;
    border-color: alpha(@kanso_accent, 0.55);
    color: @kanso_fg;
}

button.kanso-grid-toggle-btn.active image {
    color: @kanso_accent;
}

menu.kanso-power-menu,
menu.kanso-context-menu {
    background-color: @kanso_bg_popover;
    border: 1px solid @kanso_shell_outline;
    border-radius: 10px;
    padding: 6px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    min-width: 0px;
}

menuitem.kanso-power-item,
menuitem.kanso-context-item {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 7px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg;
    min-width: 0px;
    padding: 6px 10px;
    margin: 1px 0px;
}

menuitem.kanso-power-item:hover,
menuitem.kanso-power-item:focus,
menuitem.kanso-context-item:hover,
menuitem.kanso-context-item:focus {
    background-color: @kanso_hover;
    border-color: @kanso_border;
}

menuitem.kanso-context-item.active {
    background-color: alpha(@kanso_active, 0.72);
    border-color: alpha(@kanso_accent, 0.35);
}

menuitem.kanso-context-item:disabled {
    opacity: 0.45;
}

menuitem.kanso-context-item:disabled:hover,
menuitem.kanso-context-item:disabled:focus {
    background-color: transparent;
    border-color: transparent;
}

menuitem.kanso-power-item-danger:hover,
menuitem.kanso-power-item-danger:focus {
    background-color: alpha(@kanso_urgent, 0.22);
    border-color: alpha(@kanso_urgent, 0.48);
    color: @kanso_fg;
}

.kanso-power-item-icon,
.kanso-context-item-icon {
    color: @kanso_fg_muted;
    margin-right: 8px;
}

menuitem.kanso-context-item.active .kanso-context-item-icon {
    color: @kanso_accent;
}

menuitem.kanso-power-item-danger:hover .kanso-power-item-icon,
menuitem.kanso-power-item-danger:focus .kanso-power-item-icon {
    color: @kanso_urgent;
}

.kanso-power-item-label,
.kanso-context-item-label {
    color: @kanso_fg;
}

menu.kanso-power-menu separator.kanso-power-sep,
menu.kanso-context-menu separator.kanso-context-sep {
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
    padding: 6px 4px 8px 8px;
}

list.kanso-app-list row {
    border-radius: 8px;
    padding: 5px 8px;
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

list.kanso-app-list row.drag-origin,
list.kanso-app-list row.drag-origin:hover,
list.kanso-app-list row.drag-origin:selected {
    background-color: transparent;
    border-color: transparent;
    box-shadow: none;
    opacity: 0.45;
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
    color: @kanso_fg_muted;
}

list.kanso-app-list row.kanso-category-section-row,
list.kanso-app-list row.kanso-category-section-row:hover,
list.kanso-app-list row.kanso-category-section-row:selected {
    background-color: transparent;
    border-radius: 0px;
    padding: 12px 8px 5px 8px;
    margin: 0px;
}

list.kanso-app-list row.kanso-category-section-row.kanso-section-header-first {
    padding-top: 4px;
}

.kanso-category-icon {
    color: @kanso_fg_muted;
    margin-right: 8px;
}

.kanso-category-label {
    color: @kanso_fg;
}

.kanso-category-count {
    color: @kanso_fg_muted;
}

.kanso-app-icon {
    margin-right: 10px;
}

.kanso-app-title {
    color: @kanso_fg;
}

.kanso-app-subtitle {
    color: @kanso_fg_muted;
}

.kanso-empty-state {
    color: @kanso_fg_muted;
    padding: 24px;
}

.kanso-pinned-canvas {
    background-color: transparent;
}

.kanso-pinned-empty {
    color: @kanso_fg_muted;
    padding: 18px;
}

.kanso-pinned-tile {
    background-color: alpha(@card_bg_color, 0.58);
    border: 1px solid alpha(@kanso_border, 0.90);
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    color: @kanso_fg;
    transition: background-color 110ms ease, border-color 110ms ease;
}

.kanso-pinned-tile-small {
    border-radius: 10px;
    padding: 0px;
}

.kanso-pinned-tile-big {
    border-radius: 12px;
    padding: 10px 9px 7px 9px;
}

.kanso-pinned-tile.hovered {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
}

.kanso-pinned-tile.swap-target {
    background-color: alpha(@kanso_active, 0.55);
    border-color: alpha(@kanso_accent, 0.72);
}

.kanso-pinned-tile.dragging {
    background-color: transparent;
    border-color: transparent;
    box-shadow: none;
    opacity: 0.94;
}

.kanso-pinned-tile.dragging.unpin-ready {
    background-color: transparent;
    border-color: transparent;
    box-shadow: none;
    opacity: 0.86;
}

.kanso-pinned-tile.drag-origin {
    background-color: transparent;
    border-color: transparent;
    box-shadow: none;
    opacity: 0.38;
}

.kanso-pinned-tile-label {
    color: @kanso_fg;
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

/// Tracks the last applied GTK settings and CSS stylesheet so reloads skip
/// redundant `settings.set_property(...)` and `provider.load_from_data(...)`
/// calls (which otherwise invalidate GTK3's entire style and icon caches).
#[derive(Default)]
pub struct AppliedStyleState {
    gtk_theme_name: Option<String>,
    gtk_icon_theme_name: Option<String>,
    gtk_font_name: Option<String>,
    prefer_dark: Option<bool>,
    last_css: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct StyleReloadOutcome {
    pub icon_theme_changed: bool,
}

pub fn create_provider(
    paths: &KansoLauncherPaths,
    geo: &AnchorGeometry,
) -> (CssProvider, AppliedStyleState) {
    let provider = CssProvider::new();
    let mut state = AppliedStyleState::default();
    let _ = reload_provider(&provider, &mut state, paths, geo);
    if let Some(screen) = Screen::default() {
        StyleContext::add_provider_for_screen(&screen, &provider, STYLE_PROVIDER_PRIORITY_USER + 1);
    }
    (provider, state)
}

pub(crate) fn tokens_have_visible_bevel(tokens_css: &str) -> bool {
    for line in tokens_css.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("@define-color") else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(after_name) = rest.strip_prefix("kanso_top_bevel") else {
            continue;
        };
        if !after_name.starts_with(char::is_whitespace) {
            continue;
        }
        let val = after_name.trim().trim_end_matches(';').trim();
        if let Some(inner) = val.strip_prefix("rgba(").and_then(|s| s.strip_suffix(')')) {
            if let Some(alpha_str) = inner.split(',').nth(3) {
                if let Ok(alpha) = alpha_str.trim().parse::<f64>() {
                    return alpha > 0.001;
                }
            }
        }
        return !val.eq_ignore_ascii_case("transparent");
    }
    true
}

pub(crate) fn build_frame_css(geo: &AnchorGeometry, has_bevel: bool) -> String {
    let [r_tl, r_tr, r_br, r_bl] = geo.corner_radii;
    let [b_t, b_r, b_b, b_l] = geo.border_widths;
    let inner_r_tl = (r_tl - b_t.max(b_l)).max(0);
    let inner_r_tr = (r_tr - b_t.max(b_r)).max(0);
    let inner_r_br = (r_br - b_b.max(b_r)).max(0);
    let inner_r_bl = (r_bl - b_b.max(b_l)).max(0);
    let pinned_scroll_bottom_pad = (inner_r_br - 4).max(0);
    let pinned_scroll_right_pad = if has_bevel && geo.bevel_side == BevelSide::Right {
        2
    } else {
        0
    };

    format!(
        r#"
.kanso-launcher-frame.kanso-extruded,
.kanso-launcher-frame.kanso-extruded.seam-bottom,
.kanso-launcher-frame.kanso-extruded.seam-top,
.kanso-launcher-frame.kanso-extruded.seam-left,
.kanso-launcher-frame.kanso-extruded.seam-right,
.kanso-launcher-frame.kanso-extruded.floating,
.kanso-extruded-bevel,
.kanso-extruded-bevel.seam-bottom,
.kanso-extruded-bevel.seam-top,
.kanso-extruded-bevel.seam-left,
.kanso-extruded-bevel.seam-right,
.kanso-extruded-bevel.floating {{
    border-radius: {r_tl}px {r_tr}px {r_br}px {r_bl}px;
}}
.kanso-search-bar {{
    border-radius: {inner_r_tl}px {inner_r_tr}px 0px 0px;
}}
.kanso-action-rail {{
    border-radius: 0px 0px 0px {inner_r_bl}px;
}}
.kanso-apps-pane {{
    border-radius: 0px;
}}
.kanso-pinned-pane {{
    border-radius: 0px 0px {inner_r_br}px 0px;
}}
.kanso-pinned-pane .kanso-scroll scrollbar.vertical,
.kanso-pinned-pane .kanso-scroll scrollbar.vertical:hover {{
    margin-right: {pinned_scroll_right_pad}px;
    margin-bottom: {pinned_scroll_bottom_pad}px;
}}
"#
    )
}

pub fn reload_provider(
    provider: &CssProvider,
    state: &mut AppliedStyleState,
    paths: &KansoLauncherPaths,
    geo: &AnchorGeometry,
) -> StyleReloadOutcome {
    let icon_theme_changed = sync_gtk_settings(paths, state);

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
    let extruded_defs = fs::read_to_string(paths.extruded_css())
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .or_else(|| {
            fs::read_to_string("/etc/skel/.config/kanso/extruded.css")
                .ok()
                .filter(|raw| !raw.trim().is_empty())
        })
        .unwrap_or_else(|| FALLBACK_EXTRUDED.to_string());

    let geometry_defs = fs::read_to_string(paths.geometry_css())
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .or_else(|| {
            fs::read_to_string("/etc/skel/.config/kanso/geometry.css")
                .ok()
                .filter(|raw| !raw.trim().is_empty())
        })
        .unwrap_or_default();

    let has_bevel = tokens_have_visible_bevel(&token_defs);
    let frame_css = build_frame_css(geo, has_bevel);

    let css = format!(
        "{token_defs}\n{typography_defs}\n{extruded_defs}\n{STATIC_LAUNCHER_CSS}\n{geometry_defs}\n{frame_css}"
    );
    if css != state.last_css {
        let _ = provider.load_from_data(css.as_bytes());
        state.last_css = css;
    }

    StyleReloadOutcome { icon_theme_changed }
}

/// Syncs live GTK3 theme, icon theme, font, and dark preference from
/// `~/.config/gtk-3.0/settings.ini` only when a property actually changed so
/// GTK3 does not unnecessarily flush style contexts or icon caches.
fn sync_gtk_settings(paths: &KansoLauncherPaths, state: &mut AppliedStyleState) -> bool {
    let Some(settings) = Settings::default() else {
        return false;
    };
    let Ok(raw) = fs::read_to_string(paths.gtk3_settings_ini()) else {
        return false;
    };

    let mut icon_theme_changed = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            match key {
                "gtk-theme-name" => {
                    if !val.is_empty() && state.gtk_theme_name.as_deref() != Some(val) {
                        settings.set_property(key, val);
                        state.gtk_theme_name = Some(val.to_string());
                    }
                }
                "gtk-icon-theme-name" => {
                    if !val.is_empty() && state.gtk_icon_theme_name.as_deref() != Some(val) {
                        let had_previous = state.gtk_icon_theme_name.is_some();
                        settings.set_property(key, val);
                        state.gtk_icon_theme_name = Some(val.to_string());
                        if had_previous {
                            icon_theme_changed = true;
                        }
                    }
                }
                "gtk-font-name" => {
                    if !val.is_empty() && state.gtk_font_name.as_deref() != Some(val) {
                        settings.set_property(key, val);
                        state.gtk_font_name = Some(val.to_string());
                    }
                }
                "gtk-application-prefer-dark-theme" => {
                    let prefer_dark = val == "1" || val.eq_ignore_ascii_case("true");
                    if state.prefer_dark != Some(prefer_dark) {
                        settings.set_property(key, prefer_dark);
                        state.prefer_dark = Some(prefer_dark);
                    }
                }
                _ => {}
            }
        }
    }

    icon_theme_changed
}

#[cfg(test)]
mod tests {
    use super::{
        build_frame_css, tokens_have_visible_bevel, FALLBACK_EXTRUDED, STATIC_LAUNCHER_CSS,
    };
    use kanso_launcher_core::config::LauncherConfig;
    use kanso_launcher_core::taskbar::{resolve_anchor_geometry, TaskbarEdge, TaskbarHints};

    #[test]
    fn extruded_css_and_inner_pane_radii_cover_all_taskbar_edges() {
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded {"));
        assert!(FALLBACK_EXTRUDED.contains("background-color: @kanso_bg_bar;"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded-bevel.seam-bottom {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.flush-left,"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.floating {"));

        let cfg = LauncherConfig::default();

        let cases = [
            (
                TaskbarEdge::Bottom,
                "border-radius: 0px 9px 0px 0px;",
                "border-radius: 0px 0px 0px 0px;",
                "border-radius: 0px 0px 0px 0px;",
            ),
            (
                TaskbarEdge::Top,
                "border-radius: 0px 0px 0px 0px;",
                "border-radius: 0px 0px 0px 0px;",
                "border-radius: 0px 0px 9px 0px;",
            ),
            (
                TaskbarEdge::Left,
                "border-radius: 0px 0px 0px 0px;",
                "border-radius: 0px 0px 0px 0px;",
                "border-radius: 0px 0px 9px 0px;",
            ),
            (
                TaskbarEdge::Right,
                "border-radius: 0px 0px 0px 0px;",
                "border-radius: 0px 0px 0px 9px;",
                "border-radius: 0px 0px 0px 0px;",
            ),
        ];

        for (edge, expected_search_radius, expected_rail_radius, expected_pinned_radius) in cases {
            let hints = TaskbarHints {
                edge,
                ..TaskbarHints::default()
            };
            let geo = resolve_anchor_geometry(&cfg, &hints);
            let css = build_frame_css(&geo, true);

            let search_block = css
                .split(".kanso-search-bar {")
                .nth(1)
                .and_then(|s| s.split('}').next())
                .expect(".kanso-search-bar rule must exist");
            assert!(search_block.contains(expected_search_radius));

            let rail_block = css
                .split(".kanso-action-rail {")
                .nth(1)
                .and_then(|s| s.split('}').next())
                .expect(".kanso-action-rail rule must exist");
            assert!(rail_block.contains(expected_rail_radius));

            let pinned_block = css
                .split(".kanso-pinned-pane {")
                .nth(1)
                .and_then(|s| s.split('}').next())
                .expect(".kanso-pinned-pane rule must exist");
            assert!(pinned_block.contains(expected_pinned_radius));

            let scroll_block = css
                .split(".kanso-pinned-pane .kanso-scroll scrollbar.vertical,")
                .nth(1)
                .and_then(|s| s.split('}').next())
                .expect("pinned vertical scrollbar margin rule must exist");
            let expected_scroll_right = match edge {
                TaskbarEdge::Left => "margin-right: 2px;",
                TaskbarEdge::Bottom | TaskbarEdge::Top | TaskbarEdge::Right => "margin-right: 0px;",
            };
            let css_no_bevel = build_frame_css(&geo, false);
            assert!(
                css_no_bevel.contains("margin-right: 0px;"),
                "bevel disabled must not reserve 2px right scrollbar padding"
            );
            assert!(!tokens_have_visible_bevel(
                "@define-color kanso_top_bevel rgba(255, 255, 255, 0.00);"
            ));
            assert!(tokens_have_visible_bevel(
                "@define-color kanso_top_bevel rgba(255, 255, 255, 0.15);"
            ));
            let expected_scroll_margin = match edge {
                TaskbarEdge::Top | TaskbarEdge::Left => "margin-bottom: 5px;",
                TaskbarEdge::Bottom | TaskbarEdge::Right => "margin-bottom: 0px;",
            };
            assert!(scroll_block.contains(expected_scroll_right));
            assert!(scroll_block.contains(expected_scroll_margin));
        }
    }

    #[test]
    fn pinned_tiles_include_top_bevel_and_strip_chrome_while_dragging() {
        let tile_block = STATIC_LAUNCHER_CSS
            .split(".kanso-pinned-tile {")
            .nth(1)
            .and_then(|s| s.split('}').next())
            .expect(".kanso-pinned-tile rule must exist");
        assert!(
            tile_block.contains("box-shadow: inset 0 2px 0 @kanso_top_bevel;"),
            "expected .kanso-pinned-tile to include the Kanso inset top bevel"
        );

        for selector in [
            ".kanso-pinned-tile.dragging {",
            ".kanso-pinned-tile.dragging.unpin-ready {",
        ] {
            let block = STATIC_LAUNCHER_CSS
                .split(selector)
                .nth(1)
                .and_then(|s| s.split('}').next())
                .unwrap_or_else(|| panic!("{selector} rule must exist"));
            assert!(
                block.contains("background-color: transparent;"),
                "expected {selector} to have no highlight background"
            );
            assert!(
                block.contains("border-color: transparent;"),
                "expected {selector} to have no visible border"
            );
            assert!(
                block.contains("box-shadow: none;"),
                "expected {selector} to have no box-shadow"
            );
        }
    }

    #[test]
    fn pinned_tile_drag_origin_renders_borderless_transparent_copy() {
        assert!(
            !STATIC_LAUNCHER_CSS.contains(".kanso-pinned-tile.drag-origin-hidden"),
            "drag-origin-hidden must not hide the original pinned tile during drag"
        );
        let origin_block = STATIC_LAUNCHER_CSS
            .split(".kanso-pinned-tile.drag-origin {")
            .nth(1)
            .and_then(|s| s.split('}').next())
            .expect(".kanso-pinned-tile.drag-origin rule must exist");
        assert!(
            origin_block.contains("background-color: transparent;"),
            "expected .kanso-pinned-tile.drag-origin to have no highlight background"
        );
        assert!(
            origin_block.contains("border-color: transparent;"),
            "expected .kanso-pinned-tile.drag-origin to have no visible border"
        );
        assert!(
            origin_block.contains("box-shadow: none;"),
            "expected .kanso-pinned-tile.drag-origin to have no box-shadow"
        );
        let opacity_val: f64 = origin_block
            .lines()
            .find_map(|line| {
                let trimmed = line.trim();
                trimmed
                    .strip_prefix("opacity:")
                    .map(|v| v.trim().trim_end_matches(';'))
            })
            .expect("opacity property must be set on .kanso-pinned-tile.drag-origin")
            .parse()
            .expect("opacity must be a valid float");
        assert!(
            opacity_val > 0.0 && opacity_val < 1.0,
            "expected transparent copy opacity in (0.0, 1.0), got {opacity_val}"
        );

        let app_origin_block = STATIC_LAUNCHER_CSS
            .split("list.kanso-app-list row.drag-origin:selected {")
            .nth(1)
            .and_then(|s| s.split('}').next())
            .expect("list.kanso-app-list row.drag-origin rule must exist");
        assert!(
            app_origin_block.contains("background-color: transparent;"),
            "expected app list drag-origin row to have no highlight background"
        );
    }
}
