# Kanso OS Desktop & System Configs (Stage 2)

Human-editable source files packaged into `kanso-desktop-config`:

* `skel/.config/` — `wayfire.ini` (single source of truth for all shortcuts in `wcm`), `kanso/tokens.css`, `sfwbar/`, `swaync/`, `foot/`, `gtk-3.0/gtk.css`, `gtk-4.0/gtk.css`, `xfce4/xfconf/`, `Kvantum/` (`KansoAcrylicDark`, `KansoAcrylicLight`), `qt5ct/`, `qt6ct/`, `fontconfig/`, and `xdg-desktop-portal/portals.conf`.
* `icons/` — Systemic two-layer monochrome UI icon source (`fluent-manifest.tsv`, `fluent-svg/`, `build-themes.py`) generating `Kanso-Fluent-Dark` & `Kanso-Fluent-Light` from Microsoft Fluent UI System Icons (MIT), inheriting `kora,hicolor` for colorful app/folder icons.
* `etc/` — Installed `greetd` (`greetd-regreet` + minimal `wayfire-greeter.ini`), `environment.d/kanso.conf`, and `snapper` baseline config.
* `bin/` — `kanso-theme-toggle` (atomic Dark ↔ Light mode switcher).
* `wallpapers/` — Default Dark and Light wallpapers.
