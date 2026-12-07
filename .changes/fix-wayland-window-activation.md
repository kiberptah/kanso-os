fix(activation): forward OpenURI activation tokens and accept layer-shell notification tokens

- Add `packages/xdg-desktop-portal/` (`1.22.1-2.1`) patching `src/open-uri.c` so `OpenURI` forwards the caller's Wayland `activation_token` on both `DBusActivatable` (`org.freedesktop.Application.Open`) and `Exec=` spawn paths even when target `.desktop` files omit `StartupNotify=true` or set `StartupNotify=false` (fixing Telegram Login Widget `tg://` handoffs, Discord, Obsidian, qBittorrent, and `mpv`).
- Patch `packages/wayfire/` (`0.11.0-1.36`) with `xdg-activation-layer-shell.patch` (`allow_layer_shell_without_seat = true`) so mapped `TOP`/`OVERLAY` `wlr-layer-shell` surfaces (such as `swaync` notifications) can focus target windows without opening background `xdg_toplevel` apps to unsolicited focus stealing.
- Emit `StartupNotify=true` by default for non-terminal GUI AppImages in `kanso-appimage` (`0.1.0-8`).
- Document the GLib `[core]` vs `xdg-desktop-portal` `[extra]` maintenance trade-offs and Wayfire layer-shell activation design in `docs/wayland-window-activation.md`.
