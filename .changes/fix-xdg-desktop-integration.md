fix(desktop): add `xdg-user-dirs`, `xdg-terminal-exec`, `gvfs-smb`, XDG autostart wiring, and `fstrim.timer`

- Add `xdg-user-dirs` (`xdg-user-dirs.service` + early `xdg-user-dirs-update` in `kanso-session`) so `~/.config/user-dirs.dirs` is initialized before desktop apps and Flatpak `xdg-download`/`xdg-*` bind-mounts (fixing Chrome "Show in folder" and sandboxed downloads writing into ephemeral `tmpfs`).
- Wire `xdg-desktop-autostart.target` into `kanso-session.target` and add clean `ConditionPathExists=` overrides for `app-blueman@autostart.service`, `app-nm\x2dapplet@autostart.service`, and `app-xfce\x2dpolkit@autostart.service` so user autostart entries run at login without duplicating Kanso-managed applets.
- Add `xdg-terminal-exec` with `/etc/xdg/xdg-terminals.list` (`foot.desktop`) and `TERMINAL=foot` in `/etc/environment.d/50-kanso.conf` so GLib/GIO `Terminal=true` apps launch `foot` reliably.
- Add `gvfs-smb` for Thunar SMB/Windows network shares, pin `inode/directory=thunar.desktop` in `/etc/xdg/mimeapps.list`, and enable `fstrim.timer` in Calamares `services-systemd.conf`.
- Document deferred Stage 6/7/v1.x verification, signing, printing, and CJK font decisions in `docs/custom_arch_wayland_system_plan.md`.
