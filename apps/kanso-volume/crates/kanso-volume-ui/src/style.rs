use gtk::gdk::Screen;
use gtk::prelude::{CssProviderExt, ObjectExt};
use gtk::{CssProvider, Settings, StyleContext, STYLE_PROVIDER_PRIORITY_USER};
use kanso_volume_core::paths::{read_theme_mode, KansoVolumePaths, ThemeMode};
use kanso_volume_core::taskbar::AnchorGeometry;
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
@define-color window_bg_color    #1c1c1c;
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

const STATIC_VOLUME_CSS: &str = r#"
window.kanso-volume-window,
window.kanso-volume-output-window,
window.kanso-volume-backdrop {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

.kanso-volume-section-header {
    padding: 10px 14px 4px 14px;
    color: @kanso_fg_muted;
    letter-spacing: 0.05em;
}

scrolledwindow.kanso-volume-scroll {
    background-color: transparent;
    border: none;
}

scrolledwindow.kanso-volume-scroll viewport {
    background-color: transparent;
}

scrolledwindow.kanso-volume-scroll scrollbar,
scrolledwindow.kanso-volume-scroll scrollbar:hover,
scrolledwindow.kanso-volume-scroll scrollbar trough,
scrolledwindow.kanso-volume-scroll scrollbar trough:hover {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    margin: 0px;
    padding: 0px;
    min-width: 8px;
    opacity: 1;
    transition: none;
}

scrolledwindow.kanso-volume-scroll scrollbar,
scrolledwindow.kanso-volume-scroll scrollbar:hover {
    margin: 4px 4px 4px 0px;
}

scrolledwindow.kanso-volume-scroll scrollbar slider,
scrolledwindow.kanso-volume-scroll scrollbar slider:hover,
scrolledwindow.kanso-volume-scroll scrollbar slider:active,
scrolledwindow.kanso-volume-scroll scrollbar slider:hover:active {
    background-color: alpha(@kanso_fg_muted, 0.35);
    background-clip: border-box;
    border: none;
    border-radius: 999px;
    min-width: 4px;
    min-height: 24px;
    margin: 2px;
    opacity: 1;
    transition: none;
}

scrolledwindow.kanso-volume-scroll scrollbar slider:hover {
    background-color: alpha(@kanso_fg_muted, 0.58);
}

scrolledwindow.kanso-volume-scroll scrollbar slider:active,
scrolledwindow.kanso-volume-scroll scrollbar slider:hover:active {
    background-color: alpha(@kanso_fg, 0.72);
}

scrolledwindow.kanso-volume-scroll scrollbar slider:disabled {
    background-color: transparent;
}

.kanso-volume-apps-list {
    padding: 6px 12px 10px 12px;
}

.kanso-volume-empty-box {
    padding: 18px 16px;
}

.kanso-volume-empty-label {
    color: @kanso_fg_muted;
}

.kanso-volume-app-row {
    background-color: alpha(@kanso_fg, 0.04);
    border: 1px solid alpha(@kanso_border, 0.65);
    border-radius: 10px;
    padding: 8px 10px 6px 10px;
}

.kanso-volume-app-row:hover {
    background-color: alpha(@kanso_fg, 0.07);
    border-color: @kanso_border;
}

.kanso-volume-app-title {
    color: @kanso_fg;
}

.kanso-volume-muted-label {
    color: @kanso_fg_muted;
}

.kanso-volume-pct {
    color: @kanso_fg_muted;
    min-width: 40px;
}

separator.kanso-volume-divider {
    background-color: @kanso_border;
    min-height: 1px;
    margin: 0px;
}

.kanso-volume-master-section {
    background-color: transparent;
    padding: 10px 12px 12px 12px;
}

.kanso-volume-device-label {
    color: @kanso_fg;
}

button.kanso-volume-output-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 8px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg;
    padding: 3px 6px;
    margin: 0px;
    min-height: 26px;
}

button.kanso-volume-output-btn.expandable:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border;
}

button.kanso-volume-output-btn.expandable:active {
    background-color: alpha(@kanso_fg, 0.08);
    border-color: @kanso_border;
}

