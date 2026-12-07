feat(activation): sync StartupNotify=true desktop overlays for native GIO apps

- Add `/usr/lib/kanso/kanso-sync-desktop-activation.py` and `kanso-desktop-activation-sync.{path,service}` (`inotify`-driven `systemd --user` watcher) to mirror GUI URI/D-Bus handler `.desktop` entries lacking `StartupNotify=true` into `$XDG_STATE_HOME/kanso/desktop-activation/applications/` and keep them synced/pruned automatically.
- Patch regular `~/.local/share/applications/*.desktop` files in-place only when `StartupNotify=` is missing (covering self-rewriting standalone apps like `TSupport` while respecting explicit `StartupNotify=false` and `X-Kanso-Keep-StartupNotify=true`).
- Prepend `$XDG_STATE_HOME/kanso/desktop-activation` ahead of Flatpak exports in `XDG_DATA_DIRS` (below `~/.local/share`) via systemd user-environment-generator `90-kanso-activation`, `/etc/profile.d/z90-kanso-activation.sh`, and `kanso-session`, fixing Wayland window activation from native Firefox, Thunar, and other non-sandboxed GIO apps without forking `[core]` `glib2` or using `LD_PRELOAD`.
- Bump `kanso-desktop-config` to `0.1.0-122` and update `docs/wayland-window-activation.md`.
