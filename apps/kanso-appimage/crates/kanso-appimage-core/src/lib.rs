//! Pure headless AppImage inspection, desktop integration, uninstall, and orphan
//! cleanup engine for Kanso OS (`kanso-appimage`).
//!
//! Zero GTK / Wayland / X11 dependencies so every business-logic path is verifiable
//! via `cargo test` and headless CLI modes (`check`, `--dry-run`, `inspect`, `list`).

pub mod desktop;
pub mod format;
pub mod inspect;
pub mod manager;
pub mod paths;