button.kanso-volume-output-btn.expanded,
button.kanso-volume-output-btn.expanded:hover,
button.kanso-volume-output-btn.expanded:active {
    background-color: @window_bg_color;
    border-color: @kanso_border;
    border-width: 0px 1px 1px 1px;
    border-radius: 0px 0px 8px 8px;
    padding: 4px 6px 3px 6px;
}

.kanso-volume-output-icon,
.kanso-volume-chevron {
    color: @kanso_fg_muted;
}

.kanso-volume-output-drawer {
    background-color: @window_bg_color;
    border-color: @kanso_border;
    border-radius: 8px 8px 0px 0px;
    border-bottom-width: 0px;
    box-shadow: inset 0px 2px 0 @kanso_top_bevel;
    padding: 10px 4px;
}

scrolledwindow.kanso-volume-output-scroll {
    background-color: transparent;
    border: none;
}

scrolledwindow.kanso-volume-output-scroll viewport {
    background-color: transparent;
}

scrolledwindow.kanso-volume-output-scroll scrollbar,
scrolledwindow.kanso-volume-output-scroll scrollbar:hover,
scrolledwindow.kanso-volume-output-scroll scrollbar trough,
scrolledwindow.kanso-volume-output-scroll scrollbar trough:hover {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    margin: 0px;
    padding: 0px;
    min-width: 8px;
    opacity: 1;
    transition: none;
}

scrolledwindow.kanso-volume-output-scroll scrollbar,
scrolledwindow.kanso-volume-output-scroll scrollbar:hover {
    margin: 2px 0px 2px 3px;
}

scrolledwindow.kanso-volume-output-scroll scrollbar slider,
scrolledwindow.kanso-volume-output-scroll scrollbar slider:hover,
scrolledwindow.kanso-volume-output-scroll scrollbar slider:active,
scrolledwindow.kanso-volume-output-scroll scrollbar slider:hover:active {
    background-color: alpha(@kanso_fg_muted, 0.35);
    background-clip: border-box;
    border: none;
    border-radius: 999px;
    min-width: 4px;
    min-height: 20px;
    margin: 2px;
    opacity: 1;
    transition: none;
}

scrolledwindow.kanso-volume-output-scroll scrollbar slider:hover {
    background-color: alpha(@kanso_fg_muted, 0.58);
}

scrolledwindow.kanso-volume-output-scroll scrollbar slider:active,
scrolledwindow.kanso-volume-output-scroll scrollbar slider:hover:active {
    background-color: alpha(@kanso_fg, 0.72);
}

scrolledwindow.kanso-volume-output-scroll scrollbar slider:disabled {
    background-color: transparent;
}

.kanso-volume-output-list {
    background-color: transparent;
    border: none;
    border-radius: 0px;
    padding: 0px;
    margin: 0px;
}

button.kanso-volume-output-row {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 7px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg;
    padding: 5px 8px;
    margin: 0px;
    min-height: 26px;
}

button.kanso-volume-output-row:hover {
    background-color: @kanso_hover;
    border-color: alpha(@kanso_border, 0.70);
}

button.kanso-volume-output-row.active {
    background-color: alpha(@kanso_accent, 0.16);
    border-color: alpha(@kanso_accent, 0.38);
}

button.kanso-volume-output-row.active:hover {
    background-color: alpha(@kanso_accent, 0.22);
    border-color: alpha(@kanso_accent, 0.50);
}

.kanso-volume-output-row-icon {
    color: @kanso_fg_muted;
}

button.kanso-volume-output-row.active .kanso-volume-output-row-icon,
.kanso-volume-check {
    color: @kanso_accent;
}

button.kanso-volume-mute-btn,
button.kanso-volume-mic-btn,
button.kanso-volume-mixer-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 8px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg;
    min-width: 28px;
    min-height: 28px;
    padding: 2px;
    margin: 0px;
}

button.kanso-volume-mute-btn:hover,
button.kanso-volume-mic-btn:hover,
button.kanso-volume-mixer-btn:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border;
}

button.kanso-volume-mute-btn:active,
button.kanso-volume-mic-btn:active,
button.kanso-volume-mixer-btn:active {
    background-color: @kanso_active;
    border-color: @kanso_accent;
}

