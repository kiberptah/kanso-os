use gtk::gdk::Screen;
use gtk::prelude::{CssProviderExt, ObjectExt};
use gtk::{CssProvider, Settings, StyleContext, STYLE_PROVIDER_PRIORITY_USER};
use kanso_calendar_core::paths::{read_theme_mode, KansoCalendarPaths, ThemeMode};
use kanso_calendar_core::taskbar::AnchorGeometry;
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

const FALLBACK_EXTRUDED: &str = r#"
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

const STATIC_CALENDAR_CSS: &str = r#"
window.kanso-calendar-window,
window.kanso-calendar-backdrop {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

/* Main panes */
.kanso-cal-pane {
    padding: 14px 14px 12px 14px;
    background-color: transparent;
}

.kanso-cal-menu-pane {
    padding: 13px 14px 12px 14px;
    background-color: alpha(@kanso_fg, 0.025);
    border-left: 1px solid @kanso_border;
}

.kanso-cal-menu-pane.rail-left {
    border-left: none;
    border-right: 1px solid @kanso_border;
}

/* Integrated transparent-bg right icon rail inside the acrylic shell */
.kanso-cal-rail {
    padding: 10px 6px 12px 6px;
    background-color: transparent;
    border-left: 1px solid @kanso_border;
}

.kanso-cal-rail.rail-left {
    border-left: none;
    border-right: 1px solid @kanso_border;
}

button.kanso-cal-rail-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 8px;
    min-width: 34px;
    min-height: 34px;
    padding: 0px;
    color: @kanso_fg_muted;
    box-shadow: none;
    outline-style: none;
}

button.kanso-cal-rail-btn:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border;
    color: @kanso_fg;
}

button.kanso-cal-rail-btn.active {
    background-color: @kanso_active;
    border-color: @kanso_border_hi;
    color: @kanso_accent;
    box-shadow: inset -2px 0px 0 @kanso_accent;
}

button.kanso-cal-rail-btn.active:hover {
    background-color: alpha(@kanso_accent, 0.30);
    border-color: alpha(@kanso_accent, 0.55);
    color: @kanso_accent;
}

.kanso-cal-rail.rail-left button.kanso-cal-rail-btn.active {
    box-shadow: inset 2px 0px 0 @kanso_accent;
}

/* Header clock & date (sizes inherited from typography.css .kanso-title-1 / .kanso-caption / .kanso-overline) */
.kanso-cal-clock {
    font-weight: 300;
    color: @kanso_fg;
    font-feature-settings: "tnum";
}

.kanso-cal-clock-sec {
    font-weight: 400;
    color: @kanso_fg_muted;
    font-feature-settings: "tnum";
    margin-bottom: 4px;
}

.kanso-cal-clock-meridiem {
    color: @kanso_fg_muted;
    margin-left: 3px;
    margin-bottom: 4px;
}

button.kanso-cal-date-sub-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 7px;
    padding: 3px 7px;
    margin-right: -7px;
    color: @kanso_fg_muted;
    box-shadow: none;
    outline-style: none;
}

button.kanso-cal-date-sub-btn:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border;
    color: @kanso_fg;
}

.kanso-cal-head-divider {
    min-height: 1px;
    background-color: @kanso_border;
    margin: 9px 0px 8px 0px;
}

/* Direct Month & Year navigation pills */
button.kanso-cal-nav-pill {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 7px;
    padding: 3px 7px;
    min-height: 24px;
    color: @kanso_fg;
    box-shadow: none;
    outline-style: none;
}

button.kanso-cal-nav-pill.month-pill {
    margin-left: -7px;
}

button.kanso-cal-nav-pill.year-pill {
    color: @kanso_fg_muted;
    font-feature-settings: "tnum";
}

button.kanso-cal-nav-pill:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border;
    color: @kanso_fg;
}

button.kanso-cal-nav-pill.active {
    background-color: @kanso_active;
    border-color: @kanso_accent;
    color: @kanso_accent;
}

