use gtk::gdk::Screen;
use gtk::prelude::{CssProviderExt, ObjectExt};
use gtk::{CssProvider, Settings, StyleContext, STYLE_PROVIDER_PRIORITY_USER};
use kanso_notifications_core::paths::{read_theme_mode, KansoNotificationPaths, ThemeMode};
use kanso_notifications_core::taskbar::AnchorGeometry;
use std::fs;

const FALLBACK_TOKENS: &str = r#"
@define-color kanso_bg           rgba(22, 22, 22, 0.50);
@define-color kanso_bg_elevated  rgba(32, 32, 32, 0.35);
@define-color kanso_bg_popover   rgba(28, 28, 28, 0.50);
@define-color kanso_bg_bar       rgba(22, 22, 22, 0.50);
@define-color kanso_border       rgba(255, 255, 255, 0.11);
@define-color kanso_border_hi    rgba(255, 255, 255, 0.18);
@define-color kanso_outline      rgba(255, 255, 255, 0.16);
@define-color kanso_top_bevel          rgba(255, 255, 255, 0.36);
@define-color kanso_top_bevel_inactive rgba(255, 255, 255, 0.16);
@define-color kanso_hover        rgba(255, 255, 255, 0.09);
@define-color kanso_active       rgba(167, 139, 250, 0.24);
@define-color kanso_accent       #a78bfa;
@define-color kanso_accent_fg    #141414;
@define-color kanso_fg           #f2f2f2;
@define-color kanso_fg_muted     #a6a6a6;
@define-color kanso_urgent       #f87171;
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

const STATIC_NOTIFICATIONS_CSS: &str = r#"
window.kanso-notif-center-window,
window.kanso-notif-backdrop,
window.kanso-notif-toast-window {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

.kanso-notif-center-frame {
    background-color: @kanso_bg_popover;
    color: @kanso_fg;
    border: 1px solid @kanso_outline;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
}

/* ---------------- Center Header ---------------- */

.kanso-notif-header {
    padding: 12px 14px 10px 14px;
    min-height: 30px;
}

.kanso-notif-title {
    color: @kanso_fg;
}

.kanso-notif-count-pill {
    background-color: @kanso_active;
    color: @kanso_accent;
    border: 1px solid alpha(@kanso_accent, 0.35);
    border-radius: 999px;
    padding: 1px 7px;
    min-width: 16px;
}

/* Persistent state toggle pill (Mute / Muted) */
button.kanso-notif-dnd-btn {
    background-color: alpha(@kanso_fg, 0.05);
    background-image: none;
    border: 1px solid @kanso_border;
    border-radius: 8px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg;
    padding: 4px 9px;
    min-height: 26px;
    min-width: 72px;
    transition: background-color 120ms ease, border-color 120ms ease, color 120ms ease;
}

button.kanso-notif-dnd-btn:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
}

button.kanso-notif-dnd-btn.active {
    background-color: @kanso_active;
    border-color: alpha(@kanso_accent, 0.55);
    color: @kanso_accent;
}

/* Quiet ghost actions (Clear All, Delete All, Back, Archived footer) */
button.kanso-notif-clear-btn,
button.kanso-notif-archive-btn,
button.kanso-notif-back-btn,
button.kanso-notif-delete-all-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 8px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg_muted;
    padding: 4px 9px;
    min-height: 26px;
    transition: background-color 120ms ease, border-color 120ms ease, color 120ms ease;
}

button.kanso-notif-back-btn {
    padding: 4px 7px;
    min-width: 26px;
    color: @kanso_fg;
}

button.kanso-notif-clear-btn:hover,
button.kanso-notif-archive-btn:hover,
button.kanso-notif-back-btn:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border;
    color: @kanso_fg;
}

button.kanso-notif-delete-all-btn:hover {
    background-color: alpha(@kanso_urgent, 0.14);
    border-color: alpha(@kanso_urgent, 0.48);
    color: @kanso_urgent;
}

button.kanso-notif-clear-btn:disabled,
button.kanso-notif-delete-all-btn:disabled {
    opacity: 0.36;
}

/* Accent-tinted banner action pills (Resume, Undo) */
button.kanso-notif-resume-btn,
button.kanso-notif-undo-btn {
    background-color: @kanso_active;
    background-image: none;
    border: 1px solid alpha(@kanso_accent, 0.45);
    border-radius: 7px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_accent;
    padding: 2px 9px;
    min-height: 22px;
    transition: background-color 120ms ease, border-color 120ms ease;
}

