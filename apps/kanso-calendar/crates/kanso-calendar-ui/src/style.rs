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
    padding: 16px 16px 12px 16px;
    background-color: transparent;
}

.kanso-cal-pane.has-bottom-rail,
.kanso-cal-menu-pane.has-bottom-rail {
    padding-bottom: 6px;
}

.kanso-cal-pane.has-top-rail,
.kanso-cal-menu-pane.has-top-rail {
    padding-top: 6px;
}

.kanso-cal-menu-pane {
    padding: 16px 16px 12px 16px;
    background-color: transparent;
    border-left: 1px solid @kanso_border;
}

.kanso-cal-menu-pane:dir(rtl),
.kanso-cal-menu-pane.rail-left {
    border-left: none;
    border-right: 1px solid @kanso_border;
}

.kanso-cal-menu-pane.rail-left:dir(rtl) {
    border-right: none;
    border-left: 1px solid @kanso_border;
}

/* Integrated transparent-bg adaptive rail inside the acrylic shell */
.kanso-cal-rail {
    padding: 12px 8px;
    background-color: transparent;
}

.kanso-cal-rail.rail-horizontal.rail-bottom {
    padding: 4px 16px 12px 16px;
}

.kanso-cal-rail.rail-horizontal.rail-top {
    padding: 12px 16px 4px 16px;
}

/* Header clock (sizes inherited from typography.css .kanso-title-1 / .kanso-caption / .kanso-overline) */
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
    margin-left: 4px;
    margin-bottom: 4px;
}

.kanso-cal-clock-meridiem:dir(rtl) {
    margin-left: 0px;
    margin-right: 4px;
}

/* Calendar interactive footer */
.kanso-cal-footer {
    color: @kanso_fg_muted;
    padding-top: 4px;
    margin-top: 8px;
}

.kanso-cal-footer-week {
    background-color: @kanso_control_bg;
    border-radius: 6px;
    padding: 4px 8px;
    color: @kanso_fg_muted;
    font-feature-settings: "tnum";
}

/* Menu headers */
.kanso-cal-menu-header {
    margin-bottom: 12px;
}

/* Plans, Zones & Timer Preset rows (flat Quiet) */
.kanso-cal-event-row,
.kanso-cal-todo-row,
.kanso-cal-zone-row,
.kanso-cal-preset-row {
    background-color: transparent;
    border: none;
    border-radius: 9px;
    padding: 4px 8px;
    transition: background-color 120ms ease-out;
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
}

.kanso-cal-event-bar {
    min-width: 3px;
    border-radius: 2px;
    background-color: @kanso_accent;
}

/* Plans Composer */
.kanso-cal-composer {
    margin-top: 12px;
}

/* Inline elevated in-window panels (.ku-panel supplies fill, bevel, shadow & 14px corners) */
.kanso-cal-time-pop {
    padding: 12px;
    margin-bottom: 8px;
}

.kanso-cal-search-card {
    padding: 12px;
    margin-top: 4px;
}

/* Timer H/M/S composite digit-field boxes */
.kanso-cal-hms-box {
    background-color: @kanso_bg_recessed;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 4px 10px;
    box-shadow: inset 0 2px 3px @kanso_shadow, inset 0 -1px @kanso_top_bevel;
    transition: border-color 120ms ease-out;
}

.kanso-cal-hms-box:hover {
    border-color: @kanso_border_hi;
}

.kanso-cal-hms-box:disabled {
    opacity: 0.55;
}

window.keyboard-focus .kanso-cal-hms-box.focused {
    background-image: linear-gradient(to right, transparent 4px, @kanso_focus_ring 4px, @kanso_focus_ring 7px, transparent 7px);
    background-repeat: no-repeat;
    background-size: 10px 18px;
    background-position: left center;
}

window.keyboard-focus .kanso-cal-hms-box.focused:dir(rtl) {
    background-position: right center;
}

