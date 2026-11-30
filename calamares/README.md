# Calamares v1 MVP Configuration (Stage 3)

Live-ISO-only installer configuration, branding, and custom backend jobs.

* **v1 MVP Scope:** Standard built-in UI pages only (`welcome`, `locale`, `keyboard`, `partition` with **2 GB ESP** + Btrfs subvolumes `@/@home/@log/@pkg/@.snapshots` + optional LUKS2, `users`, `unpackfs`, `initcpio`, `bootloader` for `systemd-boot`). No custom QML chooser pages until v2+.
* **Custom Jobs:** `greetd` live-to-installed swap, automatic `lspci` GPU detection (keep/configure NVIDIA open vs. `pacman -Rns nvidia-*`), `snapper` init (`reflector.timer` kept disabled), and strict live-only package cleanup (`calamares`, `kpmcore`, orphaned KF6/Qt6 deps, live `kanso` user, `/opt/kanso-local`).