button.kanso-notif-resume-btn:hover,
button.kanso-notif-undo-btn:hover {
    background-color: alpha(@kanso_accent, 0.32);
    border-color: alpha(@kanso_accent, 0.70);
}

.kanso-notif-undo-bar {
    background-color: alpha(@kanso_accent, 0.10);
    border-top: 1px solid alpha(@kanso_accent, 0.22);
    padding: 6px 14px;
}

.kanso-notif-undo-label {
    color: @kanso_fg;
}

.kanso-notif-footer {
    background-color: alpha(@kanso_bg_elevated, 0.45);
    padding: 7px 14px 8px 14px;
    min-height: 28px;
}

.kanso-notif-footer-note {
    color: @kanso_fg_muted;
}

button.kanso-notif-archive-btn {
    padding: 4px 12px;
    min-height: 28px;
    color: @kanso_fg;
}

.kanso-notif-archive-pill {
    background-color: @kanso_active;
    color: @kanso_accent;
    border-radius: 999px;
    padding: 0px 6px;
    min-width: 14px;
}

separator.kanso-notif-divider {
    background-color: @kanso_border;
    min-height: 1px;
    margin: 0px;
}

/* ---------------- Auto-Paused Inhibitor Banner ---------------- */

.kanso-notif-inhibit-banner {
    background-color: alpha(@kanso_accent, 0.12);
    border-bottom: 1px solid alpha(@kanso_accent, 0.25);
    padding: 7px 14px;
}

.kanso-notif-inhibit-label {
    color: @kanso_fg;
}

/* ---------------- Scrollable Feed ---------------- */

scrolledwindow.kanso-notif-scroll {
    background-color: transparent;
    border: none;
}

scrolledwindow.kanso-notif-scroll viewport {
    background-color: transparent;
}

scrolledwindow.kanso-notif-scroll scrollbar {
    background-color: transparent;
    border: none;
    min-width: 6px;
}

scrolledwindow.kanso-notif-scroll scrollbar slider {
    background-color: alpha(@kanso_fg_muted, 0.35);
    border-radius: 999px;
    min-width: 4px;
    min-height: 24px;
    margin: 2px 1px;
}

scrolledwindow.kanso-notif-scroll scrollbar slider:hover {
    background-color: alpha(@kanso_fg_muted, 0.58);
}

.kanso-notif-feed {
    padding: 10px 12px 12px 12px;
}

/* ---------------- Empty State ---------------- */

.kanso-notif-empty-box {
    padding: 28px 18px 32px 18px;
}

.kanso-notif-empty-icon {
    color: @kanso_fg_muted;
    opacity: 0.65;
}

.kanso-notif-empty-title {
    color: @kanso_fg;
}

.kanso-notif-empty-sub {
    color: @kanso_fg_muted;
}

/* ---------------- Center Notification Cards & Groups ---------------- */

.kanso-notif-card {
    background-color: alpha(@kanso_fg, 0.045);
    border: 1px solid alpha(@kanso_border, 0.78);
    border-radius: 10px;
    padding: 10px 12px;
    color: @kanso_fg;
    transition: background-color 120ms ease, border-color 120ms ease, opacity 120ms ease;
}

.kanso-notif-card:hover,
.kanso-notif-card.hovered {
    background-color: alpha(@kanso_fg, 0.11);
    border-color: alpha(@kanso_fg, 0.24);
}

.kanso-notif-card.low {
    opacity: 0.88;
}

.kanso-notif-card.low:hover,
.kanso-notif-card.low.hovered {
    opacity: 0.98;
}

.kanso-notif-card.archived {
    background-color: alpha(@kanso_fg, 0.03);
    border-color: alpha(@kanso_border, 0.55);
    opacity: 0.90;
}

.kanso-notif-card.archived:hover,
.kanso-notif-card.archived.hovered {
    background-color: alpha(@kanso_fg, 0.10);
    border-color: alpha(@kanso_fg, 0.22);
    opacity: 0.98;
}

.kanso-notif-card.critical {
    border-color: alpha(@kanso_urgent, 0.60);
    box-shadow: inset 3px 0 0 @kanso_urgent;
}

