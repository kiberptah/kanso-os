use kanso_switcher_core::paths::KansoSwitcherPaths;
use kanso_ui::foundation::LiveStyle;

const STATIC_SWITCHER_CSS: &str = r#"
window.kanso-switcher-window,
window.kanso-switcher-backdrop {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

.kanso-switcher-frame {
    background-color: @kanso_bg_popover;
    color: @kanso_fg;
    border: 1px solid @kanso_shell_outline;
    border-radius: 20px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    padding: 16px 18px 14px 18px;
}

.kanso-switcher-frame.has-caption {
    padding-bottom: 0px;
}

.kanso-switcher-row {
    background-color: transparent;
}

.kanso-switcher-card {
    background-color: transparent;
    border: 1px solid transparent;
    border-radius: 12px;
    padding: 8px 8px 8px 8px;
    transition: background-color 120ms ease-out;
}

.kanso-switcher-card.instant-selection,
.kanso-vswitcher-row.instant-selection,
.kanso-switcher-nav-btn.instant-nav,
.kanso-vswitcher-nav-btn.instant-nav {
    transition: none;
}

.kanso-switcher-card.hovered {
    background-color: @kanso_hover;
}

.kanso-switcher-card.selected {
    background-color: @kanso_active;
}

.kanso-switcher-card.selected.hovered {
    background-color: @kanso_accent_hover;
}

.kanso-switcher-card.minimized .kanso-switcher-icon {
    opacity: 0.76;
}

.kanso-switcher-icon {
    margin-top: 2px;
}

.kanso-switcher-caption {
    color: @kanso_fg;
    margin-top: 0px;
    margin-bottom: 0px;
    padding: 0px;
}

/* Keep the empty count slots allocated so selection cannot resize the panel. */
button.kanso-switcher-nav-btn {
    min-width: 82px;
    min-height: 80px;
    padding: 8px;
}

button.kanso-switcher-nav-btn.empty,
button.kanso-vswitcher-nav-btn.empty {
    opacity: 0;
}

/* ---------------- Vertical List Layout (.kanso-vswitcher-*) ---------------- */

window.kanso-vswitcher-window,
window.kanso-vswitcher-backdrop {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

.kanso-vswitcher-frame {
    background-color: @kanso_bg_popover;
    color: @kanso_fg;
    border: 1px solid @kanso_shell_outline;
    border-radius: 20px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    padding: 12px 12px;
}

.kanso-vswitcher-frame.scrolling {
    padding: 8px 0px 8px 12px;
}

.kanso-vswitcher-frame.scrolling:dir(rtl) {
    padding: 8px 12px 8px 0px;
}

.kanso-vswitcher-list {
    background-color: transparent;
}

.kanso-vswitcher-row {
    background-color: transparent;
    border: 1px solid transparent;
    border-radius: 12px;
    padding: 6px 10px;
    transition: background-color 120ms ease-out;
}

.kanso-vswitcher-row.hovered {
    background-color: @kanso_hover;
}

.kanso-vswitcher-row.selected {
    background-color: @kanso_active;
}

.kanso-vswitcher-row.selected.hovered {
    background-color: @kanso_accent_hover;
}

.kanso-vswitcher-row.minimized .kanso-vswitcher-icon,
.kanso-vswitcher-row.minimized .kanso-vswitcher-title {
    opacity: 0.76;
}

.kanso-vswitcher-icon {
    margin: 0px;
}

.kanso-vswitcher-title {
    color: @kanso_fg;
    margin: 0px;
    padding: 0px;
}
"#;

pub fn create_provider(paths: &KansoSwitcherPaths) -> LiveStyle {
    LiveStyle::install(paths.kanso_dir(), STATIC_SWITCHER_CSS)
}

#[cfg(test)]
mod tests {
    use super::STATIC_SWITCHER_CSS;

    #[test]
    fn switcher_css_uses_flat_fills_canonical_type_rtl_and_minimal_exceptions() {
        // Removed vertical nav overrides (now handled by .ku-compact and widget margin_end).
        assert!(!STATIC_SWITCHER_CSS
            .contains(".kanso-vswitcher-frame.scrolling button.kanso-vswitcher-nav-btn"));
        assert!(!STATIC_SWITCHER_CSS.contains("button.kanso-vswitcher-nav-btn {"));
        // Horizontal nav column keeps 8px padding on the 4px spacing grid.
        assert!(STATIC_SWITCHER_CSS.contains("padding: 8px;"));
        assert!(!STATIC_SWITCHER_CSS.contains("padding: 9px;"));
        // Flat hover fills with 120ms ease-out and zero outer accent border frames.
        assert_eq!(
            STATIC_SWITCHER_CSS
                .matches("transition: background-color 120ms ease-out;")
                .count(),
            2
        );
        assert!(!STATIC_SWITCHER_CSS.contains("border-color: @kanso_accent;"));
        assert!(!STATIC_SWITCHER_CSS.contains("border-color: @kanso_border;"));
        assert!(STATIC_SWITCHER_CSS.contains("background-color: @kanso_hover;"));
        assert!(STATIC_SWITCHER_CSS.contains("background-color: @kanso_active;"));
        assert!(STATIC_SWITCHER_CSS.contains("background-color: @kanso_accent_hover;"));
        // No font-weight overrides or selection weight jump on vertical titles.
        assert!(!STATIC_SWITCHER_CSS.contains("font-weight:"));
        assert!(
            !STATIC_SWITCHER_CSS.contains(".kanso-vswitcher-row.selected .kanso-vswitcher-title")
        );
        // RTL scroll padding mirrors LTR cleanly.
        assert!(STATIC_SWITCHER_CSS.contains(".kanso-vswitcher-frame.scrolling:dir(rtl)"));
        assert!(STATIC_SWITCHER_CSS.contains("padding: 8px 12px 8px 0px;"));
        // Acrylic frame chrome preserved for both layouts.
        assert!(STATIC_SWITCHER_CSS.contains("border: 1px solid @kanso_shell_outline;"));
        assert!(
            STATIC_SWITCHER_CSS
                .matches("box-shadow: inset 0 2px 0 @kanso_top_bevel;")
                .count()
                >= 2
        );
        assert!(!STATIC_SWITCHER_CSS.contains("alpha("));
    }
}
