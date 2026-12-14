//! Shared GTK3 application setup. Keep one LiveStyle per screen and bind each
//! interactive window. Studio independently previews both modes in one process.
use gtk::{
    gdk, gio, glib, prelude::*, CssProvider, Settings, StyleContext, STYLE_PROVIDER_PRIORITY_USER,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

pub const FALLBACK_TYPOGRAPHY: &str =
    include_str!("../../../configs/skel/.config/kanso/typography.css");
pub const FALLBACK_EXTRUDED: &str =
    include_str!("../../../configs/skel/.config/kanso/extruded.css");

pub fn bind_window(window: &impl IsA<gtk::Window>) {
    let window: &gtk::Window = window.upcast_ref();
    let context = window.style_context();
    if context.has_class("ku-focus-bound") {
        return;
    }
    context.add_class("ku-focus-bound");
    let gesture = crate::focus::configure_focus(window);
    window.connect_destroy(move |_| gesture.reset());
}

/// Call before initializing GTK or reading a profile in an application test.
/// The isolated session helper creates both variables before starting D-Bus.
#[track_caller]
pub fn assert_isolated_session() {
    let isolated = std::env::var_os("KANSO_ISOLATED_SESSION")
        .filter(|value| !value.is_empty())
        .expect("run make test-ui-apps or make test-ui-visuals");
    assert_eq!(
        Some(isolated),
        std::env::var_os("XDG_RUNTIME_DIR"),
        "GTK tests require the private runtime directory"
    );
}

/// Default entry point for a single-window app. GTK must already be initialized.
pub fn initialize(window: &impl IsA<gtk::Window>, app_css: &'static str) -> LiveStyle {
    bind_window(window);
    LiveStyle::install(glib::user_config_dir().join("kanso"), app_css)
}

fn read(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .filter(|s| !s.trim().is_empty())
}

/// The installed palette provides new roles even on an older user profile.
pub struct Theme {
    pub dark: bool,
    pub tokens: String,
    pub typography: String,
    pub extruded: String,
    pub geometry: String,
}

impl Theme {
    pub fn load(dir: &Path) -> Self {
        let pointer = read(dir.join("tokens.css")).unwrap_or_default();
        let dark = match read(dir.join("theme-state")) {
            Some(mode) if mode.trim().eq_ignore_ascii_case("light") => false,
            Some(mode) if mode.trim().eq_ignore_ascii_case("dark") => true,
            _ => !pointer.contains("tokens-light.css"),
        };
        let base = Path::new("/etc/skel/.config/kanso");
        Self::from_dirs(base, dir, dark, &pointer)
    }

    pub fn from_dirs(base: &Path, dir: &Path, dark: bool, pointer: &str) -> Self {
        let palette = if dark {
            "tokens-dark.css"
        } else {
            "tokens-light.css"
        };
        let installed = read(base.join(palette)).unwrap_or_else(|| {
            if dark {
                include_str!("../../../configs/skel/.config/kanso/tokens-dark.css")
            } else {
                include_str!("../../../configs/skel/.config/kanso/tokens-light.css")
            }
            .to_owned()
        });
        let user = read(dir.join(palette)).unwrap_or_else(|| {
            // Older profiles stored the definitions directly in tokens.css.
            if pointer.contains("@import") {
                String::new()
            } else {
                pointer.to_owned()
            }
        });
        let layer = |name: &str, fallback: &str| {
            read(dir.join(name))
                .or_else(|| read(base.join(name)))
                .unwrap_or_else(|| fallback.to_owned())
        };
        Self {
            dark,
            tokens: format!("{installed}\n{user}"),
            typography: layer("typography.css", FALLBACK_TYPOGRAPHY),
            extruded: layer("extruded.css", FALLBACK_EXTRUDED),
            geometry: layer(
                "geometry.css",
                include_str!("../../../configs/skel/.config/kanso/geometry.css"),
            ),
        }
    }

    pub fn stylesheet(&self, app: &str, frame: &str) -> String {
        [
            &self.tokens,
            &self.typography,
            &self.extruded,
            crate::stylesheet(self.dark),
            app,
            &self.geometry,
            frame,
        ]
        .join("\n")
    }
}

// GTK caches icon and text layouts. Avoid invalidating them on unrelated edits.
fn sync_settings(ini: &Path, dark: bool) {
    let Some(settings) = Settings::default() else {
        return;
    };
    let raw = read(ini).unwrap_or_default();
    let mut theme = if dark { "adw-gtk3-dark" } else { "adw-gtk3" };
    let mut icons = if dark { "Kanso-Dark" } else { "Kanso-Light" };
    let mut font = None;
    let mut prefer_dark = dark;
    for line in raw.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "gtk-theme-name" => theme = value,
            "gtk-icon-theme-name" => icons = value,
            "gtk-font-name" => font = Some(value),
            "gtk-application-prefer-dark-theme" => {
                prefer_dark = value == "1" || value.eq_ignore_ascii_case("true")
            }
            _ => {}
        }
    }
    for (key, value) in [
        ("gtk-theme-name", Some(theme)),
        ("gtk-icon-theme-name", Some(icons)),
        ("gtk-font-name", font),
    ] {
        if let Some(value) = value {
            if settings.property::<Option<String>>(key).as_deref() != Some(value) {
                settings.set_property(key, value);
            }
        }
    }
    if settings.is_gtk_application_prefer_dark_theme() != prefer_dark {
        settings.set_gtk_application_prefer_dark_theme(prefer_dark);
    }
}