.kanso-notif-card.critical:hover,
.kanso-notif-card.critical.hovered {
    background-color: alpha(@kanso_fg, 0.11);
    border-color: alpha(@kanso_urgent, 0.88);
    box-shadow: inset 3px 0 0 @kanso_urgent;
}

.kanso-notif-card.selected {
    border-color: alpha(@kanso_accent, 0.65);
    background-color: alpha(@kanso_accent, 0.11);
}

.kanso-notif-card.selected:hover,
.kanso-notif-card.selected.hovered {
    border-color: alpha(@kanso_accent, 0.85);
    background-color: alpha(@kanso_accent, 0.18);
}

.kanso-notif-unread-dot {
    background-color: @kanso_accent;
    border-radius: 999px;
    min-width: 6px;
    min-height: 6px;
}

.kanso-notif-restored-tag {
    color: alpha(@kanso_fg_muted, 0.80);
}

.kanso-notif-group-header-bubble {
    background-color: alpha(@kanso_fg, 0.06);
    border: 1px solid alpha(@kanso_border, 0.85);
    border-radius: 10px;
    padding: 7px 10px 7px 12px;
    color: @kanso_fg;
    transition: background-color 120ms ease, border-color 120ms ease;
}

.kanso-notif-group-header-bubble:hover,
.kanso-notif-group-header-bubble.hovered {
    background-color: alpha(@kanso_fg, 0.125);
    border-color: alpha(@kanso_fg, 0.26);
}

.kanso-notif-group-header-bubble.selected {
    border-color: alpha(@kanso_accent, 0.65);
    background-color: alpha(@kanso_accent, 0.11);
}

.kanso-notif-group-header-bubble.selected:hover,
.kanso-notif-group-header-bubble.selected.hovered {
    border-color: alpha(@kanso_accent, 0.85);
    background-color: alpha(@kanso_accent, 0.18);
}

.kanso-notif-group-title {
    color: @kanso_fg;
}

.kanso-notif-group-count-pill {
    background-color: alpha(@kanso_fg, 0.09);
    color: @kanso_fg_muted;
    border: 1px solid alpha(@kanso_border, 0.75);
    border-radius: 999px;
    padding: 1px 6px;
    min-width: 14px;
}

.kanso-notif-group-chevron {
    color: @kanso_fg_muted;
}

.kanso-notif-group-toggle-bubble {
    background-color: alpha(@kanso_fg, 0.045);
    border: 1px solid alpha(@kanso_border, 0.78);
    border-radius: 10px;
    padding: 6px 12px;
    color: @kanso_accent;
    transition: background-color 120ms ease, border-color 120ms ease;
}

.kanso-notif-group-toggle-bubble:hover,
.kanso-notif-group-toggle-bubble.hovered {
    background-color: alpha(@kanso_fg, 0.11);
    border-color: alpha(@kanso_fg, 0.24);
}

.kanso-notif-group-toggle-bubble.selected {
    border-color: alpha(@kanso_accent, 0.65);
    background-color: alpha(@kanso_accent, 0.11);
}

.kanso-notif-group-toggle-bubble.selected:hover,
.kanso-notif-group-toggle-bubble.selected.hovered {
    border-color: alpha(@kanso_accent, 0.85);
    background-color: alpha(@kanso_accent, 0.18);
}

.kanso-notif-group-toggle-icon,
.kanso-notif-group-toggle-label {
    color: @kanso_accent;
}

/* ---------------- Floating Toast Cards ---------------- */

.kanso-notif-toast-stack {
    padding: 0px;
}

.kanso-notif-toast-card {
    background-color: @kanso_bg_popover;
    background-image: linear-gradient(to bottom, alpha(@kanso_fg, 0.0), alpha(@kanso_fg, 0.0));
    border: 1px solid @kanso_outline;
    border-radius: 12px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    padding: 11px 13px;
    color: @kanso_fg;
    transition: background-image 120ms ease, border-color 120ms ease, opacity 120ms ease;
}

.kanso-notif-toast-card:hover,
.kanso-notif-toast-card.hovered {
    background-image: linear-gradient(to bottom, alpha(@kanso_fg, 0.11), alpha(@kanso_fg, 0.11));
    border-color: alpha(@kanso_fg, 0.30);
}

.kanso-notif-toast-card.low {
    opacity: 0.92;
}

.kanso-notif-toast-card.low:hover,
.kanso-notif-toast-card.low.hovered {
    opacity: 1.0;
}

