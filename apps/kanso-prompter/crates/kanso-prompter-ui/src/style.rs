use gtk::gdk::Screen;
use gtk::prelude::{CssProviderExt, ObjectExt};
use gtk::{CssProvider, Settings, StyleContext, STYLE_PROVIDER_PRIORITY_USER};
use kanso_prompter_core::paths::KansoPrompterPaths;
use std::fs;

const FALLBACK_TOKENS: &str = r#"
@define-color kanso_bg           rgba(22, 22, 22, 0.70);
@define-color kanso_bg_elevated  rgba(32, 32, 32, 0.20);
@define-color kanso_bg_popover   rgba(28, 28, 28, 0.80);
@define-color kanso_border       rgba(255, 255, 255, 0.11);
@define-color kanso_border_hi    rgba(255, 255, 255, 0.18);
@define-color kanso_hover        rgba(255, 255, 255, 0.09);
@define-color kanso_active       rgba(53, 132, 228, 0.24);
@define-color kanso_accent       #3584e4;
@define-color kanso_accent_fg    #ffffff;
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
    opacity: 0.35;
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

const STATIC_PROMPTER_CSS: &str = r#"
window.kanso-prompter-window,
window.kanso-prompter-window.background {
    background-color: @kanso_bg;
    color: @kanso_fg;
}

.kanso-prompter-root {
    background-color: transparent;
}

.kanso-prompter-icon-badge {
    background-color: @kanso_active;
    border: 1px solid @kanso_border;
    border-radius: 12px;
    padding: 10px;
}

.kanso-prompter-icon {
    color: @kanso_accent;
}

.kanso-prompter-message {
    color: @kanso_fg;
}

.kanso-prompter-description {
    color: @kanso_fg_muted;
}

.kanso-prompter-field-label {
    color: @kanso_fg;
}

entry.kanso-prompter-entry {
    background-color: @kanso_bg_elevated;
    background-image: none;
    color: @kanso_fg;
    caret-color: @kanso_fg;
    border: 1px solid @kanso_border_hi;
    border-radius: 8px;
    padding: 8px 10px;
    min-height: 22px;
    box-shadow: none;
}

entry.kanso-prompter-entry:focus {
    border-color: @kanso_accent;
    box-shadow: none;
}

entry.kanso-prompter-entry image {
    color: @kanso_fg_muted;
}

.kanso-prompter-warning-box {
    background-color: rgba(248, 113, 113, 0.12);
    border: 1px solid rgba(248, 113, 113, 0.42);
    border-radius: 8px;
    padding: 8px 10px;
}

.kanso-prompter-warning-icon,
.kanso-prompter-warning-label {
    color: @kanso_urgent;
}

.kanso-prompter-hint {
    color: @kanso_fg_muted;
}

.kanso-prompter-mismatch {
    font-weight: 600;
    color: @kanso_urgent;
}

levelbar.kanso-prompter-strength trough {
    min-height: 5px;
    border-radius: 99px;
    background-color: @kanso_border;
    border: none;
    padding: 0;
}

levelbar.kanso-prompter-strength block.filled {
    border-radius: 99px;
    background-color: @kanso_accent;
    border: none;
}

levelbar.kanso-prompter-strength block.filled.low {
    background-color: @kanso_urgent;
}

button.kanso-prompter-cancel {
    background-color: @kanso_bg_elevated;
    background-image: none;
    color: @kanso_fg;
    border: 1px solid @kanso_border_hi;
    border-radius: 8px;
    padding: 7px 16px;
    font-weight: 600;
    box-shadow: none;
}

button.kanso-prompter-cancel:hover {
    background-color: @kanso_hover;
}

button.kanso-prompter-confirm {
    background-color: @kanso_accent;
    background-image: none;
    color: @kanso_accent_fg;
    border: 1px solid @kanso_accent;
    border-radius: 8px;
    padding: 7px 18px;
    font-weight: 600;
    box-shadow: none;
}

button.kanso-prompter-confirm:disabled {
    opacity: 0.45;
}
"#;

pub fn install_css(paths: &KansoPrompterPaths) -> CssProvider {
    let provider = CssProvider::new();
    reload_css(&provider, paths);
    if let Some(screen) = Screen::default() {
        StyleContext::add_provider_for_screen(&screen, &provider, STYLE_PROVIDER_PRIORITY_USER + 1);
    }
    provider
}

pub fn reload_css(provider: &CssProvider, paths: &KansoPrompterPaths) {
    sync_gtk_settings(paths);

    let token_defs = fs::read_to_string(paths.active_tokens_css())
        .or_else(|_| fs::read_to_string(paths.tokens_css()))
        .or_else(|_| fs::read_to_string("/etc/skel/.config/kanso/tokens-dark.css"))
        .unwrap_or_else(|_| FALLBACK_TOKENS.to_string());
    let typography_defs = fs::read_to_string(paths.typography_css())
        .or_else(|_| fs::read_to_string("/etc/skel/.config/kanso/typography.css"))
        .unwrap_or_else(|_| FALLBACK_TYPOGRAPHY.to_string());

    let css = format!("{token_defs}\n{typography_defs}\n{STATIC_PROMPTER_CSS}");
    let _ = provider.load_from_data(css.as_bytes());
}

fn sync_gtk_settings(paths: &KansoPrompterPaths) {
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
