# Kanso OS Desktop & System Configs

Human-editable source files packaged into `kanso-desktop-config`:

* `skel/.config/` — `wayfire.ini` (single source of truth for all shortcuts in `wcm`), `kanso/` (`tokens.css`, `tokens-dark.css`, `tokens-light.css`, `typography.css`, `extruded.css`, `geometry.css`, `gtk-3.0.css`, `gtk-4.0.css`, `fonts.ini`, `input.ini`, `storage.ini`, `theme-state`), `sfwbar/`, `foot/`, `hypr/hyprlock.conf`, `mpv/mpv.conf`, Chromium/Electron/VS Code `*-flags.conf`, `environment.d/60-kanso-fonts.conf`, `gtk-3.0/`, `gtk-4.0/`, `Thunar/uca.xml`, `xfce4/helpers.rc`, `xfce4/xfconf/`, `Kvantum/`, `qt5ct/`, `qt6ct/`, `fontconfig/conf.d/`, `xdg-desktop-portal/portals.conf`, and `xdg-desktop-portal-wlr/config`.
* `kvantum/` — Custom `KansoAcrylicDark` and `KansoAcrylicLight` Kvantum `.kvconfig` and `.svg` themes.
* `icons/` — Single-source-of-truth icon theme wrapper (`theme.toml`, `papirus-aliases.tsv`, `custom_app_icons.py`, `build-themes.py`) generating stable `Kanso-Dark` & `Kanso-Light` Freedesktop icon themes backed by `Papirus-Dark,hicolor` / `Papirus-Light,hicolor` (`papirus-icon-theme`).
* `etc/` — Installed `greetd` (`greetd-regreet` + minimal `wayfire-greeter.ini`), `environment.d/50-kanso.conf`, `fonts/conf.d/65-kanso-variable-fonts.conf`, `profile.d/` (`50-kanso-session.sh`, `z90-kanso-activation.sh`), `xdg/` (`mimeapps.list`, `xdg-terminals.list`, `xdg-desktop-portal-wlr/config`), `snapper` baseline config, `udisks2/mount_options.conf`, WirePlumber/PipeWire audio policies (`wireplumber/wireplumber.conf.d/`, `pipewire/pipewire-pulse.conf.d/`, `pipewire/jack.conf.d/`), `udev`/`modprobe.d` audio power rules, and `systemd/` (`system/`, `user/` session units & `kanso-session.target`, `user-environment-generators/`, `user-preset/`).
* `bin/` — `kanso-theme-toggle` (atomic Dark ↔ Light mode switcher), `kanso-kill-app` (`Super+Shift+Q` focused-app process terminator; `Alt+F4` / `Super+Q` close the window normally), `kanso-lock`, `kanso-screenshot` (saves region and full-screen PNGs in `~/Pictures/Screenshots/YYYY-MM/`, copies to the clipboard and opens Satty on notification click), `kanso-session-fade`, and `kanso-session` (runs one-time user config migrations and desktop-activation sync before Wayfire starts).
* `lib/` — Internal helpers installed under `/usr/lib/kanso/`: `kanso-apply-wallpaper`, `kanso-automount`, `kanso-locale-helper`, `kanso-migrate-user-config.py`, `kanso-storage-helper`, `kanso-sync-desktop-activation.py`, and `sync-oo7-pam.py`.
* `templates/` — Default Thunar "Create Document" templates installed under `/usr/share/kanso/templates/` and seeded once per user into `XDG_TEMPLATES_DIR` (`~/Templates`).
* `wallpapers/` — Default Dark and Light wallpapers.

### Login screen pointer preferences

At session start and after Wayfire configuration saves, the user service
sends mouse speed, acceleration profile, handedness, mouse and touchpad
natural scrolling, touchpad speed and tap-to-click over a local socket.
The greeter checks the sender UID against the active seat0 greetd user and
stores only normalized values in `/var/lib/kanso-greeter-input/input.ini`.
These preferences are shared across accounts until the next active session
publishes its own values. The greeter merges them into a private runtime
copy, preserving the packaged configuration and system keyboard layout.
Missing state or a failed merge leaves the original greeter usable.
