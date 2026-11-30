# `kanso-settings` — Unified Kanso OS Settings Hub

* **Status:** `Planned` *(Target: Stage 5 — Phase 1 Dev)*
* **Tech Stack:** Rust + GTK3 (zero GNOME, libadwaita, Qt, or KDE runtime dependencies)
* **Architecture:** Pure headless library (`kanso-settings-core`) + thin GTK3 UI shell (`kanso-settings`)

## Goals (MVP — Stage 5)
1. **Appearance & Acrylic Page (`--page appearance`):**
   * Atomic **Dark / Light** mode switch invoking `kanso-theme-toggle`.
   * Atomic **System-Wide Font Selector**: UI font + size (default `Plus Jakarta Sans`, pre-installed alternatives `Inter`, `IBM Plex Sans`, `Noto Sans`) and Monospace font + size (default `JetBrains Mono Nerd Font`, alternatives `Cascadia Code Nerd Font`, `IBM Plex Mono`) synced across GTK3/GTK4, `qt5ct`/`qt6ct`, `fontconfig`, `~/.config/kanso/tokens.css`, `foot.ini`, and `wayfire.ini` (`pixdecor`).
   * Live Acrylic glass sliders & pickers (Kawase blur strength/iterations, `noise_strength`, `vibrancy`, `contrast`, `tint_color`, `tint_alpha`, baseline opacity) writing directly to `wayfire.ini` and `~/.config/kanso/tokens.css`.
   * `pixdecor` corner radius, border thickness/glow, per-app opacity/blur exemptions, curated presets (*Subtle*, *Standard*, *Vivid*, *Performance*), `swww` wallpaper picker, and **Reset to Kanso Defaults**.
2. **System Updates Page (`--page updates`):**
   * Checks staged snapshot + `[kanso]` repo updates without triggering partial upgrades.
   * Verifies free root filesystem and **2 GB ESP** space before updating.
   * Displays concise release notes (and in Phase 2 separates Security vs. Scheduled updates via a signed JSON manifest).
   * Executes `pacman -Syu` (letting `snap-pac` capture pre/post Btrfs snapshots), handles `archlinux-keyring` refreshes, and prompts reboot when kernel, NVIDIA, or `wayfire` packages change.
3. **Day-1 Unified Sidebar Launchers:**
   * One-click launchers to existing lightweight standalone tools: `wdisplays`, `pavucontrol`, `nm-connection-editor`, `blueman-manager`, `wcm`, `btrfs-assistant`, `nwg-look`, `qt6ct`, `kvantummanager`.

## Planned Expansion (v1.2+ / Stage 7)
* Native sidebar pages for **Power & Idle** (`power-profiles-daemon` + `swayidle`), **Date/Time, Region & Keyboard**, **Users & Default Apps**, and **About Kanso OS**.

## Non-Goals
* Never embed GNOME Control Center, KDE System Settings, PackageKit, Discover, or GNOME Software backends.
* Never perform partial Pacman upgrades (`pacman -Sy <pkg>`).

## Automated Acceptance Contract
* `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` on `kanso-settings-core`.
* Headless CLI verification: `kanso-settings updates --check` and `kanso-settings appearance --dry-run` succeed with no `WAYLAND_DISPLAY` / `DISPLAY`.
* Built package passes `scripts/check-pkg-deps.sh` with zero GNOME/KDE bleed.
