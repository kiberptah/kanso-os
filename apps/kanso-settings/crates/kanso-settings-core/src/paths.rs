use std::env;
use std::path::{Path, PathBuf};

/// All user and system paths managed or inspected by `kanso-settings`.
///
/// Injectable `home` and `sys_root` make every read/write operation 100% unit-testable
/// in isolated temporary directories with zero host side effects.
#[derive(Debug, Clone)]
pub struct KansoPaths {
    pub home: PathBuf,
    pub sys_root: PathBuf,
}

impl KansoPaths {
    pub fn from_env() -> Self {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        Self {
            home,
            sys_root: PathBuf::from("/"),
        }
    }

    pub fn new(home: impl AsRef<Path>, sys_root: impl AsRef<Path>) -> Self {
        Self {
            home: home.as_ref().to_path_buf(),
            sys_root: sys_root.as_ref().to_path_buf(),
        }
    }

    /// Returns true only when operating on the active user's live `$HOME`.
    /// Prevents unit tests and `--home <tmp>` invocations from mutating live session daemons.
    pub fn is_live_home(&self) -> bool {
        env::var_os("HOME")
            .map(PathBuf::from)
            .is_some_and(|live| live == self.home)
    }

    pub fn config_dir(&self) -> PathBuf {
        self.home.join(".config")
    }

    pub fn wayfire_ini(&self) -> PathBuf {
        self.config_dir().join("wayfire.ini")
    }

    pub fn kanso_dir(&self) -> PathBuf {
        self.config_dir().join("kanso")
    }

    pub fn theme_state(&self) -> PathBuf {
        self.kanso_dir().join("theme-state")
    }

    pub fn appearance_ini(&self) -> PathBuf {
        self.kanso_dir().join("appearance.ini")
    }

    pub fn geometry_css(&self) -> PathBuf {
        self.kanso_dir().join("geometry.css")
    }

    pub fn displays_ini(&self) -> PathBuf {
        self.kanso_dir().join("displays.ini")
    }

    pub fn fonts_ini(&self) -> PathBuf {
        self.kanso_dir().join("fonts.ini")
    }

    pub fn language_ini(&self) -> PathBuf {
        self.kanso_dir().join("language.ini")
    }

    pub fn sound_ini(&self) -> PathBuf {
        self.kanso_dir().join("sound.ini")
    }

    pub fn storage_ini(&self) -> PathBuf {
        self.kanso_dir().join("storage.ini")
    }

    pub fn notifications_json(&self) -> PathBuf {
        self.kanso_dir().join("notifications.json")
    }