button.kanso-volume-mute-btn.muted,
button.kanso-volume-mic-btn.muted {
    color: @kanso_urgent;
    background-color: alpha(@kanso_urgent, 0.14);
    border-color: alpha(@kanso_urgent, 0.35);
}

button.kanso-volume-mute-btn.muted:hover,
button.kanso-volume-mic-btn.muted:hover {
    background-color: alpha(@kanso_urgent, 0.22);
    border-color: alpha(@kanso_urgent, 0.50);
}

button.kanso-volume-mic-btn,
button.kanso-volume-mixer-btn {
    color: @kanso_fg_muted;
    min-width: 26px;
    min-height: 26px;
}

button.kanso-volume-mic-btn:hover,
button.kanso-volume-mixer-btn:hover {
    color: @kanso_fg;
}

button.kanso-volume-mic-btn.muted {
    color: @kanso_urgent;
}

scale.kanso-volume-slider {
    padding: 6px 0px;
    margin: 0px;
}

scale.kanso-volume-slider.over-amp {
    padding: 4px 0px 2px 0px;
}

scale.kanso-volume-slider marks indicator {
    color: alpha(@kanso_fg_muted, 0.65);
    min-height: 5px;
    min-width: 1px;
}

scale.kanso-volume-slider contents trough {
    background-color: alpha(@kanso_fg, 0.18);
    background-image: none;
    border: none;
    border-radius: 999px;
    min-height: 6px;
    box-shadow: none;
}

scale.kanso-volume-slider contents trough highlight {
    background-color: @kanso_accent;
    background-image: none;
    border: none;
    border-radius: 999px;
    min-height: 6px;
    box-shadow: none;
}

scale.kanso-volume-slider.muted contents trough highlight {
    background-color: alpha(@kanso_fg_muted, 0.45);
}

scale.kanso-volume-slider contents trough slider {
    background-color: @kanso_fg;
    background-image: none;
    border: 2px solid @kanso_accent;
    border-radius: 999px;
    min-width: 14px;
    min-height: 14px;
    margin: -5px 0px;
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.35);
}

scale.kanso-volume-slider.muted contents trough slider {
    background-color: @kanso_fg_muted;
    border-color: alpha(@kanso_fg_muted, 0.70);
}

scale.kanso-volume-slider:hover contents trough slider {
    min-width: 16px;
    min-height: 16px;
    margin: -6px 0px;
}

tooltip {
    background-color: @kanso_bg_popover;
    border: 1px solid @kanso_shell_outline;
    border-radius: 8px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    color: @kanso_fg;
}
"#;

pub fn build_frame_css(anchor: &AnchorGeometry) -> String {
    let [_, _, br, bl] = anchor.corner_radii;
    let master_bl = (bl - 1).max(0);
    let master_br = (br - 1).max(0);

    format!(
        r#"
.kanso-volume-master-section {{
    border-radius: 0px 0px {master_br}px {master_bl}px;
}}
"#
    )
}

pub fn load_extruded_css(paths: &KansoVolumePaths) -> String {
    fs::read_to_string(paths.extruded_css())
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .or_else(|| {
            fs::read_to_string("/etc/skel/.config/kanso/extruded.css")
                .ok()
                .filter(|raw| !raw.trim().is_empty())
        })
        .unwrap_or_else(|| FALLBACK_EXTRUDED.to_string())
}

pub fn load_tokens_css(paths: &KansoVolumePaths) -> String {
    let active_file = match read_theme_mode(paths) {
        ThemeMode::Dark => paths.tokens_dark_css(),
        ThemeMode::Light => paths.tokens_light_css(),
    };
    fs::read_to_string(&active_file)
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .or_else(|| {
            fs::read_to_string(paths.tokens_css())
                .ok()
                .filter(|raw| !raw.trim().is_empty() && !raw.contains("@import"))
        })
        .unwrap_or_else(|| FALLBACK_TOKENS.to_string())
}

pub fn load_typography_css(paths: &KansoVolumePaths) -> String {
    fs::read_to_string(paths.typography_css())
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .or_else(|| {
            fs::read_to_string("/etc/skel/.config/kanso/typography.css")
                .ok()
                .filter(|raw| !raw.trim().is_empty())
        })
        .unwrap_or_else(|| FALLBACK_TYPOGRAPHY.to_string())
}

