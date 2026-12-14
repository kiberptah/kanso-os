use kanso_ui::foundation::LiveStyle;
use kanso_window_menu_core::paths::KansoWindowMenuPaths;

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

/* Keep the compact menu row separate from the keyboard cursor. */
button.kanso-wmenu-item {
    border: 1px solid transparent;
    min-height: 0;
    min-width: 0;
    padding: 6px 10px;
    margin: 1px 0;
}

button.kanso-wmenu-item.kb-selected {
    background-color: @kanso_hover;
}

button.kanso-wmenu-item:hover,
button.kanso-wmenu-item.kb-selected {
    border-color: @kanso_border;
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
    background-color: @kanso_urgent_hover;
    border-color: @kanso_urgent_edge;
    color: @kanso_fg;
}

button.kanso-wmenu-item-danger:active {
    background-color: @kanso_urgent_hover;
    border-color: @kanso_urgent;
    color: @kanso_fg;
}

button.kanso-wmenu-item:hover .kanso-wmenu-item-icon,
button.kanso-wmenu-item.kb-selected .kanso-wmenu-item-icon {
    color: @kanso_fg;
}

button.kanso-wmenu-item-danger:hover .kanso-wmenu-item-icon,
button.kanso-wmenu-item-danger.kb-selected .kanso-wmenu-item-icon {
    color: @kanso_urgent;
}

separator.kanso-wmenu-sep {
    background-color: @kanso_border;
    min-height: 1px;
    margin: 4px 6px;
}
"#;

pub fn create_provider(paths: &KansoWindowMenuPaths) -> LiveStyle {
    LiveStyle::install(paths.kanso_dir(), STATIC_WINDOW_MENU_CSS)
}