    /// Shared with daemons that honor XDG_CONFIG_HOME. Keep --home isolated.
    pub fn xdg_config_dir(&self) -> PathBuf {
        if self.is_live_home() {
            if let Some(dir) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
                return PathBuf::from(dir);
            }
        }
        self.config_dir()
    }

    pub fn xdg_kanso_dir(&self) -> PathBuf {
        self.xdg_config_dir().join("kanso")
    }

    pub fn audio_routing_json(&self) -> PathBuf {
        self.xdg_kanso_dir().join("audio-routing.json")
    }

    pub fn input_ini(&self) -> PathBuf {
        self.kanso_dir().join("input.ini")
    }

    /// Standard native Chromium / Chrome / Brave / Electron flags files under `~/.config/`.
    pub fn chromium_native_flags_files(&self) -> Vec<PathBuf> {
        [
            "chrome-flags.conf",
            "chromium-flags.conf",
            "brave-flags.conf",
            "electron-flags.conf",
            "code-flags.conf",
        ]
        .into_iter()
        .map(|name| self.config_dir().join(name))
        .collect()
    }

    pub fn flatpak_app_root(&self, app_id: &str) -> PathBuf {
        self.home.join(".var").join("app").join(app_id)
    }

    /// Returns true if a Flatpak app is installed (system or user) or has an existing `~/.var/app/<id>` directory.
    pub fn is_flatpak_app_present(&self, app_id: &str) -> bool {
        self.flatpak_app_root(app_id).is_dir()
            || self
                .sys_root
                .join("var")
                .join("lib")
                .join("flatpak")
                .join("app")
                .join(app_id)
                .is_dir()
            || self
                .home
                .join(".local")
                .join("share")
                .join("flatpak")
                .join("app")
                .join(app_id)
                .is_dir()
    }

    /// Discovers existing native and Flatpak Firefox profile directories across both
    /// XDG (`~/.config/mozilla/firefox`, Firefox 147+) and legacy (`~/.mozilla/firefox`) roots.
    pub fn firefox_profile_dirs(&self) -> Vec<PathBuf> {
        let mut profiles = Vec::new();
        let roots = [
            self.config_dir().join("mozilla").join("firefox"),
            self.home.join(".mozilla").join("firefox"),
            self.flatpak_app_root("org.mozilla.firefox")
                .join("config")
                .join("mozilla")
                .join("firefox"),
            self.flatpak_app_root("org.mozilla.firefox")
                .join(".mozilla")
                .join("firefox"),
        ];
        for root in roots {
            let Ok(entries) = std::fs::read_dir(&root) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                if path.join("prefs.js").is_file()
                    || path.join("times.json").is_file()
                    || path.join("user.js").is_file()
                {
                    profiles.push(path);
                }
            }
        }
        profiles.sort();
        profiles.dedup();
        profiles
    }

    pub fn user_locale_conf(&self) -> PathBuf {
        self.config_dir().join("locale.conf")
    }

    pub fn freetype_env_conf(&self) -> PathBuf {
        self.config_dir()
            .join("environment.d")
            .join("60-kanso-fonts.conf")
    }

    pub fn locale_env_conf(&self) -> PathBuf {
        self.config_dir()
            .join("environment.d")
            .join("65-kanso-locale.conf")
    }

    pub fn system_locale_conf(&self) -> PathBuf {
        self.sys_root.join("etc").join("locale.conf")
    }

    pub fn system_locale_gen(&self) -> PathBuf {
        self.sys_root.join("etc").join("locale.gen")
    }

    pub fn system_fstab(&self) -> PathBuf {
        self.sys_root.join("etc").join("fstab")
    }

    pub fn i18n_supported(&self) -> PathBuf {
        self.sys_root
            .join("usr")
            .join("share")
            .join("i18n")
            .join("SUPPORTED")
    }

    pub fn i18n_locales_dir(&self) -> PathBuf {
        self.sys_root
            .join("usr")
            .join("share")
            .join("i18n")
            .join("locales")
    }

    pub fn xkb_evdev_xml(&self) -> PathBuf {
        self.sys_root
            .join("usr")
            .join("share")
            .join("X11")
            .join("xkb")
            .join("rules")
            .join("evdev.xml")
    }

    pub fn xkb_evdev_lst(&self) -> PathBuf {
        self.sys_root
            .join("usr")
            .join("share")
            .join("X11")
            .join("xkb")
            .join("rules")
            .join("evdev.lst")
    }

    pub fn kanshi_config(&self) -> PathBuf {
        self.config_dir().join("kanshi").join("config")
    }

    pub fn tokens_css(&self) -> PathBuf {
        self.kanso_dir().join("tokens.css")
    }

    pub fn tokens_dark_css(&self) -> PathBuf {
        self.kanso_dir().join("tokens-dark.css")
    }

    pub fn tokens_light_css(&self) -> PathBuf {
        self.kanso_dir().join("tokens-light.css")
    }

    pub fn typography_css(&self) -> PathBuf {
        self.kanso_dir().join("typography.css")
    }

    pub fn skel_typography_css(&self) -> PathBuf {
        self.sys_root.join("etc/skel/.config/kanso/typography.css")
    }

    pub fn gtk3_settings_ini(&self) -> PathBuf {
        self.config_dir().join("gtk-3.0").join("settings.ini")
    }

    pub fn gtk4_settings_ini(&self) -> PathBuf {
        self.config_dir().join("gtk-4.0").join("settings.ini")
    }

    pub fn user_themes_dir(&self) -> PathBuf {
        self.home.join(".local").join("share").join("themes")
    }

    pub fn user_icons_dir(&self) -> PathBuf {
        self.home.join(".local").join("share").join("icons")
    }

    pub fn papirus_icons_dir(&self) -> PathBuf {
        self.sys_root
            .join("usr")
            .join("share")
            .join("icons")
            .join("Papirus")
    }

    pub fn qt5ct_conf(&self) -> PathBuf {
        self.config_dir().join("qt5ct").join("qt5ct.conf")
    }

    pub fn qt6ct_conf(&self) -> PathBuf {
        self.config_dir().join("qt6ct").join("qt6ct.conf")
    }

    pub fn kvantum_conf(&self) -> PathBuf {
        self.config_dir().join("Kvantum").join("kvantum.kvconfig")
    }

    pub fn kvantum_user_theme_dir(&self, dark: bool) -> PathBuf {
        let name = if dark {
            "KansoAcrylicDark"
        } else {
            "KansoAcrylicLight"
        };
        self.config_dir().join("Kvantum").join(name)
    }

    pub fn kvantum_system_theme_dir(&self, dark: bool) -> PathBuf {
        let name = if dark {
            "KansoAcrylicDark"
        } else {
            "KansoAcrylicLight"
        };
        self.sys_root
            .join("usr")
            .join("share")
            .join("Kvantum")
            .join(name)
    }

    /// Managed per-user Fontconfig fragment loaded before `~/.config/fontconfig/fonts.conf`
    /// (via `/etc/fonts/conf.d/50-user.conf`) so manual user overrides in `fonts.conf` are preserved.
    pub fn fontconfig_xml(&self) -> PathBuf {
        self.config_dir()
            .join("fontconfig")
            .join("conf.d")
            .join("50-kanso-settings.conf")
    }

    /// Legacy `~/.config/fontconfig/fonts.conf` path used prior to `conf.d/50-kanso-settings.conf`.
    pub fn legacy_fontconfig_xml(&self) -> PathBuf {
        self.config_dir().join("fontconfig").join("fonts.conf")
    }

    pub fn foot_ini(&self) -> PathBuf {
        self.config_dir().join("foot").join("foot.ini")
    }

    pub fn foot_theme_ini(&self) -> PathBuf {
        self.config_dir().join("foot").join("theme.ini")
    }

    pub fn foot_theme_dark(&self) -> PathBuf {
        self.config_dir().join("foot").join("theme-dark.ini")
    }

    pub fn foot_theme_light(&self) -> PathBuf {
        self.config_dir().join("foot").join("theme-light.ini")
    }

    pub fn swaync_style(&self) -> PathBuf {
        self.config_dir().join("swaync").join("style.css")
    }

    pub fn sfwbar_config(&self) -> PathBuf {
        self.config_dir().join("sfwbar").join("sfwbar.config")
    }

    pub fn hyprlock_conf(&self) -> PathBuf {
        self.config_dir().join("hypr").join("hyprlock.conf")
    }

    pub fn kanso_mirrorlist(&self) -> PathBuf {
        self.sys_root
            .join("etc")
            .join("pacman.d")
            .join("kanso-mirrorlist")
    }

    pub fn os_release(&self) -> PathBuf {
        self.sys_root.join("etc").join("os-release")
    }

    pub fn system_wallpapers_dir(&self) -> PathBuf {
        self.sys_root
            .join("usr")
            .join("share")
            .join("backgrounds")
            .join("kanso")
    }

    pub fn default_wallpaper(&self, dark: bool) -> PathBuf {
        let name = if dark {
            "kanso-dark.png"
        } else {
            "kanso-light.png"
        };
        self.system_wallpapers_dir().join(name)
    }

    pub fn gradient_wallpaper(&self, dark: bool) -> PathBuf {
        let name = if dark {
            "wallpaper-gradient-dark.png"
        } else {
            "wallpaper-gradient-light.png"
        };
        self.kanso_dir().join(name)
    }

    pub fn wallpapers_json(&self) -> PathBuf {
        self.kanso_dir().join("wallpapers.json")
    }

    pub fn user_pictures_dir(&self) -> PathBuf {
        self.home.join("Pictures")
    }

    /// Runtime directory for ephemeral per-user IPC sockets and single-instance lock files.
    /// Uses `$XDG_RUNTIME_DIR` on the live user's `$HOME` and falls back to
    /// `<home>/.cache/kanso-settings` when `--home` is overridden so isolated runs never
    /// collide with the live desktop session.
    pub fn runtime_dir(&self) -> PathBuf {
        if self.is_live_home() {
            if let Some(dir) = env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
                return PathBuf::from(dir);
            }
        }
        self.home.join(".cache").join("kanso-settings")
    }

    pub fn instance_lock(&self) -> PathBuf {
        self.runtime_dir().join("kanso-settings.lock")
    }

    pub fn instance_socket(&self) -> PathBuf {
        self.runtime_dir().join("kanso-settings.sock")
    }
}