button.kanso-cal-nav-pill.active:hover {
    background-color: alpha(@kanso_accent, 0.30);
    border-color: @kanso_accent;
    color: @kanso_accent;
}

button.kanso-cal-today-pill {
    background-color: alpha(@kanso_accent, 0.14);
    background-image: none;
    border: 1px solid alpha(@kanso_accent, 0.34);
    border-radius: 999px;
    padding: 2px 9px;
    min-height: 22px;
    color: @kanso_accent;
    box-shadow: none;
    outline-style: none;
}

button.kanso-cal-today-pill:hover {
    background-color: @kanso_active;
    border-color: @kanso_accent;
}

button.kanso-cal-icon-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 6px;
    min-width: 26px;
    min-height: 26px;
    padding: 0px;
    color: @kanso_fg_muted;
    box-shadow: none;
    outline-style: none;
}

button.kanso-cal-icon-btn:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border;
    color: @kanso_fg;
}

button.kanso-cal-icon-btn.active {
    background-color: @kanso_active;
    border-color: @kanso_border_hi;
    color: @kanso_accent;
}

button.kanso-cal-icon-btn.active:hover {
    background-color: alpha(@kanso_accent, 0.30);
    border-color: alpha(@kanso_accent, 0.55);
    color: @kanso_accent;
}

button.kanso-cal-ghost-pill {
    background-color: alpha(@kanso_fg, 0.06);
    background-image: none;
    border: 1px solid @kanso_border;
    border-radius: 6px;
    padding: 4px 9px;
    min-height: 24px;
    color: @kanso_fg;
    box-shadow: none;
    outline-style: none;
}

button.kanso-cal-ghost-pill:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
}

button.kanso-cal-composer-add {
    background-color: alpha(@kanso_fg, 0.06);
    background-image: none;
    border: 1px solid @kanso_border;
    border-radius: 6px;
    min-width: 28px;
    min-height: 28px;
    padding: 0px;
    color: @kanso_fg;
    box-shadow: none;
    outline-style: none;
}

button.kanso-cal-composer-add:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
}

button.kanso-cal-accent-pill {
    background-color: @kanso_accent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 6px;
    padding: 5px 12px;
    min-height: 26px;
    color: @kanso_accent_fg;
    box-shadow: none;
    outline-style: none;
}

button.kanso-cal-accent-pill:hover {
    opacity: 0.92;
}

/* Calendar interactive footer */
.kanso-cal-footer {
    color: @kanso_fg_muted;
    border-top: 1px solid @kanso_border;
    padding-top: 8px;
    margin-top: 6px;
}

.kanso-cal-footer-week {
    background-color: alpha(@kanso_fg, 0.06);
    border-radius: 5px;
    padding: 2px 6px;
    color: @kanso_fg_muted;
    font-feature-settings: "tnum";
}

.kanso-cal-footer-rel {
    color: @kanso_fg_muted;
}

button.kanso-cal-footer-action {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 6px;
    padding: 2px 7px;
    margin-right: -7px;
    min-height: 22px;
    color: @kanso_fg_muted;
    box-shadow: none;
    outline-style: none;
}

button.kanso-cal-footer-action:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border;
    color: @kanso_fg;
}

button.kanso-cal-footer-action.has-plans {
    color: @kanso_accent;
}

button.kanso-cal-footer-action.has-plans:hover {
    background-color: @kanso_active;
    border-color: alpha(@kanso_accent, 0.45);
    color: @kanso_accent;
}

/* Menu headers & scrollable content */
.kanso-cal-menu-header {
    padding-bottom: 7px;
    border-bottom: 1px solid @kanso_border;
    margin-bottom: 6px;
}

.kanso-cal-kicker {
    color: @kanso_fg_muted;
    letter-spacing: 0.05em;
    margin-top: 4px;
    margin-bottom: 2px;
}

.kanso-cal-muted {
    color: @kanso_fg_muted;
}

scrolledwindow.kanso-cal-scroll,
scrolledwindow.kanso-cal-scroll viewport {
    background-color: transparent;
    border: none;
}

