# Kanso OS Desktop & System Configs (Stage 2)

Human-editable source files packaged into `kanso-desktop-config`:

* `skel/.config/` — `wayfire.ini` (single source of truth for all shortcuts in `wcm`), `kanso/tokens.css`, `sfwbar/`, `foot/`, `gtk-3.0/gtk.css`, `gtk-4.0/gtk.css`, `Thunar/uca.xml`, `xfce4/helpers.rc`, `xfce4/xfconf/`, `Kvantum/` (`KansoAcrylicDark`, `KansoAcrylicLight`), `qt5ct/`, `qt6ct/`, `fontconfig/`, `xdg-desktop-portal/portals.conf`, and `xdg-desktop-portal-wlr/config`.
* `icons/` — Single-source-of-truth icon theme wrapper (`theme.toml`, `papirus-aliases.tsv`, `custom_app_icons.py`, `build-themes.py`) generating stable `Kanso-Dark` & `Kanso-Light` Freedesktop icon themes backed by `Papirus-Dark,hicolor` / `Papirus-Light,hicolor` (`papirus-icon-theme`).
* `etc/` — Installed `greetd` (`greetd-regreet` + minimal `wayfire-greeter.ini`), `environment.d/50-kanso.conf`, `xdg/xdg-desktop-portal-wlr/config`, `snapper` baseline config, WirePlumber/PipeWire audio policies (`wireplumber/wireplumber.conf.d/`, `pipewire/pipewire-pulse.conf.d/`), `udev`/`modprobe.d` audio power rules, and `systemd/user/` session units.
* `bin/` — `kanso-theme-toggle` (atomic Dark ↔ Light mode switcher), `kanso-kill-app` (`Super+Shift+Q` focused-app process terminator; `Alt+F4` / `Super+Q` close the window normally), `kanso-lock`, and `kanso-session` (which runs the one-time, value-guarded user config migrations in `lib/kanso-migrate-user-config.py` before Wayfire starts).
* `wallpapers/` — Default Dark and Light wallpapers.
