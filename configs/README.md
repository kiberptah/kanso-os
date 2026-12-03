# Kanso OS Desktop & System Configs (Stage 2)

Human-editable source files packaged into `kanso-desktop-config`:

* `skel/.config/` — `wayfire.ini` (single source of truth for all shortcuts in `wcm`), `kanso/tokens.css`, `sfwbar/`, `swaync/`, `foot/`, `gtk-3.0/gtk.css`, `gtk-4.0/gtk.css`, `xfce4/xfconf/`, `Kvantum/` (`KansoAcrylicDark`, `KansoAcrylicLight`), `qt5ct/`, `qt6ct/`, `fontconfig/`, and `xdg-desktop-portal/portals.conf`.
* `icons/` — `Kanso-Colibre-Dark` and `Kanso-Colibre-Light` icon themes (adapted from LibreOffice Colibre CC0 1.0, inheriting `Papirus-Dark`/`Papirus-Light`) plus `aliases.tsv`.
* `etc/` — Installed `greetd` (`greetd-regreet` + minimal `wayfire-greeter.ini`), `environment.d/kanso.conf`, and `snapper` baseline config.
* `bin/` — `kanso-theme-toggle` (atomic Dark ↔ Light mode switcher).
* `wallpapers/` — Default Dark and Light wallpapers.
