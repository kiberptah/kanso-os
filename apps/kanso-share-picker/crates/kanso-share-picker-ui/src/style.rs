use kanso_share_picker_core::paths::KansoSharePickerPaths;
use kanso_ui::foundation::LiveStyle;
use std::cell::Cell;

thread_local! {
    static PREVIEW_CORNER_RADIUS: Cell<f64> = const { Cell::new(9.0) };
}

pub fn current_preview_corner_radius() -> f64 {
    PREVIEW_CORNER_RADIUS.with(Cell::get)
}

const STATIC_PICKER_CSS: &str = r#"
window.kanso-share-window,
window.kanso-share-window.background,
window.kanso-share-backdrop,
window.kanso-share-backdrop.background {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

.kanso-share-frame {
    background-color: @kanso_bg_popover;
    color: @kanso_fg;
    border: 1px solid @kanso_shell_outline;
    border-radius: 20px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
}

.kanso-share-titlebar {
    min-height: 36px;
    background-color: transparent;
    padding: 0;
    margin: 0;
}

.kanso-share-titlebar-label {
    color: @kanso_fg;
}

button.kanso-share-close-btn {
    background-color: transparent;
    background-image: none;
    border: none;
    border-radius: 0 19px 0 10px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg;
    min-width: 48px;
    min-height: 36px;
    padding: 0;
    margin: 0;
}

button.kanso-share-close-btn:hover {
    background-color: @kanso_close_hover;
    color: @kanso_close_fg;
}

button.kanso-share-close-btn:active {
    background-color: @kanso_close_pressed;
    color: @kanso_close_fg;
}

.kanso-share-root,
scrolledwindow.kanso-share-scroll,
scrolledwindow.kanso-share-scroll > viewport {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

.kanso-share-icon-badge {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border_hi;
    border-radius: 14px;
    padding: 10px;
}

.kanso-share-header-icon {
    color: @kanso_accent;
}

.kanso-share-title {
    color: @kanso_fg;
}

.kanso-share-subtitle {
    color: @kanso_fg_muted;
}

.kanso-share-tabs {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 3px;
}

button.kanso-share-tab-btn {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 7px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg_muted;
    padding: 6px 12px;
    font-weight: 600;
}

button.kanso-share-tab-btn:hover {
    background-color: @kanso_hover;
    color: @kanso_fg;
}

button.kanso-share-tab-btn.active {
    background-color: @kanso_active;
    border-color: @kanso_accent;
    color: @kanso_fg;
}

.kanso-share-arrangement-card {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border;
    border-radius: 12px;
    padding: 8px 10px;
}

.kanso-share-arrangement-label {
    color: @kanso_fg_muted;
}

.kanso-share-card {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border;
    border-radius: 13px;
    padding: 8px;
}

.kanso-share-card.hovered {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
}

.kanso-share-card.selected {
    background-color: @kanso_active;
    border-color: @kanso_accent;
}

.kanso-share-card.selected.hovered {
    background-color: @kanso_accent_hover;
    border-color: @kanso_accent;
}

.kanso-share-card-title {
    color: @kanso_fg;
}

.kanso-share-card-sub {
    color: @kanso_fg_muted;
}

.kanso-share-card-icon-muted {
    color: @kanso_accent;
}

.kanso-share-empty-box {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border;
    border-radius: 12px;
    padding: 28px 20px;
}

.kanso-share-footer-status {
    color: @kanso_fg_muted;
}
"#;

pub fn install_css(paths: &KansoSharePickerPaths) -> LiveStyle {
    let paths = paths.clone();
    LiveStyle::with_frame(
        paths.config_home.join("kanso"),
        STATIC_PICKER_CSS,
        move |_| {
            let win_r = paths.read_window_radius();
            PREVIEW_CORNER_RADIUS.with(|c| c.set((f64::from(win_r) * 0.45).clamp(0.0, 9.0)));
            String::new()
        },
    )
}
