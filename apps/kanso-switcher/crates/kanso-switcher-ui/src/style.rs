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

.kanso-switcher-scroll,
.kanso-switcher-scroll > viewport {
    background-color: transparent;
    border: none;
}

.kanso-switcher-row {
    background-color: transparent;
}

.kanso-switcher-card {
    background-color: transparent;
    border: 1px solid transparent;
    border-radius: 13px;
    padding: 8px 8px 8px 8px;
}

.kanso-switcher-card.hovered {
    background-color: @kanso_subtle_hover;
    border-color: @kanso_border;
}

.kanso-switcher-card.selected {
    background-color: @kanso_active;
    border-color: @kanso_accent;
}

.kanso-switcher-card.selected.hovered {
    background-color: @kanso_accent_hover;
    border-color: @kanso_accent;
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
    padding: 9px;
}

button.kanso-switcher-nav-btn.empty,
button.kanso-vswitcher-nav-btn.empty {
    opacity: 0;
}

/* The strip allows 8 px plus the gap below the previews. */
.kanso-switcher-scroll scrollbar.horizontal,
.kanso-switcher-scroll scrollbar.horizontal trough {
    margin-top: 4px;
    min-height: 8px;
}

.kanso-switcher-scroll scrollbar.horizontal slider {
    min-width: 36px;
    margin: 2px 4px;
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

.kanso-vswitcher-frame.scrolling button.kanso-vswitcher-nav-btn {
    margin-right: 12px;
}

.kanso-vswitcher-scroll,
.kanso-vswitcher-scroll > viewport {
    background-color: transparent;
    border: none;
}

.kanso-vswitcher-list {
    background-color: transparent;
}

.kanso-vswitcher-row {
    background-color: transparent;
    border: 1px solid transparent;
    border-radius: 13px;
    padding: 6px 10px;
}

.kanso-vswitcher-row.hovered {
    background-color: @kanso_subtle_hover;
    border-color: @kanso_border;
}

.kanso-vswitcher-row.selected {
    background-color: @kanso_active;
    border-color: @kanso_accent;
}

.kanso-vswitcher-row.selected.hovered {
    background-color: @kanso_accent_hover;
    border-color: @kanso_accent;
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
    font-weight: 600;
    margin: 0px;
    padding: 0px;
}

.kanso-vswitcher-row.selected .kanso-vswitcher-title {
    font-weight: 700;
}

button.kanso-vswitcher-nav-btn {
    min-width: 120px;
    min-height: 26px;
    padding: 4px 13px;
}

/* Center the thumb in the fixed 18 px reserved alongside the previews. */
.kanso-vswitcher-scroll scrollbar.vertical,
.kanso-vswitcher-scroll scrollbar.vertical trough {
    min-width: 18px;
}

.kanso-vswitcher-scroll scrollbar.vertical slider {
    min-height: 36px;
    margin: 4px 7px;
}
"#;

pub fn create_provider(paths: &KansoSwitcherPaths) -> LiveStyle {
    LiveStyle::install(paths.kanso_dir(), STATIC_SWITCHER_CSS)
}
