use gtk::gdk::Screen;
use gtk::prelude::{CssProviderExt, ObjectExt};
use gtk::{CssProvider, Settings, StyleContext, STYLE_PROVIDER_PRIORITY_USER};
use kanso_window_menu_core::paths::{read_theme_mode, KansoWindowMenuPaths, ThemeMode};
use std::fs;

const FALLBACK_TOKENS: &str = r#"
@define-color kanso_bg           rgba(22, 22, 22, 0.50);
@define-color kanso_bg_elevated  rgba(32, 32, 32, 0.35);
@define-color kanso_bg_popover   rgba(28, 28, 28, 0.50);
@define-color kanso_bg_bar       rgba(22, 22, 22, 0.50);
@define-color kanso_border       rgba(255, 255, 255, 0.11);
@define-color kanso_border_hi    rgba(255, 255, 255, 0.18);
@define-color kanso_outline      rgba(255, 255, 255, 0.16);
@define-color kanso_top_bevel          rgba(255, 255, 255, 0.36);
@define-color kanso_top_bevel_inactive rgba(255, 255, 255, 0.16);
@define-color kanso_hover        rgba(255, 255, 255, 0.09);
@define-color kanso_active       rgba(167, 139, 250, 0.24);
@define-color kanso_accent       #a78bfa;
@define-color kanso_accent_fg    #141414;
@define-color kanso_fg           #f2f2f2;
@define-color kanso_fg_muted     #a6a6a6;
@define-color kanso_urgent       #f87171;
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

const STATIC_WINDOW_MENU_CSS: &str = r#"
window.kanso-wmenu-window,
window.kanso-wmenu-backdrop {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

.kanso-wmenu-frame {
    background-color: @kanso_bg_popover;
    color: @kanso_fg;
    border: 1px solid @kanso_outline;
    border-radius: 10px;
    padding: 6px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    min-width: 176px;
}

button.kanso-wmenu-item {
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    border-radius: 7px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg;
    min-height: 0px;
    min-width: 0px;
    padding: 6px 10px;
    margin: 1px 0px;
    transition: background-color 110ms ease, border-color 110ms ease, color 110ms ease;
}

button.kanso-wmenu-item:hover,
button.kanso-wmenu-item.kb-selected {
    background-color: @kanso_hover;
    border-color: @kanso_border;
}

button.kanso-wmenu-item:active {
    background-color: alpha(@kanso_fg, 0.14);
    border-color: @kanso_border_hi;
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
    background-color: alpha(@kanso_urgent, 0.22);
    border-color: alpha(@kanso_urgent, 0.48);
    color: @kanso_fg;
}

button.kanso-wmenu-item-danger:active {
    background-color: alpha(@kanso_urgent, 0.32);
    border-color: alpha(@kanso_urgent, 0.62);
    color: @kanso_fg;
}

.kanso-wmenu-item-icon {
    color: @kanso_fg_muted;
    margin-right: 8px;
}

button.kanso-wmenu-item:hover .kanso-wmenu-item-icon,
button.kanso-wmenu-item.kb-selected .kanso-wmenu-item-icon {
    color: @kanso_fg;
}

button.kanso-wmenu-item-danger:hover .kanso-wmenu-item-icon,
button.kanso-wmenu-item-danger.kb-selected .kanso-wmenu-item-icon {
    color: @kanso_urgent;
}

.kanso-wmenu-item-label {
    color: @kanso_fg;
}

separator.kanso-wmenu-sep {
    background-color: @kanso_border;
    min-height: 1px;
    margin: 4px 6px;
}
"#;

fn resolve_tokens_css(paths: &KansoWindowMenuPaths) -> String {
    let tokens_path = paths.tokens_css();
    let Ok(raw) = fs::read_to_string(&tokens_path) else {
        return FALLBACK_TOKENS.to_string();
    };
    let mut out = String::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("@import") {
            let candidate = rest
                .trim()
                .trim_start_matches("url(")
                .trim_end_matches(';')
                .trim_end_matches(')')
                .trim()
                .trim_matches('"')
                .trim_matches('\'');
            let resolved = paths.kanso_dir().join(candidate);
            if let Ok(imported) = fs::read_to_string(&resolved) {
                out.push_str(&imported);
                out.push('\n');
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    if out.contains("@define-color") {
        out
    } else {
        FALLBACK_TOKENS.to_string()
    }
}

fn resolve_typography_css(paths: &KansoWindowMenuPaths) -> String {
    fs::read_to_string(paths.typography_css()).unwrap_or_else(|_| FALLBACK_TYPOGRAPHY.to_string())
}

pub fn sync_gtk_settings(paths: &KansoWindowMenuPaths) {
    let Some(settings) = Settings::default() else {
        return;
    };
    let mode = read_theme_mode(paths);
    let (theme_name, default_icon_theme, prefer_dark) = match mode {
        ThemeMode::Dark => ("adw-gtk3-dark", "Kanso-Papirus-Dark", true),
        ThemeMode::Light => ("adw-gtk3", "Kanso-Papirus-Light", false),
    };
    let mut icon_theme = default_icon_theme.to_string();
    let mut font_name: Option<String> = None;

    if let Ok(ini) = fs::read_to_string(paths.gtk3_dir().join("settings.ini")) {
        for line in ini.lines() {
            let trimmed = line.trim();
            if let Some(val) = trimmed.strip_prefix("gtk-icon-theme-name=") {
                let name = val.trim();
                if !name.is_empty() {
                    icon_theme = name.to_string();
                }
            } else if let Some(val) = trimmed.strip_prefix("gtk-font-name=") {
                let font = val.trim();
                if !font.is_empty() {
                    font_name = Some(font.to_string());
                }
            }
        }
    }

    settings.set_property("gtk-theme-name", theme_name);
    settings.set_property("gtk-icon-theme-name", &icon_theme);
    settings.set_property("gtk-application-prefer-dark-theme", prefer_dark);
    if let Some(font) = font_name {
        settings.set_property("gtk-font-name", font);
    }
}

pub fn build_full_css(paths: &KansoWindowMenuPaths) -> String {
    let mut css = resolve_tokens_css(paths);
    css.push('\n');
    css.push_str(&resolve_typography_css(paths));
    css.push('\n');
    css.push_str(STATIC_WINDOW_MENU_CSS);
    css
}

pub fn create_provider(paths: &KansoWindowMenuPaths) -> CssProvider {
    sync_gtk_settings(paths);
    let provider = CssProvider::new();
    let css = build_full_css(paths);
    let _ = provider.load_from_data(css.as_bytes());
    if let Some(screen) = Screen::default() {
        StyleContext::add_provider_for_screen(&screen, &provider, STYLE_PROVIDER_PRIORITY_USER);
    }
    provider
}

pub fn reload_provider(provider: &CssProvider, paths: &KansoWindowMenuPaths) {
    sync_gtk_settings(paths);
    let css = build_full_css(paths);
    let _ = provider.load_from_data(css.as_bytes());
}