scrolledwindow.kanso-cal-scroll scrollbar {
    background-color: transparent;
    border: none;
    min-width: 6px;
}

scrolledwindow.kanso-cal-scroll scrollbar slider {
    background-color: alpha(@kanso_fg_muted, 0.35);
    border-radius: 999px;
    min-width: 4px;
    min-height: 24px;
    margin: 2px 1px;
}

scrolledwindow.kanso-cal-scroll scrollbar slider:hover {
    background-color: alpha(@kanso_fg_muted, 0.58);
}

/* Plans, Zones & Timer Preset rows */
.kanso-cal-event-row,
.kanso-cal-todo-row,
.kanso-cal-zone-row,
.kanso-cal-preset-row {
    background-color: alpha(@kanso_fg, 0.055);
    border: 1px solid transparent;
    border-radius: 7px;
    padding: 5px 8px;
}

.kanso-cal-event-row:hover,
.kanso-cal-event-row.hovered,
.kanso-cal-todo-row:hover,
.kanso-cal-todo-row.hovered,
.kanso-cal-zone-row:hover,
.kanso-cal-zone-row.hovered,
.kanso-cal-preset-row:hover,
.kanso-cal-preset-row.hovered {
    background-color: @kanso_hover;
    border-color: @kanso_border;
}

.kanso-cal-event-bar {
    min-width: 3px;
    border-radius: 2px;
    background-color: @kanso_accent;
}

button.kanso-cal-todo-check {
    background-color: transparent;
    background-image: none;
    border: 1.5px solid @kanso_fg_muted;
    border-radius: 4px;
    min-width: 16px;
    min-height: 16px;
    padding: 0px;
    color: @kanso_accent_fg;
    box-shadow: none;
    outline-style: none;
}

button.kanso-cal-todo-check.done {
    background-color: @kanso_accent;
    border-color: @kanso_accent;
}

label.kanso-cal-todo-done {
    color: @kanso_fg_muted;
}

button.kanso-cal-todo-text {
    background-color: transparent;
    background-image: none;
    border: none;
    padding: 0px;
    margin: 0px;
    min-height: 0px;
    min-width: 0px;
    color: @kanso_fg;
    box-shadow: none;
    outline-style: none;
}

button.kanso-cal-todo-text:hover {
    background-color: transparent;
}

button.kanso-cal-row-del {
    background-color: transparent;
    background-image: none;
    border: none;
    border-radius: 5px;
    min-width: 20px;
    min-height: 20px;
    padding: 0px;
    color: alpha(@kanso_fg_muted, 0.72);
    box-shadow: none;
    outline-style: none;
    opacity: 0.0;
    transition: opacity 110ms ease, background-color 110ms ease, color 110ms ease;
}

.kanso-cal-event-row.hovered button.kanso-cal-row-del,
.kanso-cal-todo-row.hovered button.kanso-cal-row-del,
.kanso-cal-zone-row.hovered button.kanso-cal-row-del,
.kanso-cal-preset-row.hovered button.kanso-cal-row-del:not(:disabled),
button.kanso-cal-row-del:hover:not(:disabled),
button.kanso-cal-row-del.always-visible {
    opacity: 1.0;
}

button.kanso-cal-row-del.preset-del {
    opacity: 0.65;
}

button.kanso-cal-row-del.preset-del:disabled {
    opacity: 0.22;
}

button.kanso-cal-row-del:hover:not(:disabled) {
    background-color: @kanso_hover;
    color: @kanso_fg;
}

/* Plans Composer (left time selector + entry + add) */
.kanso-cal-composer {
    padding-top: 8px;
    margin-top: 6px;
    border-top: 1px solid @kanso_border;
}

button.kanso-cal-time-pill {
    background-color: alpha(@kanso_fg, 0.06);
    background-image: none;
    border: 1px solid @kanso_border;
    border-radius: 6px;
    padding: 4px 8px;
    min-height: 28px;
    color: @kanso_fg_muted;
    box-shadow: none;
    outline-style: none;
    font-feature-settings: "tnum";
}

button.kanso-cal-time-pill:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
    color: @kanso_fg;
}