.kanso-notif-toast-card.critical {
    border-color: alpha(@kanso_urgent, 0.75);
    box-shadow: inset 0 2px 0 @kanso_top_bevel, inset 3px 0 0 @kanso_urgent;
}

.kanso-notif-toast-card.critical:hover,
.kanso-notif-toast-card.critical.hovered {
    border-color: @kanso_urgent;
}

button.kanso-notif-overflow-btn {
    background-color: @kanso_bg_popover;
    background-image: none;
    border: 1px solid @kanso_outline;
    border-radius: 999px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    color: @kanso_fg;
    padding: 4px 12px;
    outline-style: none;
}

button.kanso-notif-overflow-btn:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
}

/* ---------------- Card Interior Typography & Controls ---------------- */

.kanso-notif-app-name {
    color: @kanso_fg_muted;
}

.kanso-notif-time {
    color: @kanso_fg_muted;
}

.kanso-notif-summary {
    color: @kanso_fg;
}

.kanso-notif-body {
    color: alpha(@kanso_fg, 0.88);
}

.kanso-notif-body link {
    color: @kanso_accent;
}

.kanso-notif-urgent-tag {
    background-color: alpha(@kanso_urgent, 0.18);
    color: @kanso_urgent;
    border-radius: 5px;
    padding: 0px 5px;
}

button.kanso-notif-close-btn,
button.kanso-notif-mini-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 7px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg_muted;
    min-width: 22px;
    min-height: 22px;
    padding: 1px 4px;
}

button.kanso-notif-close-btn:hover,
button.kanso-notif-mini-btn:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border;
    color: @kanso_fg;
}

button.kanso-notif-expand-btn {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
    outline-style: none;
    color: @kanso_accent;
    padding: 0px;
    min-height: 0px;
}

button.kanso-notif-expand-btn:hover {
    text-decoration: underline;
}

button.kanso-notif-action-btn {
    background-color: alpha(@kanso_fg, 0.07);
    background-image: none;
    border: 1px solid @kanso_border;
    border-radius: 8px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg;
    padding: 4px 10px;
    min-height: 26px;
}

button.kanso-notif-action-btn:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
}

button.kanso-notif-action-btn:active {
    background-color: @kanso_active;
    border-color: @kanso_accent;
}

/* ---------------- Progress Bar (`value` hint) ---------------- */

progressbar.kanso-notif-progress trough {
    background-color: alpha(@kanso_fg, 0.16);
    border-radius: 999px;
    min-height: 5px;
    border: none;
}

progressbar.kanso-notif-progress progress {
    background-color: @kanso_accent;
    border-radius: 999px;
    min-height: 5px;
    border: none;
}

/* ---------------- Inline Reply Row ---------------- */

entry.kanso-notif-reply-entry {
    background-color: alpha(@kanso_fg, 0.06);
    background-image: none;
    border: 1px solid @kanso_border;
    border-radius: 8px;
    color: @kanso_fg;
    caret-color: @kanso_accent;
    padding: 4px 8px;
    min-height: 28px;
    box-shadow: none;
}

entry.kanso-notif-reply-entry:focus {
    border-color: @kanso_accent;
    background-color: alpha(@kanso_fg, 0.09);
}

button.kanso-notif-reply-send {
    background-color: @kanso_accent;
    background-image: none;
    border: 1px solid @kanso_accent;
    border-radius: 8px;
    color: @kanso_accent_fg;
    padding: 4px 10px;
    min-height: 28px;
    box-shadow: none;
    outline-style: none;
}

button.kanso-notif-reply-send:hover {
    opacity: 0.90;
}

.kanso-notif-tooltip {
    background-color: alpha(@popover_bg_color, 0.94);
    border: 1px solid @kanso_outline;
    border-radius: 8px;
    box-shadow: inset 0 1px 0 @kanso_top_bevel, 0 4px 12px rgba(0, 0, 0, 0.35);
    color: @kanso_fg;
    padding: 4px 9px;
}

tooltip {
    background-color: @kanso_bg_popover;
    border: 1px solid @kanso_outline;
    border-radius: 8px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    color: @kanso_fg;
}
"#;