type Frame = Box<dyn Fn(&str) -> String>;

struct Style {
    dir: PathBuf,
    gtk_dir: PathBuf,
    monitors: RefCell<HashMap<PathBuf, gio::FileMonitor>>,
    app: &'static str,
    frame: RefCell<Frame>,
    active: RefCell<Option<(CssProvider, String)>>,
    pending: Cell<bool>,
}

impl Style {
    fn reload(self: &Rc<Self>) {
        self.watch_directories();
        let ini = self.gtk_dir.join("settings.ini");
        let theme = Theme::load(&self.dir);
        let css = theme.stylesheet(self.app, &(self.frame.borrow())(&theme.tokens));
        if self
            .active
            .borrow()
            .as_ref()
            .is_some_and(|(_, prev)| *prev == css)
        {
            sync_settings(&ini, theme.dark);
            return;
        }
        // GtkCssProvider clears itself even on parse errors. Only replace the
        // working provider after the entire new cascade parses successfully.
        let next = CssProvider::new();
        if let Err(e) = next.load_from_data(css.as_bytes()) {
            eprintln!(
                "kanso-ui: could not load styles from {}: {e}",
                self.dir.display()
            );
            return;
        }
        sync_settings(&ini, theme.dark);
        if let Some(screen) = gdk::Screen::default() {
            StyleContext::add_provider_for_screen(&screen, &next, STYLE_PROVIDER_PRIORITY_USER + 1);
            if let Some((old, _)) = self.active.replace(Some((next, css))) {
                StyleContext::remove_provider_for_screen(&screen, &old);
            }
        }
    }

    // A fresh profile can lack the entire config tree. Watch the closest
    // existing ancestor until the directories appear, without creating them.
    fn watch_directories(self: &Rc<Self>) {
        let mut monitors = self.monitors.borrow_mut();
        let parent = self.dir.ancestors().skip(1).find(|p| p.is_dir());
        let paths = [
            Some(self.dir.as_path()),
            Some(self.gtk_dir.as_path()),
            parent,
        ];
        monitors.retain(|path, monitor| {
            let keep =
                paths.contains(&Some(path.as_path())) && path.is_dir() && !monitor.is_cancelled();
            if !keep {
                monitor.cancel();
            }
            keep
        });
        for path in paths.into_iter().flatten() {
            if monitors.contains_key(path) || !path.is_dir() {
                continue;
            }
            let monitor = match gio::File::for_path(path)
                .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            {
                Ok(monitor) => monitor,
                Err(err) => {
                    eprintln!("kanso-ui: cannot monitor {}: {err}", path.display());
                    continue;
                }
            };
            let weak = Rc::downgrade(self);
            monitor.connect_changed(move |_, file, other, _| {
                let Some(style) = weak.upgrade() else { return };
                for path in [Some(file), other]
                    .into_iter()
                    .flatten()
                    .filter_map(|f| f.path())
                {
                    if style.dir.starts_with(&path) || style.gtk_dir.starts_with(&path) {
                        // A replacement may have the old name and a new inode.
                        if let Some(old) = style.monitors.borrow_mut().remove(&path) {
                            old.cancel();
                        }
                        style.queue_reload();
                    } else if (path.parent() == Some(&style.dir)
                        && matches!(
                            path.file_name().and_then(|name| name.to_str()),
                            Some(
                                "tokens-dark.css"
                                    | "tokens-light.css"
                                    | "tokens.css"
                                    | "theme-state"
                                    | "typography.css"
                                    | "extruded.css"
                                    | "geometry.css"
                                    | "appearance.ini"
                            )
                        ))
                        || path == style.gtk_dir.join("settings.ini")
                    {
                        style.queue_reload();
                    }
                }
            });
            monitors.insert(path.to_owned(), monitor);
        }
    }

    fn queue_reload(self: &Rc<Self>) {
        if self.pending.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(80), move || {
            if let Some(style) = weak.upgrade() {
                style.pending.set(false);
                style.reload();
            }
        });
    }
}

/// Keep this handle alive for as long as the application uses the theme.
/// Directory watches survive the atomic file replacements made by Settings.
#[must_use]
pub struct LiveStyle {
    style: Rc<Style>,
}

impl LiveStyle {
    pub fn install(dir: PathBuf, app: &'static str) -> Self {
        Self::with_frame(dir, app, |_| String::new())
    }

    pub fn with_frame(
        dir: PathBuf,
        app: &'static str,
        frame: impl Fn(&str) -> String + 'static,
    ) -> Self {
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        let style = Rc::new(Style {
            gtk_dir: dir.with_file_name("gtk-3.0"),
            dir,
            monitors: RefCell::default(),
            app,
            frame: RefCell::new(Box::new(frame)),
            active: RefCell::new(None),
            pending: Cell::new(false),
        });
        style.reload();
        Self { style }
    }

    pub fn reload(&self) {
        self.style.reload();
    }

    pub fn update_frame(&self, frame: impl Fn(&str) -> String + 'static) {
        *self.style.frame.borrow_mut() = Box::new(frame);
        self.reload();
    }
}

impl Drop for LiveStyle {
    fn drop(&mut self) {
        for monitor in self.style.monitors.borrow().values() {
            monitor.cancel();
        }
        if let (Some(screen), Some((provider, _))) =
            (gdk::Screen::default(), self.style.active.take())
        {
            StyleContext::remove_provider_for_screen(&screen, &provider);
        }
    }
}
