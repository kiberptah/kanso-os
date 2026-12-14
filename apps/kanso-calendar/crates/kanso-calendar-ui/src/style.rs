use kanso_calendar_core::paths::KansoCalendarPaths;
use kanso_ui::foundation::LiveStyle;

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
    background-color: @kanso_bg_recessed;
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

button.ku-icon.kanso-cal-rail-btn {
    border: 1px solid transparent;
    min-width: 34px;
    min-height: 34px;
    color: @kanso_fg_muted;
}

button.kanso-cal-rail-btn:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border;
    color: @kanso_fg;
}

button.kanso-cal-rail-btn.active {
    background-color: @kanso_active;
    border-color: @kanso_border_hi;
    color: @kanso_accent_text;
    box-shadow: inset -2px 0px 0 @kanso_accent;
}

button.kanso-cal-rail-btn.active:hover {
    background-color: @kanso_accent_hover;
    border-color: @kanso_accent_edge;
    color: @kanso_accent_text;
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
    color: @kanso_accent_text;
}

button.kanso-cal-nav-pill.active:hover {
    background-color: @kanso_accent_hover;
    border-color: @kanso_accent;
    color: @kanso_accent_text;
}

button.kanso-cal-today-pill {
    background-color: @kanso_accent_subtle;
    background-image: none;
    border: 1px solid @kanso_accent_edge;
    border-radius: 999px;
    padding: 2px 9px;
    min-height: 22px;
    color: @kanso_accent_text;
    box-shadow: none;
    outline-style: none;
}

button.kanso-cal-today-pill:hover {
    background-color: @kanso_active;
    border-color: @kanso_accent;
}

button.ku-icon.kanso-cal-icon-btn {
    border: 1px solid transparent;
    min-width: 26px;
    min-height: 26px;
    color: @kanso_fg_muted;
}

button.kanso-cal-icon-btn:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border;
    color: @kanso_fg;
}

button.kanso-cal-icon-btn.active {
    background-color: @kanso_active;
    border-color: @kanso_border_hi;
    color: @kanso_accent_text;
}

button.kanso-cal-icon-btn.active:hover {
    background-color: @kanso_accent_hover;
    border-color: @kanso_accent_edge;
    color: @kanso_accent_text;
}

button.ku-icon.kanso-cal-composer-add {
    min-width: 30px;
    min-height: 30px;
}

/* Calendar interactive footer */
.kanso-cal-footer {
    color: @kanso_fg_muted;
    border-top: 1px solid @kanso_border;
    padding-top: 8px;
    margin-top: 6px;
}

.kanso-cal-footer-week {
    background-color: @kanso_control_bg;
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
    color: @kanso_accent_text;
}

button.kanso-cal-footer-action.has-plans:hover {
    background-color: @kanso_active;
    border-color: @kanso_accent_edge;
    color: @kanso_accent_text;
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

scrolledwindow.kanso-cal-scroll,
scrolledwindow.kanso-cal-scroll viewport {
    background-color: transparent;
    border: none;
}

/* Plans, Zones & Timer Preset rows */
.kanso-cal-event-row,
.kanso-cal-todo-row,
.kanso-cal-zone-row,
.kanso-cal-preset-row {
    background-color: @kanso_control_bg;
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

button.ku-icon.kanso-cal-row-del {
    min-width: 20px;
    min-height: 20px;
    color: @kanso_fg_muted;
    opacity: 0;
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
    background-color: @kanso_control_bg;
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
    color: @kanso_accent_text;
}

button.kanso-cal-time-pill.has-time:hover {
    background-color: @kanso_accent_hover;
    border-color: @kanso_accent;
    color: @kanso_accent_text;
}

entry.kanso-cal-entry {
    padding: 0 8px;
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
    background-color: @kanso_control_bg;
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
    color: @kanso_accent_text;
}

button.kanso-cal-seg-btn.active:hover {
    background-color: @kanso_accent_hover;
    border-color: @kanso_accent;
    color: @kanso_accent_text;
}

button.kanso-cal-chip {
    background-color: @kanso_control_bg;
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
    color: @kanso_accent_text;
}

button.kanso-cal-chip.active:hover {
    background-color: @kanso_accent_hover;
    border-color: @kanso_accent;
    color: @kanso_accent_text;
}

/* Timer H/M/S in-field boxes */
.kanso-cal-hms-box {
    background-color: @kanso_control_bg;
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
    border: 1px dashed @kanso_border_hi;
    color: @kanso_fg_muted;
}

button.kanso-cal-add-dashed:hover {
    background-color: @kanso_hover;
    border-color: @kanso_accent;
    color: @kanso_fg;
}

/* Zones inline search card */
.kanso-cal-search-card {
    background-color: @kanso_control_bg;
    border: 1px solid @kanso_border;
    border-radius: 8px;
    padding: 7px;
}

button.kanso-cal-zone-result {
    min-height: 28px;
    padding: 0 6px;
}

.kanso-cal-accent-text {
    color: @kanso_accent_text;
    font-feature-settings: "tnum";
}

.kanso-cal-tnum {
    font-feature-settings: "tnum";
}
"#;

pub fn create_provider(paths: &KansoCalendarPaths) -> LiveStyle {
    LiveStyle::install(paths.kanso_config_dir(), STATIC_CALENDAR_CSS)
}

#[cfg(test)]
mod tests {
    use kanso_ui::foundation::{FALLBACK_EXTRUDED, FALLBACK_TYPOGRAPHY};

    #[test]
    fn fallback_constants_include_core_extruded_and_typography_rules() {
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded-bevel.seam-bottom {"));
        assert!(FALLBACK_TYPOGRAPHY.contains(".kanso-large-title,"));
        assert!(FALLBACK_TYPOGRAPHY.contains(".kanso-overline {"));
    }
}
