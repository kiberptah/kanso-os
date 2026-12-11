use gtk::gdk::Screen;
use gtk::prelude::{CssProviderExt, ObjectExt};
use gtk::{CssProvider, Settings, StyleContext, STYLE_PROVIDER_PRIORITY_USER};
use kanso_share_picker_core::paths::KansoSharePickerPaths;
use std::cell::Cell;
use std::fs;

thread_local! {
    static PREVIEW_CORNER_RADIUS: Cell<f64> = const { Cell::new(9.0) };
}

pub fn current_preview_corner_radius() -> f64 {
    PREVIEW_CORNER_RADIUS.with(Cell::get)
}

const FALLBACK_TOKENS: &str = r#"
@define-color kanso_bg                 rgba(22, 22, 22, 0.50);
@define-color kanso_bg_elevated        rgba(32, 32, 32, 0.35);
@define-color kanso_bg_popover         rgba(28, 28, 28, 0.50);
@define-color kanso_border             rgba(255, 255, 255, 0.11);
@define-color kanso_border_hi          rgba(255, 255, 255, 0.18);
@define-color kanso_outline            rgba(0, 0, 0, 0.00);
@define-color kanso_shell_outline      rgba(255, 255, 255, 0.11);
@define-color kanso_top_bevel          rgba(255, 255, 255, 0.15);
@define-color kanso_top_bevel_inactive rgba(255, 255, 255, 0.07);
@define-color kanso_hover              rgba(255, 255, 255, 0.09);
@define-color kanso_active             rgba(231, 154, 212, 0.24);
@define-color kanso_accent             #e79ad4;
@define-color kanso_accent_fg          #141414;
@define-color kanso_fg                 #f2f2f2;
@define-color kanso_fg_muted           #a6a6a6;
@define-color kanso_urgent             #f87171;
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
    background-color: rgba(248, 113, 113, 0.28);
    color: @kanso_fg;
}

button.kanso-share-close-btn:active {
    background-color: rgba(248, 113, 113, 0.45);
    color: #ffffff;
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

entry.kanso-share-search {
    background-color: @kanso_bg_elevated;
    background-image: none;
    color: @kanso_fg;
    border: 1px solid @kanso_border_hi;
    border-radius: 10px;
    padding: 7px 11px;
    box-shadow: none;
}

entry.kanso-share-search:focus {
    border-color: @kanso_accent;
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
    background-color: alpha(@kanso_fg, 0.06);
    border-color: alpha(@kanso_fg, 0.16);
}

.kanso-share-card.selected {
    background-color: @kanso_active;
    border-color: @kanso_accent;
}

.kanso-share-card.selected.hovered {
    background-color: alpha(@kanso_accent, 0.28);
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

button.kanso-share-secondary {
    background-color: @kanso_bg_elevated;
    background-image: none;
    color: @kanso_fg;
    border: 1px solid @kanso_border_hi;
    border-radius: 8px;
    padding: 7px 14px;
    font-weight: 600;
    box-shadow: none;
}

button.kanso-share-secondary:hover {
    background-color: @kanso_hover;
}

button.kanso-share-primary {
    background-color: @kanso_accent;
    background-image: none;
    color: @kanso_accent_fg;
    border: 1px solid @kanso_accent;
    border-radius: 8px;
    padding: 7px 18px;
    font-weight: 600;
    box-shadow: none;
}

button.kanso-share-primary:hover {
    background-color: shade(@kanso_accent, 1.08);
    border-color: shade(@kanso_accent, 1.08);
}

button.kanso-share-primary:active {
    background-color: shade(@kanso_accent, 0.92);
    border-color: shade(@kanso_accent, 0.92);
}

button.kanso-share-primary:disabled {
    opacity: 0.45;
}
"#;

pub fn install_css(paths: &KansoSharePickerPaths) -> CssProvider {
    let provider = CssProvider::new();
    reload_css(&provider, paths);
    if let Some(screen) = Screen::default() {
        StyleContext::add_provider_for_screen(&screen, &provider, STYLE_PROVIDER_PRIORITY_USER + 1);
    }
    provider
}

pub fn reload_css(provider: &CssProvider, paths: &KansoSharePickerPaths) {
    sync_gtk_settings(paths);

    let win_r = paths.read_window_radius();
    let preview_r = (f64::from(win_r) * 0.45).clamp(0.0, 9.0);
    PREVIEW_CORNER_RADIUS.with(|c| c.set(preview_r));

    let token_defs = fs::read_to_string(paths.active_tokens_css())
        .or_else(|_| fs::read_to_string(paths.tokens_css()))
        .or_else(|_| fs::read_to_string("/etc/skel/.config/kanso/tokens-dark.css"))
        .unwrap_or_else(|_| FALLBACK_TOKENS.to_string());
    let typography_defs = fs::read_to_string(paths.typography_css())
        .or_else(|_| fs::read_to_string("/etc/skel/.config/kanso/typography.css"))
        .unwrap_or_else(|_| FALLBACK_TYPOGRAPHY.to_string());
    let geometry_defs = fs::read_to_string(paths.geometry_css())
        .ok()
        .filter(|raw| !raw.trim().is_empty())
        .or_else(|| {
            fs::read_to_string("/etc/skel/.config/kanso/geometry.css")
                .ok()
                .filter(|raw| !raw.trim().is_empty())
        })
        .unwrap_or_default();

    let css = format!("{token_defs}\n{typography_defs}\n{STATIC_PICKER_CSS}\n{geometry_defs}");
    let _ = provider.load_from_data(css.as_bytes());
}

fn sync_gtk_settings(paths: &KansoSharePickerPaths) {
    let Some(settings) = Settings::default() else {
        return;
    };
    let Ok(raw) = fs::read_to_string(paths.gtk3_settings_ini()) else {
        return;
    };
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            match key {
                "gtk-theme-name" | "gtk-icon-theme-name" | "gtk-font-name" => {
                    if !val.is_empty() {
                        settings.set_property(key, val);
                    }
                }
                "gtk-application-prefer-dark-theme" => {
                    let prefer_dark = val == "1" || val.eq_ignore_ascii_case("true");
                    settings.set_property(key, prefer_dark);
                }
                _ => {}
            }
        }
    }
}
