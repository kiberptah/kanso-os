# `kanso-settings` — Unified Kanso OS Settings Hub

* **Status:** `MVP` *(Stage 5 — Phase 1 Dev)*
* **Tech Stack:** Rust + GTK3 (zero GNOME, libadwaita, Qt, or KDE runtime dependencies)
* **Architecture:** Pure headless library (`kanso-settings-core`) + thin resident single-instance two-pane GTK3 desktop Settings hub (`kanso-settings`: left category list + lazy-built right main content stack with async system/font/wallpaper probes; `kanso-settings daemon` runs hidden on login via Wayfire autostart, closing hides the window while refreshing tokens/configs on next open, and re-launching via `kanso-settings [--page <id>[#<anchor>]]` signals `$XDG_RUNTIME_DIR/kanso-settings.sock` for instant open without GTK startup latency, scrolling directly to registered section/row anchors and highlighting them with a reusable one-shot Cairo diagonal light glint (`glint.rs`); control commands: `daemon [--show-on-start]`, `hide`, `reload`, `status [--json]`, `quit`, and `--no-daemon` for standalone mode)

## Goals (MVP — Stage 5)
1. **Appearance & Acrylic Page (`--page appearance`):**
   * Atomic **Dark / Light** mode switch invoking `kanso-theme-toggle`, **Accent Color** picker (8 adaptive circular presets — *Cobalt*, *Ice*, *Sage*, *Iris* default, *Rose*, *Amber*, *Copper*, *Graphite* — that automatically switch shades between Light and Dark themes, separated from a circular custom RGB/HSV/Hex color trigger with inline active shade readout and an in-popover toggle to apply custom colors to the current theme or both Light & Dark themes), and **Acrylic Preset** dropdown (*Subtle*, *Standard*, *Performance* — zero transparency & zero blur). All non-accent window surfaces, borders, and chrome are strictly neutral grayscale (`R == G == B`).
   * Explicit live **Unfocused Window Opacity** (focused/selected window, fullscreen & exempt apps stay 100%, maintained live via Wayfire IPC `watch-opacity`), **Glass Surface Opacity** (`0%–100%`), and **Inner Section Opacity** (`@kanso_bg_elevated`), plus live Acrylic Kawase blur sliders (`kawase_offset`, `kawase_iterations`, `kawase_degrade`, `vibrancy`, `contrast`, `tint_color`, `tint_alpha`, `noise_strength`) with directly editable numeric inputs and scroll-wheel / PageUp-PageDown protection.
   * `pixdecor` rounded corners (`overlay_engine = rounded_corners`), fixed 1px outline (`outline_width = 1.0`, `border_size = 0`), top-lit asymmetric drop shadow radius (default `12px`), per-app opacity/blur exemptions, compact fixed bottom **Undo/Redo** bar (`Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y` scoped to the active menu), and **Reset Defaults**.
2. **Wallpaper Page (`--page wallpaper`):**
   * Dedicated Wallpaper menu with live active preview, built-in Kanso Dark/Light backdrop tiles, and custom PNG/JPEG/WebP picker synced via `awww` and `hyprlock.conf`.
3. **Fonts Page (`--page fonts`):**
   * Dedicated Fonts menu with searchable popover picker, automatic script/language deduplication, curated optional UI fonts (`Google Sans` default, `Plus Jakarta Sans`, `Geist`, `Outfit`, `Inter`, `Ubuntu`, `Carlito`, `DejaVu Sans`, `IBM Plex Sans`, `Noto Sans`) and monospace fonts (`JetBrainsMono Nerd Font`, `CaskaydiaCove Nerd Font`, `IBM Plex Mono`), **Font Rendering** presets (*Smooth (Default)*, *Balanced Dense (Windows)*, *Crisp (ClearType v40)*, *Soft (macOS / HiDPI)*, *Classic Sharp (GDI v35)*), orthogonal **Subpixel Antialiasing** (*RGB*, *Grayscale (OLED / HiDPI)*, *BGR*), and **Stem Weight (7–12 pt)** FreeType stem-darkening intensity (*Off*, *Balanced (DirectWrite)*, *Standard Dense (Dark Mode)*), synced atomically across GTK3/GTK4 (`kanso-launcher` included), `qt5ct`/`qt6ct`, `fontconfig` (aliases, multilingual script companions & `<match target="font">` rendering rules), `~/.config/environment.d/60-kanso-fonts.conf` (`FREETYPE_PROPERTIES` + live `systemd`/`dbus` user environment propagation), `foot.ini`, `swaync`, `hyprlock`, and `wayfire.ini` (`pixdecor`), plus headless `kanso-settings fonts --dry-run` and fixed bottom **Undo/Redo**.
