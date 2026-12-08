# Kanso OS Desktop & System Configs (Stage 2)

Human-editable source files packaged into `kanso-desktop-config`:

* `skel/.config/` — `wayfire.ini` (single source of truth for all shortcuts in `wcm`), `kanso/tokens.css`, `sfwbar/`, `foot/`, `gtk-3.0/gtk.css`, `gtk-4.0/gtk.css`, `Thunar/uca.xml`, `xfce4/helpers.rc`, `xfce4/xfconf/`, `Kvantum/` (`KansoAcrylicDark`, `KansoAcrylicLight`), `qt5ct/`, `qt6ct/`, `fontconfig/`, `xdg-desktop-portal/portals.conf`, and `xdg-desktop-portal-wlr/config`.
* `icons/` — Systemic Papirus monochrome icon overlay (`papirus-aliases.tsv`, `custom_app_icons.py`, `build-themes.py`) generating `Kanso-Papirus-Dark` & `Kanso-Papirus-Light` inheriting `Papirus-Dark,hicolor` / `Papirus-Light,hicolor` (`papirus-icon-theme`) for all monochrome symbolic/tray/action icons and colorful app/folder icons.
* `etc/` — Installed `greetd` (`greetd-regreet` + minimal `wayfire-greeter.ini`), `environment.d/50-kanso.conf`, `xdg/xdg-desktop-portal-wlr/config`, `snapper` baseline config, WirePlumber/PipeWire audio policies (`wireplumber/wireplumber.conf.d/`, `pipewire/pipewire-pulse.conf.d/`), `udev`/`modprobe.d` audio power rules, and `systemd/user/` session units.
* `bin/` — `kanso-theme-toggle` (atomic Dark ↔ Light mode switcher), `kanso-kill-app` (`Alt+F4` focused-app process terminator), `kanso-lock`, and `kanso-session`.
* `wallpapers/` — Default Dark and Light wallpapers.