button.kanso-cal-time-pill.has-time {
    background-color: @kanso_active;
    border-color: @kanso_accent;
    color: @kanso_accent;
}

button.kanso-cal-time-pill.has-time:hover {
    background-color: alpha(@kanso_accent, 0.30);
    border-color: @kanso_accent;
    color: @kanso_accent;
}

entry.kanso-cal-entry {
    background-color: alpha(@kanso_fg, 0.055);
    background-image: none;
    border: 1px solid @kanso_border;
    border-radius: 6px;
    padding: 4px 8px;
    min-height: 28px;
    color: @kanso_fg;
    caret-color: @kanso_fg;
    box-shadow: none;
}

entry.kanso-cal-entry:focus {
    border-color: @kanso_accent;
}

/* Inline Time & Duration Popover Card */
.kanso-cal-time-pop {
    background-color: @kanso_bg_popover;
    border: 1px solid @kanso_border;
    border-radius: 9px;
    padding: 9px 10px;
    margin-bottom: 6px;
    box-shadow: inset 0px 2px 0 @kanso_top_bevel;
}

button.kanso-cal-seg-btn {
    background-color: alpha(@kanso_fg, 0.05);
    background-image: none;
    border: 1px solid @kanso_border;
    border-radius: 6px;
    padding: 4px 8px;
    min-height: 24px;
    color: @kanso_fg_muted;
    box-shadow: none;
    outline-style: none;
}

button.kanso-cal-seg-btn:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
    color: @kanso_fg;
}

button.kanso-cal-seg-btn.active {
    background-color: @kanso_active;
    border-color: @kanso_accent;
    color: @kanso_accent;
}

button.kanso-cal-seg-btn.active:hover {
    background-color: alpha(@kanso_accent, 0.30);
    border-color: @kanso_accent;
    color: @kanso_accent;
}

button.kanso-cal-chip {
    background-color: alpha(@kanso_fg, 0.055);
    background-image: none;
    border: 1px solid @kanso_border;
    border-radius: 6px;
    padding: 4px 8px;
    min-height: 24px;
    color: @kanso_fg_muted;
    box-shadow: none;
    outline-style: none;
}

button.kanso-cal-chip:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
    color: @kanso_fg;
}

button.kanso-cal-chip.active {
    background-color: @kanso_active;
    border-color: @kanso_accent;
    color: @kanso_accent;
}

button.kanso-cal-chip.active:hover {
    background-color: alpha(@kanso_accent, 0.30);
    border-color: @kanso_accent;
    color: @kanso_accent;
}

/* Timer H/M/S in-field boxes */
.kanso-cal-hms-box {
    background-color: alpha(@kanso_fg, 0.055);
    border: 1px solid @kanso_border;
    border-radius: 6px;
    padding: 2px 6px;
}

.kanso-cal-hms-box.focused {
    border-color: @kanso_accent;
}

entry.kanso-cal-hms-entry {
    background-color: transparent;
    background-image: none;
    border: none;
    padding: 2px 0px;
    min-width: 24px;
    min-height: 22px;
    color: @kanso_fg;
    caret-color: @kanso_fg;
    box-shadow: none;
    font-feature-settings: "tnum";
}

.kanso-cal-hms-unit {
    color: @kanso_fg_muted;
}

/* Dashed + Add button (Timer presets & Zones) */
button.kanso-cal-add-dashed {
    background-color: transparent;
    background-image: none;
    border: 1px dashed @kanso_border_hi;
    border-radius: 7px;
    padding: 6px 8px;
    min-height: 28px;
    color: @kanso_fg_muted;
    box-shadow: none;
    outline-style: none;
}

button.kanso-cal-add-dashed:hover {
    background-color: @kanso_hover;
    border-color: @kanso_accent;
    color: @kanso_fg;
}

/* Zones inline search card */
.kanso-cal-search-card {
    background-color: alpha(@kanso_fg, 0.055);
    border: 1px solid @kanso_border;
    border-radius: 8px;
    padding: 7px;
}

