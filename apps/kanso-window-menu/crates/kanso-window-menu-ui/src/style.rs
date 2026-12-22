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
    padding: 8px 12px;
    min-width: 176px;
}

.kanso-wmenu-frame:not(.kanso-extruded),
.kanso-wmenu-frame.floating {
    background-color: @kanso_bg_menu;
    color: @kanso_fg;
    border: 1px solid @kanso_shell_outline;
    border-radius: 10px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel,
                0 3px 7px @kanso_shadow, 0 8px 18px @kanso_shadow;
}

separator.kanso-wmenu-sep {
    background-color: @kanso_border;
    min-height: 1px;
    margin: 4px 8px;
}
"#;

pub fn create_provider(paths: &KansoWindowMenuPaths) -> LiveStyle {
    LiveStyle::install(paths.kanso_dir(), STATIC_WINDOW_MENU_CSS)
}

#[cfg(test)]
mod tests {
    use super::STATIC_WINDOW_MENU_CSS;

    #[test]
    fn menu_css_delegates_row_styling_to_kanso_ui_and_keeps_acrylic_chrome() {
        assert!(!STATIC_WINDOW_MENU_CSS.contains("button.kanso-wmenu-item"));
        assert!(!STATIC_WINDOW_MENU_CSS.contains("kanso-wmenu-item-danger"));
        assert!(!STATIC_WINDOW_MENU_CSS.contains("alpha("));
        assert!(STATIC_WINDOW_MENU_CSS.contains("padding: 8px 12px;"));
        assert!(STATIC_WINDOW_MENU_CSS.contains("margin: 4px 8px;"));
        assert!(STATIC_WINDOW_MENU_CSS.contains("border: 1px solid @kanso_shell_outline;"));
        assert!(STATIC_WINDOW_MENU_CSS.contains(
            "box-shadow: inset 0 2px 0 @kanso_top_bevel,
                0 3px 7px @kanso_shadow, 0 8px 18px @kanso_shadow;"
        ));
    }
}
