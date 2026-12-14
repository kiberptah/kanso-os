//! Shared GTK3 application setup. Keep one LiveStyle per screen and bind each
//! interactive window. Studio independently previews both modes in one process.
use gtk::{
    gdk, gio, glib, prelude::*, CssProvider, Settings, StyleContext, STYLE_PROVIDER_PRIORITY_USER,
};
use std::cell::{Cell, RefCell};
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
    let gesture = crate::focus::configure_focus(window);
    window.connect_destroy(move |_| gesture.reset());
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
    ini: PathBuf,
    app: &'static str,
    frame: RefCell<Frame>,
    active: RefCell<Option<(CssProvider, String)>>,
    pending: Cell<bool>,
}

impl Style {
    fn reload(&self) {
        let theme = Theme::load(&self.dir);
        let css = theme.stylesheet(self.app, &(self.frame.borrow())(&theme.tokens));
        if self
            .active
            .borrow()
            .as_ref()
            .is_some_and(|(_, prev)| *prev == css)
        {
            sync_settings(&self.ini, theme.dark);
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
        sync_settings(&self.ini, theme.dark);
        if let Some(screen) = gdk::Screen::default() {
            StyleContext::add_provider_for_screen(&screen, &next, STYLE_PROVIDER_PRIORITY_USER + 1);
            if let Some((old, _)) = self.active.replace(Some((next, css))) {
                StyleContext::remove_provider_for_screen(&screen, &old);
            }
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
    monitors: Vec<gio::FileMonitor>,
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
        let ini = dir.with_file_name("gtk-3.0").join("settings.ini");
        let style = Rc::new(Style {
            dir,
            ini,
            app,
            frame: RefCell::new(Box::new(frame)),
            active: RefCell::new(None),
            pending: Cell::new(false),
        });
        let mut monitors = Vec::new();
        for path in [&style.dir, style.ini.parent().unwrap()] {
            let monitor = match gio::File::for_path(path)
                .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            {
                Ok(monitor) => monitor,
                Err(err) => {
                    eprintln!("kanso-ui: cannot monitor {}: {err}", path.display());
                    continue;
                }
            };
            let weak = Rc::downgrade(&style);
            monitor.connect_changed(move |_, file, other, _| {
                let relevant = |f: &gio::File| {
                    let name = f.basename();
                    matches!(
                        name.as_deref().and_then(Path::to_str),
                        Some(
                            "tokens-dark.css"
                                | "tokens-light.css"
                                | "tokens.css"
                                | "theme-state"
                                | "typography.css"
                                | "extruded.css"
                                | "geometry.css"
                                | "settings.ini"
                                | "appearance.ini"
                        )
                    )
                };
                if relevant(file) || other.is_some_and(relevant) {
                    if let Some(style) = weak.upgrade() {
                        style.queue_reload();
                    }
                }
            });
            monitors.push(monitor);
        }
        style.reload();
        Self { style, monitors }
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
        for monitor in &self.monitors {
            monitor.cancel();
        }
        if let (Some(screen), Some((provider, _))) =
            (gdk::Screen::default(), self.style.active.take())
        {
            StyleContext::remove_provider_for_screen(&screen, &provider);
        }
    }
}