button.kanso-cal-zone-result {
    background-color: transparent;
    background-image: none;
    border: none;
    border-radius: 5px;
    padding: 4px 6px;
    color: @kanso_fg;
    box-shadow: none;
    outline-style: none;
}

button.kanso-cal-zone-result:hover {
    background-color: @kanso_active;
}

.kanso-cal-accent-text {
    color: @kanso_accent;
    font-feature-settings: "tnum";
}

.kanso-cal-tnum {
    font-feature-settings: "tnum";
}

tooltip {
    background-color: @kanso_bg_popover;
    border: 1px solid @kanso_shell_outline;
    border-radius: 8px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    color: @kanso_fg;
}
"#;

fn load_tokens_css(paths: &KansoCalendarPaths) -> String {
    let mode = read_theme_mode(paths);
    let mode_path = match mode {
        ThemeMode::Dark => paths.tokens_dark_css_path(),
        ThemeMode::Light => paths.tokens_light_css_path(),
    };
    if let Ok(raw) = fs::read_to_string(&mode_path) {
        if !raw.trim().is_empty() {
            return raw;
        }
    }
    if let Ok(raw) = fs::read_to_string(paths.tokens_css_path()) {
        if !raw.trim().is_empty() && !raw.trim_start().starts_with("@import") {
            return raw;
        }
    }
    FALLBACK_TOKENS.to_string()
}

fn load_typography_css(paths: &KansoCalendarPaths) -> String {
    fs::read_to_string(paths.typography_css_path())
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .or_else(|| {
            fs::read_to_string("/etc/skel/.config/kanso/typography.css")
                .ok()
                .filter(|raw| !raw.trim().is_empty())
        })
        .unwrap_or_else(|| FALLBACK_TYPOGRAPHY.to_string())
}

fn load_extruded_css(paths: &KansoCalendarPaths) -> String {
    fs::read_to_string(paths.extruded_css_path())
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .or_else(|| {
            fs::read_to_string("/etc/skel/.config/kanso/extruded.css")
                .ok()
                .filter(|raw| !raw.trim().is_empty())
        })
        .unwrap_or_else(|| FALLBACK_EXTRUDED.to_string())
}

fn load_geometry_css(paths: &KansoCalendarPaths) -> String {
    fs::read_to_string(paths.geometry_css_path())
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .or_else(|| {
            fs::read_to_string("/etc/skel/.config/kanso/geometry.css")
                .ok()
                .filter(|raw| !raw.trim().is_empty())
        })
        .unwrap_or_default()
}

pub fn sync_gtk_theme_settings(paths: &KansoCalendarPaths) {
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

    if let Ok(raw) = fs::read_to_string(paths.gtk3_settings_ini()) {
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

pub fn create_provider(paths: &KansoCalendarPaths, anchor: &AnchorGeometry) -> CssProvider {
    let provider = CssProvider::new();
    reload_provider(&provider, paths, anchor);
    if let Some(screen) = Screen::default() {
        StyleContext::add_provider_for_screen(&screen, &provider, STYLE_PROVIDER_PRIORITY_USER + 1);
    }
    provider
}

pub fn reload_provider(
    provider: &CssProvider,
    paths: &KansoCalendarPaths,
    _anchor: &AnchorGeometry,
) {
    sync_gtk_theme_settings(paths);
    let tokens = load_tokens_css(paths);
    let typography = load_typography_css(paths);
    let extruded = load_extruded_css(paths);
    let geometry = load_geometry_css(paths);
    let combined = format!("{tokens}\n{typography}\n{extruded}\n{STATIC_CALENDAR_CSS}\n{geometry}");
    if let Err(err) = provider.load_from_data(combined.as_bytes()) {
        eprintln!("[WARN] kanso-calendar CSS load error: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_constants_include_core_extruded_and_typography_rules() {
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded-bevel.seam-bottom {"));
        assert!(FALLBACK_TYPOGRAPHY.contains(".kanso-large-title,"));
        assert!(FALLBACK_TYPOGRAPHY.contains(".kanso-overline {"));
    }
}