pub fn build_frame_css(anchor: &AnchorGeometry) -> String {
    let [tl, tr, br, bl] = anchor.corner_radii;
    let [bt, brw, bb, blw] = anchor.border_widths;
    let (bx, by) = anchor.bevel_side.inset_offset_px();
    let footer_bl = (bl - 1).max(0);
    let footer_br = (br - 1).max(0);

    format!(
        r#"
.kanso-notif-center-frame {{
    border-radius: {tl}px {tr}px {br}px {bl}px;
    border-style: solid;
    border-color: @kanso_outline;
    border-width: {bt}px {brw}px {bb}px {blw}px;
    box-shadow: inset {bx}px {by}px 0 @kanso_top_bevel;
}}

.kanso-notif-footer {{
    border-radius: 0px 0px {footer_br}px {footer_bl}px;
}}
"#
    )
}

pub fn load_tokens_css(paths: &KansoNotificationPaths) -> String {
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

pub fn load_typography_css(paths: &KansoNotificationPaths) -> String {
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

pub fn sync_gtk_theme_settings(paths: &KansoNotificationPaths) {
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

pub fn create_provider(paths: &KansoNotificationPaths, anchor: &AnchorGeometry) -> CssProvider {
    let provider = CssProvider::new();
    reload_provider(&provider, paths, anchor);
    if let Some(screen) = Screen::default() {
        StyleContext::add_provider_for_screen(&screen, &provider, STYLE_PROVIDER_PRIORITY_USER);
    }
    provider
}

pub fn reload_provider(
    provider: &CssProvider,
    paths: &KansoNotificationPaths,
    anchor: &AnchorGeometry,
) {
    sync_gtk_theme_settings(paths);
    let tokens = load_tokens_css(paths);
    let typography = load_typography_css(paths);
    let frame = build_frame_css(anchor);
    let combined = format!("{tokens}\n{typography}\n{STATIC_NOTIFICATIONS_CSS}\n{frame}");
    if let Err(err) = provider.load_from_data(combined.as_bytes()) {
        eprintln!("[WARN] kanso-notifications CSS load error: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanso_notifications_core::taskbar::{resolve_anchor_geometry, TaskbarEdge, TaskbarHints};

    #[test]
    fn frame_css_matches_all_taskbar_edges_and_bevels() {
        for (edge, expected_bevel, expected_radii) in [
            (
                TaskbarEdge::Bottom,
                "box-shadow: inset 0px 2px 0 @kanso_top_bevel;",
                "border-radius: 12px 12px 0px 0px;",
            ),
            (
                TaskbarEdge::Top,
                "box-shadow: inset 0px -2px 0 @kanso_top_bevel;",
                "border-radius: 0px 0px 12px 12px;",
            ),
            (
                TaskbarEdge::Right,
                "box-shadow: inset 2px 0px 0 @kanso_top_bevel;",
                "border-radius: 12px 0px 0px 12px;",
            ),
            (
                TaskbarEdge::Left,
                "box-shadow: inset -2px 0px 0 @kanso_top_bevel;",
                "border-radius: 0px 12px 12px 0px;",
            ),
        ] {
            let geo = resolve_anchor_geometry(&TaskbarHints {
                edge,
                margin_px: 0,
                ..TaskbarHints::default()
            });
            let css = build_frame_css(&geo);
            assert!(css.contains(expected_bevel), "{edge:?}: {css}");
            assert!(css.contains(expected_radii), "{edge:?}: {css}");
            assert!(!css.contains("-1px"), "{edge:?} negative radius: {css}");
        }
    }

    #[test]
    fn static_css_defines_hovered_styles_for_list_and_toast_cards() {
        for selector in [
            ".kanso-notif-card.hovered",
            ".kanso-notif-card.low.hovered",
            ".kanso-notif-card.archived.hovered",
            ".kanso-notif-card.critical.hovered",
            ".kanso-notif-card.selected.hovered",
            ".kanso-notif-group-header-bubble.hovered",
            ".kanso-notif-group-header-bubble.selected.hovered",
            ".kanso-notif-group-toggle-bubble.hovered",
            ".kanso-notif-group-toggle-bubble.selected.hovered",
            ".kanso-notif-toast-card.hovered",
            ".kanso-notif-toast-card.low.hovered",
            ".kanso-notif-toast-card.critical.hovered",
        ] {
            assert!(
                STATIC_NOTIFICATIONS_CSS.contains(selector),
                "missing hover selector: {selector}"
            );
        }
    }
}
