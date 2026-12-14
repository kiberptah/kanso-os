use kanso_flatpak_core::paths::KansoFlatpakPaths;
use kanso_flatpak_core::wayfire_pivot::PixdecorChromeMetrics;
use kanso_ui::foundation::LiveStyle;

const STATIC_FLATPAK_CSS: &str = r#"
.kanso-flatpak-root,
scrolledwindow.kanso-flatpak-scroller,
scrolledwindow.kanso-flatpak-scroller > viewport {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

.kanso-flatpak-verified-badge {
    background-color: @kanso_active;
    border: 1px solid @kanso_border_hi;
    border-radius: 999px;
    padding: 2px 8px;
    color: @kanso_fg;
}

.kanso-flatpak-verified-icon {
    color: @kanso_accent;
}

.kanso-flatpak-sandbox-row {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 8px 12px;
}

.kanso-flatpak-sandbox-high {
    background-color: @kanso_urgent_subtle;
    border: 1px solid @kanso_urgent_edge;
    border-radius: 10px;
    padding: 8px 12px;
}

.kanso-flatpak-sandbox-safe-icon {
    color: @kanso_accent;
}

.kanso-flatpak-sandbox-notice-icon {
    color: @kanso_fg_muted;
}

.kanso-flatpak-sandbox-high-icon {
    color: @kanso_urgent;
}

textview.kanso-flatpak-log,
textview.kanso-flatpak-log text {
    background-color: @kanso_bg_elevated;
    color: @kanso_fg_muted;
}
"#;

/// Builds dynamic CSS matching Kanso's live `[pixdecor]` CSD shadow pad, header height,
/// curved rounded corners, and flush top-right Minimize & Close buttons.
fn build_pixdecor_chrome_css(chrome: PixdecorChromeMetrics) -> String {
    let shadow_pad = chrome.csd_shadow_pad();
    let r = chrome.rounded_corner_radius;
    let header_h = chrome.title_height;
    let top_inset = chrome.button_top_inset();
    let side_inset = chrome.side_inset();
    let btn_h = (header_h - top_inset).max(24);
    let min_w = chrome.effective_button_width();
    let extra = chrome.corner_extra();
    let close_w = (min_w + extra - side_inset).max(min_w);
    let close_r = chrome.inner_corner_radius().floor().max(0.0) as i32;

    format!(
        r#"
window.kanso-flatpak-window.csd decoration {{
    margin: {shadow_pad}px;
    border: none;
    border-radius: {r}px;
    box-shadow: none;
    background-color: transparent;
}}

window.kanso-flatpak-window.csd > .titlebar,
window.kanso-flatpak-window.csd:backdrop > .titlebar,
window.kanso-flatpak-window.csd > headerbar.kanso-flatpak-titlebar,
window.kanso-flatpak-window.csd > headerbar.kanso-flatpak-titlebar:backdrop,
window.kanso-flatpak-window.csd:backdrop > headerbar.kanso-flatpak-titlebar {{
    min-height: {header_h}px;
    padding: 0;
    margin: 0;
    border: none;
    border-radius: {r}px {r}px 0 0;
    background-color: transparent;
    background-image: none;
    box-shadow: none;
}}

window.kanso-flatpak-window.csd > headerbar.kanso-flatpak-titlebar > box,
window.kanso-flatpak-window.csd > headerbar.kanso-flatpak-titlebar box.kanso-win-btn-box {{
    padding: 0;
    margin: 0;
}}

.kanso-win-title {{
    color: @kanso_fg;
    margin-top: {top_inset}px;
}}

.kanso-win-title:backdrop {{
    color: @kanso_fg_muted;
}}

button.kanso-win-btn {{
    min-height: {btn_h}px;
    margin: {top_inset}px 0 0 0;
    padding: 0;
    border: none;
    border-radius: 0;
    background-color: transparent;
    background-image: none;
    box-shadow: none;
    color: @kanso_fg;
    transition: background-color 150ms ease, color 150ms ease;
}}

button.kanso-win-btn:backdrop {{
    color: @kanso_fg_muted;
}}

button.kanso-win-btn.kanso-win-min {{
    min-width: {min_w}px;
}}

button.kanso-win-btn.kanso-win-min:hover {{
    background-color: @kanso_hover;
    color: @kanso_fg;
}}

button.kanso-win-btn.kanso-win-min:active {{
    background-color: @kanso_pressed;
    color: @kanso_fg;
}}

button.kanso-win-btn.kanso-win-close {{
    min-width: {close_w}px;
    margin-right: {side_inset}px;
    padding-right: {extra}px;
    border-radius: 0 {close_r}px 0 0;
}}

button.kanso-win-btn.kanso-win-close:hover {{
    background-color: @kanso_close_hover;
    color: @kanso_close_fg;
}}

button.kanso-win-btn.kanso-win-close:active {{
    background-color: @kanso_close_pressed;
    color: @kanso_close_fg;
}}
"#
    )
}

pub fn install_css(paths: &KansoFlatpakPaths, chrome: PixdecorChromeMetrics) -> LiveStyle {
    LiveStyle::with_frame(paths.kanso_dir(), STATIC_FLATPAK_CSS, move |_| {
        build_pixdecor_chrome_css(chrome)
    })
}