4. **Taskbar Page (`--page taskbar`):**
   * Native `sfwbar` wrapper configuring screen edge (`bottom`/`top`/`left`/`right`), monitor mirroring, layer, thickness, length, margin, auto-hide delay, window list grouping/titles/workspace filter/hover previews, module toggles, and clock/typography options with live `sfwbar` reload, headless `kanso-settings taskbar --dry-run`, and fixed bottom **Undo/Redo**.
5. **Displays Page (`--page displays`):**
   * Native `wlr-output-management-unstable-v1` (v4) display manager replacing `wdisplays`, featuring an interactive multi-monitor Cairo arrangement canvas (drag-and-drop with magnetic edge snapping, overlap prevention, and Extend / Single-Display presets), on-screen `gtk-layer-shell` **Identify** badges, separated Resolution (with aspect ratio & Recommended tag) & Refresh Rate dropdowns, HiDPI & fractional scaling (`50%–300%`) with EDID-based automatic scale recommendations (`Looks like W × H` readout and first-boot `kanso-settings displays --auto-scale`), Orientation, Variable Refresh Rate (Adaptive Sync), optional hardware backlight brightness slider, 15-second **Keep Changes / Automatic Revert** confirmation dialog, and automatic persistent `~/.config/kanshi/config` synchronization with live `kanshictl reload`.
6. **Input Page (`--page input`):**
   * Live Mouse sensitivity, libinput acceleration curve selector (*Flat* default, *Adaptive*, *Linear Ramp* Windows-style piecewise curve with 150 Hz / 96 DPI + `MOUSE_DPI` normalization, *Progressive* macOS-style S-curve with low/mid/high parameter interpolation) paired with a live 2D Input Speed vs. Output Speed preview plot featuring a real-time vertical velocity & modifier indicator driven by Wayfire IPC cursor telemetry, scroll speed, natural scroll, left-handed mode, middle-click emulation, cursor size, Touchpad gestures, and Keyboard repeat/XKB layout with fixed bottom **Undo/Redo**.
7. **System Updates Page (`--page updates`, under the bottom `SYSTEM` category):**
   * Checks staged snapshot + `[kanso]` repo updates without triggering partial upgrades.
   * Verifies free root filesystem and **2 GB ESP** space before updating.
   * Displays concise release notes (and in Phase 2 separates Security vs. Scheduled updates via a signed JSON manifest).
   * Executes `pacman -Syu` (letting `snap-pac` capture pre/post Btrfs snapshots), handles `archlinux-keyring` refreshes, and prompts reboot when kernel, NVIDIA, or `wayfire` packages change.
8. **Day-1 Unified Sidebar Launchers:**
   * One-click launchers to existing lightweight standalone tools: `pavucontrol`, `nm-connection-editor`, `blueman-manager`, `wcm`, `btrfs-assistant`, `nwg-look`, `qt6ct`, `kvantummanager`.

## Planned Expansion (v1.2+ / Stage 7)
* Native sidebar pages for **Power & Idle** (`power-profiles-daemon` + `swayidle`), **Date/Time, Region & Keyboard**, **Users & Default Apps**, and **About Kanso OS**.

## Non-Goals
* Never embed GNOME Control Center, KDE System Settings, PackageKit, Discover, or GNOME Software backends.
* Never perform partial Pacman upgrades (`pacman -Sy <pkg>`).

## Automated Acceptance Contract
* `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` on `kanso-settings-core`.
* Headless CLI verification: `kanso-settings updates --check`, `kanso-settings appearance --dry-run`, and `kanso-settings displays --dry-run` succeed with no `WAYLAND_DISPLAY` / `DISPLAY`.
* Built package passes `scripts/check-pkg-deps.sh` with zero GNOME/KDE bleed.