entry.kanso-cal-hms-entry {
    background-color: transparent;
    background-image: none;
    border: none;
    outline: none;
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
    use super::STATIC_CALENDAR_CSS;
    use kanso_ui::foundation::{FALLBACK_EXTRUDED, FALLBACK_TYPOGRAPHY};

    fn rule_block<'a>(css: &'a str, selector: &str) -> &'a str {
        css.split(selector)
            .nth(1)
            .and_then(|rest| rest.split('}').next())
            .unwrap_or_else(|| panic!("missing CSS block for {selector}"))
    }

    #[test]
    fn fallback_constants_include_core_extruded_and_typography_rules() {
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded-bevel.seam-bottom {"));
        assert!(FALLBACK_TYPOGRAPHY.contains(".kanso-large-title,"));
        assert!(FALLBACK_TYPOGRAPHY.contains(".kanso-overline {"));
    }

    #[test]
    fn calendar_css_uses_shared_controls_and_minimal_dividers() {
        assert!(!STATIC_CALENDAR_CSS.contains("button."));
        assert!(!STATIC_CALENDAR_CSS.contains("scrolledwindow."));
        assert!(!STATIC_CALENDAR_CSS.contains("scrollbar"));
        assert!(!STATIC_CALENDAR_CSS.contains("entry.kanso-cal-entry"));
        assert!(STATIC_CALENDAR_CSS.contains("entry.kanso-cal-hms-entry"));

        let menu_pane = rule_block(STATIC_CALENDAR_CSS, ".kanso-cal-menu-pane {");
        assert!(menu_pane.contains("background-color: transparent;"));
        assert!(menu_pane.contains("border-left: 1px solid @kanso_border;"));
        assert!(STATIC_CALENDAR_CSS.contains(".kanso-cal-menu-pane:dir(rtl),"));
        assert!(STATIC_CALENDAR_CSS.contains(".kanso-cal-menu-pane.rail-left:dir(rtl) {"));

        assert!(!STATIC_CALENDAR_CSS.contains(".kanso-cal-head-divider"));
        for (selector, forbidden) in [
            (".kanso-cal-rail {", "border-"),
            (".kanso-cal-footer {", "border-top"),
            (".kanso-cal-menu-header {", "border-bottom"),
            (".kanso-cal-composer {", "border-top"),
        ] {
            let block = rule_block(STATIC_CALENDAR_CSS, selector);
            assert!(
                !block.contains(forbidden),
                "{selector} should not define {forbidden}: {block}"
            );
        }

        let time_pop = rule_block(STATIC_CALENDAR_CSS, ".kanso-cal-time-pop {");
        assert!(!time_pop.contains("@kanso_bg_popover"));
        assert!(!time_pop.contains("box-shadow"));
    }

    #[test]
    fn calendar_css_has_flat_rows_rtl_meridiem_and_gated_hms_focus() {
        let rows = rule_block(STATIC_CALENDAR_CSS, ".kanso-cal-preset-row {");
        assert!(rows.contains("background-color: transparent;"));
        assert!(rows.contains("border: none;"));
        assert!(rows.contains("border-radius: 9px;"));
        assert!(rows.contains("transition: background-color 120ms ease-out;"));

        let hms = rule_block(STATIC_CALENDAR_CSS, ".kanso-cal-hms-box {");
        assert!(hms.contains("background-color: @kanso_bg_recessed;"));
        assert!(hms.contains("border-radius: 10px;"));
        assert!(hms.contains("box-shadow: inset"));

        assert!(!STATIC_CALENDAR_CSS.contains("\n.kanso-cal-hms-box.focused {"));
        let hms_focus = rule_block(
            STATIC_CALENDAR_CSS,
            "window.keyboard-focus .kanso-cal-hms-box.focused {",
        );
        assert!(hms_focus.contains("@kanso_focus_ring"));
        assert!(!hms_focus.contains("@kanso_accent"));
        assert!(STATIC_CALENDAR_CSS.contains(".kanso-cal-clock-meridiem:dir(rtl) {"));
    }
}