pub fn sync_gtk_theme_settings(paths: &KansoVolumePaths) {
    let Some(settings) = Settings::default() else {
        return;
    };
    let dark = read_theme_mode(paths) == ThemeMode::Dark;
    let mut theme_name = if dark {
        "adw-gtk3-dark".to_string()
    } else {
        "adw-gtk3".to_string()
    };
    let mut icon_theme = if dark {
        "Kanso-Dark".to_string()
    } else {
        "Kanso-Light".to_string()
    };
    let mut font_name: Option<String> = None;
    let mut prefer_dark = dark;

    if let Ok(raw) = fs::read_to_string(paths.gtk3_dir().join("settings.ini")) {
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim();
                let val = v.trim();
                if val.is_empty() {
                    continue;
                }
                match key {
                    "gtk-theme-name" => theme_name = val.to_string(),
                    "gtk-icon-theme-name" => icon_theme = val.to_string(),
                    "gtk-font-name" => font_name = Some(val.to_string()),
                    "gtk-application-prefer-dark-theme" => {
                        prefer_dark = val == "1" || val.eq_ignore_ascii_case("true");
                    }
                    _ => {}
                }
            }
        }
    }

    settings.set_property("gtk-application-prefer-dark-theme", prefer_dark);
    settings.set_property("gtk-theme-name", &theme_name);
    settings.set_property("gtk-icon-theme-name", &icon_theme);
    if let Some(font) = font_name {
        settings.set_property("gtk-font-name", &font);
    }
}

pub fn create_provider(paths: &KansoVolumePaths, anchor: &AnchorGeometry) -> CssProvider {
    let provider = CssProvider::new();
    reload_provider(&provider, paths, anchor);
    if let Some(screen) = Screen::default() {
        StyleContext::add_provider_for_screen(&screen, &provider, STYLE_PROVIDER_PRIORITY_USER + 1);
    }
    provider
}

fn load_geometry_css(paths: &KansoVolumePaths) -> String {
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

pub fn reload_provider(provider: &CssProvider, paths: &KansoVolumePaths, anchor: &AnchorGeometry) {
    sync_gtk_theme_settings(paths);
    let tokens = load_tokens_css(paths);
    let typography = load_typography_css(paths);
    let extruded = load_extruded_css(paths);
    let geometry = load_geometry_css(paths);
    let frame = build_frame_css(anchor);
    let combined =
        format!("{tokens}\n{typography}\n{extruded}\n{STATIC_VOLUME_CSS}\n{geometry}\n{frame}");
    if let Err(err) = provider.load_from_data(combined.as_bytes()) {
        eprintln!("[WARN] kanso-volume CSS load error: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanso_volume_core::taskbar::{resolve_anchor_geometry, TaskbarEdge, TaskbarHints};

    #[test]
    fn extruded_css_and_master_section_radii_cover_all_edges() {
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded {"));
        assert!(FALLBACK_EXTRUDED.contains("background-color: @kanso_bg_bar;"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.seam-bottom {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.seam-top {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.seam-left {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.seam-right {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.floating {"));

        for (edge, expected_master_radii) in [
            (TaskbarEdge::Bottom, "border-radius: 0px 0px 0px 0px;"),
            (TaskbarEdge::Top, "border-radius: 0px 0px 9px 9px;"),
            (TaskbarEdge::Right, "border-radius: 0px 0px 0px 9px;"),
            (TaskbarEdge::Left, "border-radius: 0px 0px 9px 0px;"),
        ] {
            let geo = resolve_anchor_geometry(&TaskbarHints {
                edge,
                margin_px: 0,
                ..TaskbarHints::default()
            });
            let css = build_frame_css(&geo);
            assert!(css.contains(expected_master_radii), "{edge:?}: {css}");
            assert!(!css.contains("-1px"), "{edge:?} negative radius: {css}");
        }

        let floating = resolve_anchor_geometry(&TaskbarHints {
            edge: TaskbarEdge::Bottom,
            margin_px: 4,
            ..TaskbarHints::default()
        });
        let float_css = build_frame_css(&floating);
        assert!(float_css.contains("border-radius: 0px 0px 9px 9px;"));
    }
}
