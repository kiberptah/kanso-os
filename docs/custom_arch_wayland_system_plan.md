# Kanso OS — Custom Arch Linux Wayland Distro Plan

---

## 0. Locked Project & Platform Decisions

* **Distro Identity:** **Kanso OS** (slug: `kanso`, ISO label prefix `KANSO_OS`, live user `kanso`, distro packages `kanso-*`, local repo `[kanso-local]`).
* **Repository Layout:** Single **monorepo** (`apps/`, `packages/`, `configs/`, `calamares/`, `archiso/`, `scripts/`) so patched `wayfire`, dotfiles (`packages/kanso-desktop-config/`), native apps, Calamares config, and the `archiso` profile stay version-locked together.
* **Initial Build & Test Environment:** Local Arch Linux **VirtualBox** VM (EFI enabled) for package builds, `mkarchiso` ISO generation, and initial UEFI install testing.
* **Target Architecture & Firmware:** **UEFI-only (`x86_64`)**. No legacy BIOS support. **Secure Boot is out of scope for v1** (may be revisited later).
* **Bootloader & Partitioning Strategy:** Start with **`systemd-boot`** (dual kernels: `linux` + `linux-lts`) and set Calamares's default **EFI System Partition (ESP) size to 2 GB** (instead of 512 MB). This gives ample headroom for dual kernels and future UKIs, and leaves an easy path to swap to **Limine + `limine-snapper-sync` + `btrfs-overlayfs`** (for boot-menu Btrfs snapshots with matching kernels) later during the experimental/public stage without changing the Btrfs subvolume layout or partitioning scheme.
* **Update & Release Model:** Phased **Staged Snapshot + Hosted Repo** model (no partial upgrades, zero reinstalls, GUI updater, AI-assisted audit gate):
  * **Personal/Dev Stage:** Host the small `[kanso]` custom/pinned-upstream repo on **GitHub (GitHub Releases / Pages)** above `[extra]`, paired with date-pinned **Arch Linux Archive (ALA)** snapshots managed by `kanso-mirrorlist`, local VM smoke tests, an on-demand AI audit CLI, and a minimal GTK3/Rust GUI updater.
  * **Public Release Stage:** Graduate seamlessly (via normal package updates to `kanso-mirrorlist` / `kanso-repo-config`) to self-hosted staged Arch mirrors (`testing` → `stable`), a fast-track `[kanso-security]` overlay, automated CI + AI triage gating, `kanso-keyring` GPG signing, and Limine boot-menu snapshot rollback.
* **Zero AUR Dependency (Self-Contained Upstream Packaging):** Kanso OS does **not** rely on the Arch User Repository (`aur.archlinux.org`) in any way—neither at build time, install time, nor OS update/runtime. Every package not sourced from Official Arch `[core]`/`[extra]`/`[multilib]` is maintained directly inside this monorepo under `packages/` as a version-pinned, SHA-256-verified `PKGBUILD` pulling straight from its official upstream release/repository (enforced fail-closed by `scripts/lint.py`). *(Shipping `paru` built from upstream GitHub is strictly an optional convenience tool for end users who want third-party software on their own.)*
* **Default v1 Shell, Greeter & Core Apps:** `sfwbar` (stacking taskbar/panel), `kanso-launcher` (taskbar-attached GTK3/`gtk-layer-shell`/Rust app launcher), `kanso-switcher` (horizontal live-preview Alt+Tab window switcher), `kanso-calendar` (taskbar-attached calendar, plans, timer & world zones), `kanso-volume` (taskbar-attached GTK3/`gtk-layer-shell`/`libpulse`/Rust quick volume popover) + `kanso-settings --page sound` (native `libpulse` audio control center replacing `pavucontrol`), `kanso-notifications` (native Acrylic GTK3/`gtk-layer-shell`/Rust notification daemon & taskbar-attached Notification Center), `kanso-window-menu` (window header right-click menu), `greetd-regreet` (graphical GTK login greeter), and `firefox` (default web browser).
* **Visual Baseline & Dual-Mode Theme Stack:** Both **Dark (default)** and **Light** modes are first-class, supported, and maintained via an atomic theme switcher (`kanso-theme-toggle` / `kanso-settings theme`). Stack: `adw-gtk-theme` (`adw-gtk3-dark` / `adw-gtk3`) + custom translucent Acrylic `gtk.css` overlays, custom Kvantum themes (`KansoAcrylicDark` / `KansoAcrylicLight`), single-source-of-truth icon wrapper (`Kanso-Dark` / `Kanso-Light` configured in `configs/icons/theme.toml`, inheriting `Papirus-Dark` / `Papirus-Light` from `papirus-icon-theme`), `phinger-cursors` (`phinger-cursors-dark` / light), `ttf-google-sans` (`Google Sans`, **default** UI font) alongside `ttf-google-sans-flex`, `ttf-google-sans-code`, and curated pre-installed UI alternatives (`ttf-plus-jakarta-sans`, `ttf-geist`, `ttf-outfit`, `inter-font`, `ttf-ubuntu-font-family`, `ttf-carlito`, `ttf-dejavu`, `ttf-ibm-plex`, `noto-fonts`), `ttf-jetbrains-mono-nerd` (**default** monospace) + `ttf-cascadia-code-nerd` (alternative monospace), and `noto-fonts-emoji` (emoji fallback). All system fonts are switchable atomically via `kanso-settings`.
* **Window Chrome & Default Keybindings:** `pixdecor` configured with Windows-style right-side buttons (`minimize / maximize / close`). Standard Windows-style shortcuts are defined strictly inside `wayfire.ini` so **all default keybindings are listed and rebindable in GUI via `wcm`**.
* **GPU Driver Strategy (Live ISO & Install):** Ship the **latest stable official Arch drivers** from the active snapshot date—`nvidia-open-dkms` + `nvidia-utils` (for Turing / GTX 16xx / RTX 20xx+ NVIDIA GPUs, built for both `linux` and `linux-lts`) alongside official in-kernel drivers + `mesa` / `vulkan-radeon` / `vulkan-intel` (for AMD, Intel, and VMs). Both are baked directly into the **default live ISO boot** so AMD, Intel, VirtualBox, and modern NVIDIA all boot cleanly with hardware acceleration, paired with a secondary **"Fallback / Legacy NVIDIA"** boot entry (`module_blacklist=nvidia,nvidia_modeset,nvidia_uvm,nvidia_drm`). During offline install, an automatic `lspci` Calamares job keeps and configures the NVIDIA stack when a modern NVIDIA GPU is present, or strips all `nvidia-*` packages (`pacman -Rns`) on AMD/Intel/VM systems. Legacy pre-Turing AUR drivers (`nvidia-580xx-dkms`) are deferred from v1.
* **Calamares Scope Boundary (v1 MVP vs. v2+):**
  * **v1 MVP:** Standard Calamares flow only (`welcome`, `locale`, `keyboard`, `partition` with 2 GB ESP + Btrfs/LUKS2, `users`, offline `unpackfs`, custom `greetd` + automatic `lspci` GPU + live-cleanup jobs, `initcpio`, `bootloader`). Zero custom QML UI pages in v1.
  * **v2+:** Custom QML chooser pages (`packagechooserq`) for shell presets, Acrylic blur intensity, optional Office/Gaming/Distrobox bundles, and any deferred legacy GPU options—only after the v1 ISO builds, boots, and installs cleanly.
* **Unified Settings Hub (`kanso-settings`) & Essential System Utilities:** Consolidate Kanso's custom GUIs into a single standalone GTK3/Rust hub app (**`kanso-settings`**, zero GNOME/KDE deps) with 14 native pages covering **Appearance & Acrylic** (wrapping `kanso-theme-toggle` and live Wayfire/shell shader & outline controls), **Wallpaper**, **Fonts**, **Taskbar**, **Launcher Search**, **Workspaces**, **Displays** (native `wlr-output-management` arrangement/scaling/VRR replacing `wdisplays`, paired with `kanshi` for hotplug persistence), **Input**, **Sound** (native `libpulse` + `kanso-audio-router` routing hub), **Bluetooth** (BlueZ device management and session applet), **Storage & Drives**, **Language & Region**, **Time & Date**, and **System Updates**, alongside lightweight DE-agnostic services (`power-profiles-daemon`) and sidebar links to standalone utilities, gradually adding native pages for Power/Idle, Users/Default Apps, and About.
* **Agentic Development & Batched Release Pipeline:** The monorepo is engineered for mostly autonomous AI patching, maintenance, and building without babysitting using a **2-Tier Batched Pipeline**: per-feature prompts/PRs run fast unit tests, schema/dependency lints, and affected-package-only chroot builds (keeping `main` always build-ready without rebuilding the full ISO per commit), while full ISO builds and version/snapshot bumps are **batched** on schedule or on-demand.

---

## 1. Fundamental Design Philosophy

The [global Kanso UI rules](design-system.md) define shared visual and
interaction defaults for native apps, shell surfaces and toolkit themes.
This plan describes the platform and compositor constraints they work within.

* **Classic Stacking Only:** Strict adherence to floating, overlapping Windows-style window management. No tiling compositors, even via forced-floating workarounds.
* **Ecosystem Independence:** Zero GNOME or KDE desktop infrastructure, background daemons, or core app suites on the installed OS. Standalone GTK3, C, and Rust tools are preferred to prevent dependency bloat. *(Live-ISO-only installer dependencies such as Calamares/KPMCore are strictly isolated to the live session and purged from the target system during installation.)*
* **Zero AUR Reliance & Deterministic Upstream Sourcing:** Kanso OS never depends on `aur.archlinux.org` or third-party AUR maintainers anywhere in its build pipeline, ISO creation, or OS upgrade path. Every non-official Arch package lives in-tree under `packages/` with pinned upstream release URLs and verified checksums so builds remain reproducible and immune to AUR drift or outages.
* **Turnkey, Ready-After-Install Experience:** Booting the live ISO launches directly into the Acrylic Wayfire desktop with a GUI installer for core setup (language, timezone, keyboard, disk/encryption, user account) and extensible custom options. Rebooting after install drops the user straight into a fully configured, themed desktop with zero manual `makepkg` or dotfile setup.
* **Pragmatic "Just Works" Foundation:** Cut low-level friction wherever possible. Use proven Arch tooling (`archiso`, Calamares, DKMS, systemd timers, PipeWire, Btrfs snapshots) rather than hand-tuning fragile plumbing or reinventing disk partitioning from scratch.
* **True Acrylic Aesthetics Everywhere:** Real Kawase blur combined with noise grain, contrast, and vibrancy applied consistently across windows at the compositor level—not faked with static transparency.
* **Modular & Forkable Userland:** Keep the desktop assembled from small, loosely coupled components (panel, launcher, notifications, terminal, utilities) so any single piece can be forked, patched, or replaced without disturbing the rest of the OS.

---

## 2. Package Stack by Category

### Live ISO & GUI Installer Stack (Build Host & Live-Only)
| Package | Scope / Source | Purpose & Notes |
| :--- | :--- | :--- |
| `archiso` | Build Host (Official) | Builds the bootable live ISO image (`releng`-derived profile) with SquashFS/EROFS rootfs and embedded offline package repo. |
| `calamares` | Live-ISO Only (Custom Repo, Pinned Upstream) | Modular Qt6/QML GUI installer built directly from pinned Codeberg releases (`packages/calamares/`) for locale, timezone, keyboard, Btrfs/LUKS2 partitioning, user creation, and future custom option modules. **Removed from target OS during install cleanup.** |
| `kpmcore`, `parted`, `dosfstools`, `e2fsprogs`, `squashfs-tools` | Live-ISO Only (Official) | Partitioning, filesystem, and unpack backends required by Calamares; live-only packages are stripped from the installed rootfs. |
| `kanso-desktop-config` | Custom Repo (Distro Package) | Versioned package shipping `/etc/skel` dotfiles, `wayfire.ini`, GTK3/Kvantum acrylic themes, `greetd` templates, `snapper` profiles, and default wallpapers. |
| `kanso-mirrorlist` & `kanso-repo-config` | Custom Repo (Distro Packages) | Manage staged snapshot mirrorlists (ALA date-pinned in dev; self-hosted mirror in public) and `pacman.conf` repo priority (`[kanso]` above `[extra]`), enabling zero-reinstall migration between stages. |
| `[kanso-local]` / `[kanso]` | On-ISO Local Repo / GitHub Repo | Pre-built `.pkg.tar.zst` repository created via `repo-add` containing patched `wayfire`, pinned in-tree upstream packages (`packages/*`), distro config packages, and selectable GPU/optional packages with zero AUR reliance (bundled offline on ISO; hosted on **GitHub Releases/Pages** for post-install updates in Personal/Dev stage). |

### Essential & Base System
| Package | Source | Purpose & Notes |
| :--- | :--- | :--- |
| `linux` & `linux-headers` | Official | Primary rolling kernel + headers required for NVIDIA DKMS builds. |
| `linux-lts` & `linux-lts-headers` | Official | Secondary fallback boot entry if a mainline kernel or driver update regresses. |
| `btrfs-progs` | Official | Filesystem utilities for snapshot management and rollbacks. |
| `cryptsetup` | Official | LUKS2 full-disk encryption management (`systemd-cryptenroll` for optional TPM2 auto-unlock). |
| `systemd-boot` (via `systemd`) | Official | Clean, minimal UEFI-only bootloader configured automatically by Calamares on a **2 GB ESP** for both `linux` and `linux-lts` (leaves headroom for UKIs or a future swap to Limine). |
| `base-devel`, `git`, `meson`, `ninja` | Official | Included for building AUR packages or compiling personal userland forks. |

### Graphics, NVIDIA & Wayland Plumbing
| Package | Source | Purpose & Notes |
| :--- | :--- | :--- |
| `nvidia-open-dkms` | Official (Baked in ISO) | Official NVIDIA open kernel module for Turing (GTX 16xx / RTX 20xx) and newer, pre-built via DKMS for both `linux` and `linux-lts` from the ISO's active Arch snapshot. Automatically removed on non-NVIDIA installs. *(Legacy pre-Turing `nvidia-580xx-dkms` [AUR] is deferred from v1.)* |
| `nvidia-utils` | Official (Baked in ISO) | Official proprietary userspace Vulkan/OpenGL/EGL/CUDA/NVENC libraries paired with `nvidia-open-dkms`; stripped on non-NVIDIA installs. |
| `lib32-nvidia-utils` | Official (Baked in ISO) | 32-bit compatibility for Steam and legacy apps (requires `[multilib]`); stripped on non-NVIDIA installs. |
| `mesa`, `vulkan-radeon`, `vulkan-intel` | Official (Baked in ISO) | Official open-source userspace drivers for AMD, Intel, and VMs (coexist cleanly with `nvidia-utils` via `libglvnd`/Vulkan ICDs on the live ISO). |
| `egl-wayland` | Official | External Wayland EGL platform library with explicit sync support. |
| `xorg-xwayland` | Official | Rootless X11 compatibility layer with explicit sync support (24.1+). |
| `libva-nvidia-driver` | Official (Baked in ISO) | Hardware video decoding for Firefox and `mpv` (Calamares sets `LIBVA_DRIVER_NAME=nvidia` on NVIDIA installs; package stripped on non-NVIDIA installs). |

### Desktop Compositor & Login
| Package | Source | Purpose & Notes |
| :--- | :--- | :--- |
| `wayfire` (patched) | Custom Repo | Stacking Wayland compositor (0.11+ for explicit sync) pre-built with the Acrylic Kawase shader patch (noise grain, vibrancy, contrast). |
| `wayfire-plugins-extra` | Official / Custom Repo | Extra plugins including `obs` (opacity/brightness/saturation) and window rules. |
| `wcm` | Official / Custom Repo | GUI configuration manager for Wayfire settings. |
| `pixdecor` | Custom Repo (Pinned Upstream) | Wayfire window decoration plugin (`packages/pixdecor/`) for customizable titlebars, shadows, and rounded corners. |
| `greetd` | Official | Minimal, DE-agnostic login daemon (autologin in live ISO; launches `greetd-regreet` on installed OS). |
| `greetd-regreet` | Official | Graphical GTK Wayland login greeter (run inside a minimal `wayfire` greeter session so the login screen matches Kanso OS's Acrylic aesthetics without adding another compositor). |

### Desktop Shell (Modular Components)
| Package | Source | Purpose & Notes |
| :--- | :--- | :--- |
| `sfwbar` | Custom Repo (Pinned Upstream) | Native Windows-style stacking taskbar, window list, system tray, and CSS-themeable panel (`packages/sfwbar/`). |
| `kanso-launcher` | Custom Repo (Distro Package) | Taskbar-attached Windows-style app launcher (GTK3 / `gtk-layer-shell` / Rust) inheriting `~/.config/kanso/tokens.css`, with configurable local search, browser shortcuts, quick calculations, power controls, custom categories and pinned layouts. |
| `kanso-notifications` | Custom Repo (Distro Package) | Native Acrylic `org.freedesktop.Notifications` v1.2 daemon, floating toast overlay, and taskbar-attached Notification Center (GTK3 / `gtk-layer-shell` / Rust; replaces `swaync` with zero GTK4/`libadwaita` deps). |
| `kanso-switcher` | Custom Repo (Distro Package) | Horizontal live-preview Alt+Tab window switcher (GTK3 / `gtk-layer-shell` / Rust). |
| `kanso-calendar` | Custom Repo (Distro Package) | Taskbar-attached Acrylic calendar, plans, timer, and offline `tzdata` world clock (GTK3 / `gtk-layer-shell` / Rust). |
| `kanso-window-menu` | Custom Repo (Distro Package) | Acrylic window header right-click context menu via Wayfire IPC (GTK3 / `gtk-layer-shell` / Rust). |
| `awww` *(formerly `swww`)* | Official | Animated and static Wayland wallpaper daemon (upstream successor to `swww` in Official Arch `[extra]`). |
| `hyprlock` | Official | Standalone Wayland lock screen (works without Hyprland; supports native blur/acrylic styling). |
| `swayidle` | Official | Idle timeout management (dimming, screen lock, suspend). |

### Portals, Auth & Session Integration
| Package | Source | Purpose & Notes |
| :--- | :--- | :--- |
| `xdg-desktop-portal` (patched) | Custom Repo | Core portal broker for sandboxed apps and Flatpaks (`packages/xdg-desktop-portal/` with `open-uri-activation-token.patch`). |
| `xdg-desktop-portal-wlr` + `kanso-share-picker` | Official + Custom Repo | Screen sharing and screenshot backend for wlroots-based compositors, paired with Kanso's native Acrylic GTK3/Rust screen & window share picker (`apps/kanso-share-picker/`). |
| `thunar` (patched) | Custom Repo | [Kanso FileChooser backend](../packages/thunar/SPEC.md) for portal Open and Save dialogs, including Firefox by default. Shares the file manager's Places, view preferences and folder colors. |
| `xdg-desktop-portal-gtk` | Custom Repo | Kanso Open With dialog. Theme and dark-mode hints, other GTK portals and the alternate file chooser. |
| `xdg-user-dirs` | Official | Creates and maintains `~/.config/user-dirs.dirs` (`xdg-user-dirs.service` + early `kanso-session` initialization) so GLib and Flatpak `xdg-download`/`xdg-*` bind-mounts resolve on first login. |
| `xdg-terminal-exec` | Official | Freedesktop default terminal launcher (`/etc/xdg/xdg-terminals.list` -> `foot.desktop`, paired with `TERMINAL=foot`) so GLib/GIO `Terminal=true` apps launch Kanso's default terminal cleanly. |
| `oo7` + `kanso-prompter` | Official + Custom Repo | Rust Freedesktop Secret Service (`oo7-daemon`) paired with Kanso's D-Bus-activated GTK3/Rust `org.gnome.keyring.SystemPrompter` (`apps/kanso-prompter/`). |
| `xfce-polkit` | Custom Repo (Pinned Upstream) | Lightweight GTK3 privilege elevation prompt (`packages/xfce-polkit/`, matches Thunar's toolkit without GNOME/KDE deps; also elevates Calamares in the live ISO). |

### File Management
| Package | Source | Purpose & Notes |
| :--- | :--- | :--- |
| `thunar` (patched) | Custom Repo | Primary file manager (`packages/thunar/` with Kanso UI/tab/preview/terminal patches; pinned as `inode/directory=thunar.desktop` in `/etc/xdg/mimeapps.list`). |
| `thunar-volman` | Official | Automatic handling of removable drives and media. |
| `thunar-archive-plugin` + `xarchiver` | Official | Right-click archive extraction/creation without pulling in GNOME File Roller. |
| `gvfs`, `gvfs-mtp` & `gvfs-smb` | Official | Required for functional Trash, USB mounting, SMB/Windows network shares, and phone MTP access. |
| `tumbler` & `ffmpegthumbnailer` | Official | Image and video thumbnail generation in Thunar. |

### Displays, Audio, Power, Bluetooth & Networking
| Package | Source | Purpose & Notes |
| :--- | :--- | :--- |
| `kanso-settings` (`--page displays`) | Custom Repo (GTK3 / Rust) | Native `wlr-output-management` display manager (multi-monitor arrangement, resolution, refresh rate, HiDPI scaling, VRR, and live `kanshi` profile sync, replacing `wdisplays`). |
| `kanshi` | Official | Background Wayland output profile daemon autostarted by Wayfire so multi-monitor and hotplug layouts persist across reboots. |
| `power-profiles-daemon` | Official | Lightweight D-Bus power profile manager (Performance / Balanced / Power Saver) with zero GNOME/KDE dependencies. |
| `pipewire`, `pipewire-alsa`, `pipewire-pulse`, `pipewire-jack` | Official | Complete low-latency audio server replacing PulseAudio and JACK. |
| `wireplumber` | Official | PipeWire session and policy manager. |
| `lib32-pipewire` | Official | 32-bit audio compatibility for games/Wine. |
| `kanso-volume` + `kanso-audio-router` + `kanso-settings` (`--page sound`) | Custom Repo (GTK3 / Rust / `libpipewire`) | Native `libpulse` (`pipewire-pulse`) + `libpipewire` audio stack replacing `pavucontrol`: `kanso-volume` provides the taskbar-attached Acrylic quick popover (per-app & master volume sliders), `kanso-audio-router` manages multichannel output/input splitting, voice processing, and WirePlumber/PipeWire policies, and `kanso-settings --page sound` provides the full Sound control center. |
| `bluez`, `bluez-utils` | Official | Bluetooth service and diagnostics. Kanso Settings provides the native device page, tray and pairing agent. |
| `networkmanager`, `network-manager-applet` | Official | Wi-Fi, Ethernet, and VPN handling via system tray icon. |

### Basic Office, Media & Core Utilities
| Package | Source | Purpose & Notes |
| :--- | :--- | :--- |
| `firefox` | Official | Default web browser with native Wayland backend (`MOZ_ENABLE_WAYLAND=1`) and NVIDIA VA-API hardware video decoding. |
| `libreoffice-fresh` | Official | Full office suite (export `SAL_USE_VCLPLUGIN=gtk3` so it matches Thunar and avoids Qt/KDE theming mismatches). |
| `zathura` + `zathura-pdf-mupdf` | Official | Fast, minimal PDF/document viewer. |
| `mousepad` | Official | Lightweight GTK3 text editor and quick notepad. |
| `galculator` | Official | Standalone GTK3 scientific/basic calculator. |
| `foot` | Official | Fast, lightweight Wayland-native terminal emulator (clean C codebase) used as the v1 default terminal (Wayfire shortcuts, `/etc/xdg/xdg-terminals.list` via `xdg-terminal-exec`, `TERMINAL=foot`, Xfce/Exo `TerminalEmulator`, and Thunar "Open Terminal Here"); **planned to be replaced with a custom Kanso terminal (`kanso-terminal`) in a future release**. |
| `imv` | Official | Minimal Wayland-native image viewer. |
| `kanso-paint` | Custom Repo | Native image editor for drawing, annotation and basic photo editing. Opens editable `.kpaint` projects and PNG, JPEG and WebP images. |
| `mpv` | Official | Lightweight media player with native NVIDIA VA-API/NVDEC hardware decoding. |
| `grim`, `slurp` (patched), `satty` (patched), `kanso-screenshot-freeze` | Official + Custom Repo | Wayland screenshot pipeline (`kanso-screenshot`): zero-copy C11 screen-freeze/crop helper (`packages/kanso-screenshot-freeze/`), right-click-cancel `slurp` (`packages/slurp/`), and scroll-zoom/auto-maximize `satty` (`packages/satty/`, built without `libadwaita`). |
| `wl-clipboard` | Official | Wayland clipboard utilities (`wl-copy` / `wl-paste`, used for screenshots; clipboard history is planned inside `kanso-launcher`). |
| `brightnessctl` | Official | Lightweight laptop/display backlight control bound to `XF86MonBrightness*` media keys. |

### Theming & Visual Consistency
| Package | Source | Purpose & Notes |
| :--- | :--- | :--- |
| `adw-gtk-theme` | Official | Base GTK3/GTK4 theme (`adw-gtk3-dark` default, `adw-gtk3` light) giving GTK3/GTK4 parity (including `greetd-regreet`) beneath custom translucent Acrylic `gtk.css` overlays. |
| `papirus-icon-theme` + `Kanso-Dark` / `Kanso-Light` | Official + `kanso-desktop-config` | Single-source-of-truth icon wrapper (`configs/icons/theme.toml`) inheriting `Papirus-Dark,hicolor` / `Papirus-Light,hicolor` with symbolic aliases (`papirus-aliases.tsv`) and curated app icon overrides across apps, tray, and Thunar with zero DE dependencies. |
| `phinger-cursors` | Custom Repo (Pinned Upstream) | `phinger-cursors-dark` / light cursor theme (`packages/phinger-cursors/`, from `phisch/phinger-cursors`) with crisp Wayland HiDPI rendering. |
| `ttf-plus-jakarta-sans` | Custom Repo (Pinned Upstream) | Plus Jakarta Sans (`packages/ttf-plus-jakarta-sans/`, from `tokotype/PlusJakartaSans`), curated geometric sans-serif UI font option. |
| `ttf-google-sans`, `ttf-google-sans-flex`, `ttf-google-sans-code`, `ttf-geist`, `ttf-outfit` | Custom Repo (Pinned Upstream) | Default UI font (`Google Sans` OFL variable font, `packages/ttf-google-sans/`) plus `Google Sans Flex`, `Google Sans Code`, `Geist`, and `Outfit` selectable in `kanso-settings`. |
| `inter-font`, `ttf-ubuntu-font-family`, `ttf-carlito`, `ttf-dejavu`, `ttf-ibm-plex` | Official | Curated pre-installed alternative UI fonts (`Inter`, `Ubuntu`, `Carlito`, `DejaVu Sans`, `IBM Plex Sans`, plus `IBM Plex Mono`, `DejaVu Sans Mono`, `Ubuntu Mono`) selectable in `kanso-settings`. |
| `ttf-jetbrains-mono-nerd`, `ttf-cascadia-code-nerd` | Official | **Default monospace font (`JetBrains Mono Nerd Font`)** plus `Cascadia Code Nerd Font` alternative for `foot`, `btop`, and icon glyphs in `sfwbar`. |
| `noto-fonts`, `noto-fonts-emoji` | Official | Broad Unicode and emoji fallbacks (`Noto Sans` also available as a UI font alternative) to prevent missing-glyph boxes in Firefox, Thunar, and `kanso-notifications`. *(Keep `noto-fonts-cjk` optional to avoid ~300 MB ISO bloat.)* |
| `nwg-look` | Official | Standalone GTK3/GTK4 theme, icon, font, and cursor configurator (advanced fallback alongside `kanso-settings`). |
| `qt6ct`, `qt5ct` | Official | Configures Qt app appearance without KDE System Settings. |
| `kvantum`, `kvantum-qt5` | Official | SVG theme engine running custom `KansoAcrylicDark` (default) & `KansoAcrylicLight` themes (`translucent_windows=true`, Kvantum `blurring=false` so Wayfire handles real Acrylic blur). |

### System Settings, Maintenance & Diagnostics
| Package | Source | Purpose & Notes |
| :--- | :--- | :--- |
| `kanso-settings` | Custom Repo (GTK3 / Rust) | Unified Kanso Settings hub with native **System Updates** (release notes, disk/ESP space check, `pacman -Syu` + `snap-pac` snapshots), **Appearance & Acrylic** (Dark/Light toggle, system-wide UI/monospace font selector, live blur/noise/vibrancy/tint sliders, `pixdecor` corners, presets, wallpaper), **Sound** (native `libpulse` audio control center replacing `pavucontrol`), and **Bluetooth** (BlueZ), plus sidebar links to remaining standalone tools (`nm-connection-editor`, `wcm`, `btrfs-assistant`). |
| `paru` | Custom Repo (Pinned Upstream) | Optional end-user Rust AUR helper built directly from pinned GitHub releases (`packages/paru/`); Kanso OS itself does not depend on the AUR. |
| `snapper`, `snap-pac`, `btrfs-assistant` | Official | Automatic pre/post Btrfs snapshots on every `pacman` upgrade + GUI rollback tool. *(Paired with `limine-snapper-sync` when/if transitioning to Limine.)* |
| `pacman-contrib` | Official | Provides `paccache.timer` to auto-prune old package caches. |
| `reflector` *(Optional / Rolling Only)* | Official | Only used if opting into live rolling Arch mirrors; **disabled under the staged-snapshot model** so it does not overwrite `kanso-mirrorlist`. |
| `fwupd` | Official | UEFI, NVMe, and peripheral firmware updates via `fwupdmgr`. |
| `btop`, `ncdu` | Official | Terminal system resource monitor and disk usage analyzer. |

### Proprietary Software Compatibility (`.deb` / `.rpm` Mitigation)
| Package | Source | Purpose & Notes |
| :--- | :--- | :--- |
| `distrobox` & `podman` | Official | Runs Ubuntu/Fedora containers with NVIDIA passthrough (`distrobox create --nvidia`) to install vendor `.deb`/`.rpm` apps and export them to the host launcher. |
| `flatpak` + `kanso-flatpak` | Official + Custom Repo | Sandboxed fallback for proprietary desktop apps, paired with Kanso's native Acrylic MIME/URI installer & `.flatpak` Thunar thumbnailer (`apps/kanso-flatpak/`). |
| `steam-devices` | Official (`[multilib]`) | Static `udev` rules granting user `uaccess` permissions for gamepads, Steam Input, and VR hardware so Flatpak Steam and native Steam work out of the box without permissions warnings. |
| `kanso-appimage` + `fuse2`/`fuse3` | Custom Repo + Official | Native Acrylic AppImage inspector, desktop integrator, Thunar thumbnailer, and auto-prune systemd user unit (`apps/kanso-appimage/`). |
| `webkitgtk-6.0` & `webkit2gtk-4.1` | Official | System WebKitGTK runtimes (GTK 4 + GTK 3) so standalone binaries and AppImages with embedded WebViews (e.g., Telegram Desktop Mini Apps, Tauri apps) work out of the box with zero GNOME/KDE bleed. |
| `qt5-wayland`, `libayatana-appindicator` | Official | Native Qt 5 Wayland clients and Ayatana tray icons. Qt 6 already ships its client plugin in `qt6-base`. |
| `gst-plugins-base`, `gst-plugins-good`, `gst-plugins-bad`, `gst-libav` | Official | Media playback in WebKitGTK and other GStreamer applications. |
| `7zip`, `zip`, `unzip`, `unrar`, `gvfs-afc`, `gvfs-gphoto2` | Official | Archive tools for Xarchiver and scripts, plus iOS device and camera access in Thunar. |

### Desktop compatibility follow-ups

- [ ] **GPU selection.** The ISO includes `intel-media-driver`, `lib32-mesa`, `lib32-vulkan-icd-loader`, `lib32-vulkan-intel` and `lib32-vulkan-radeon` by default. Extend the Calamares GPU job to retain drivers for all detected GPUs, test hybrid systems and keep a safe fallback when detection fails.
- [ ] **Printing.** Evaluate `cups` and `cups-filters` together with service activation, USB and network printer discovery, and printer management in Kanso Settings. Verify a test page on each connection type before enabling printing by default.
- [ ] **Spellchecking.** The ISO includes `hunspell-en_us`. Map the installer language to available offline dictionaries, define fallback behavior for unsupported locales and verify spellchecking in LibreOffice and WebKitGTK.

---

## 3. Custom Live ISO & GUI Installer Architecture

### Delivery Model: Offline ISO + On-ISO Local Repo
* **ISO Builder:** A custom UEFI-only (`x86_64`) `archiso` profile (based on Arch's `releng`) builds a single bootable live ISO containing the complete, pre-configured Kanso OS Acrylic Wayfire system as a compressed SquashFS (or EROFS) image—frozen to the latest stable official Arch packages (including `nvidia-open-dkms`, `nvidia-utils`, and `mesa`) from the build's active snapshot date.
* **Live Environment & Boot Entries:**
  * **Default Boot Entry:** Includes both `nvidia-open-dkms` + `nvidia-utils` and `mesa` so AMD, Intel, VirtualBox, and modern Turing+ NVIDIA GPUs all boot automatically with official drivers and hardware-accelerated Wayfire Acrylic blur.
  * **Fallback / Legacy NVIDIA Boot Entry:** Appends `module_blacklist=nvidia,nvidia_modeset,nvidia_uvm,nvidia_drm` to the kernel command line so pre-Turing NVIDIA GPUs (GTX 900/1000) or troubleshooting scenarios fall back cleanly to `nouveau` / software rendering.
  * Autologins (`kanso` live user) via `greetd` (`initial_session`) directly into the Acrylic Wayfire desktop with a prominent **"Install Kanso OS"** launcher that invokes Calamares.
* **Embedded Local Repository (`/opt/kanso-local`):** Pre-compiled `.pkg.tar.zst` archives—including patched `wayfire`, `pixdecor`, `sfwbar`, `thunar`, `satty`, `slurp`, `xdg-desktop-portal`, pinned upstream packages (`paru`, `xfce-polkit`, `phinger-cursors`, `ttf-google-sans`, `ttf-google-sans-flex`, `ttf-google-sans-code`, `ttf-plus-jakarta-sans`, `ttf-geist`, `ttf-outfit`, live-only `calamares`), `kanso-*` packages, and future optional bundles—are built strictly from official upstream sources (zero AUR) and stored in a local Pacman repository on the ISO so installation works **100% offline** with no compilation step.

### Calamares Installation Flow (v1 MVP)
Calamares runs strictly in the live session and drives a deterministic offline deployment pipeline using **standard built-in UI pages only** in v1 (no custom QML pages until v2+):

1. **Welcome & Environment Check (`welcome`):** Language selection plus automatic checks for UEFI boot (UEFI-only target), disk space, and power.
2. **Region & Input (`locale`, `keyboard`):** Timezone, system locale, number/date format, and keyboard layout.
3. **Storage & Encryption (`partition`):** Guided erase/replace/dual-boot/manual partitioning defaulting to a **2 GB FAT32 EFI System Partition (ESP)** and Btrfs root with `snapper`-ready subvolumes (`@`, `@home`, `@log`, `@pkg`, `@.snapshots`), plus optional LUKS2 full-disk encryption. *(The 2 GB ESP keeps future UKIs or an experimental swap from `systemd-boot` to Limine seamless without altering the partitioning scheme.)*
4. **Account Setup (`users`):** Primary user, hostname, password, and `wheel`/sudo setup. Copies `/etc/skel` from `kanso-desktop-config` automatically so the new user's home directory is pre-configured on first login.
5. **Offline System Unpack (`unpackfs`):** Extracts the live rootfs directly onto the newly partitioned Btrfs subvolumes.
6. **Target Configuration (`fstab`, `machineid`, `localecfg`, `luksbootkeyfile`, `users`, custom `greetd` & hardware jobs):**
   * Writes target `/etc/fstab` and configures LUKS2 unlock hooks.
   * Replaces the live autologin `/etc/greetd/config.toml` with the installed `greetd-regreet` (minimal `wayfire` greeter session) configuration.
   * **Automatic GPU Hardware Job (`lspci`):**
     * If a modern Turing+ NVIDIA GPU is detected: keeps `nvidia-open-dkms`, `nvidia-utils`, `lib32-nvidia-utils`, and `libva-nvidia-driver`, configures `LIBVA_DRIVER_NAME=nvidia`, and enables `nvidia-suspend.service`, `nvidia-hibernate.service`, and `nvidia-resume.service`.
     * If no modern NVIDIA GPU is present (AMD, Intel, or VM): removes `nvidia-open-dkms`, `nvidia-utils`, `lib32-nvidia-utils`, and `libva-nvidia-driver` via `pacman -Rns`, leaving a lean official `mesa` / `vulkan-radeon` / `vulkan-intel` stack.
   * Enables standard system timers and services (`NetworkManager`, `bluetooth`, `power-profiles-daemon`, `greetd`, `paccache.timer`; `reflector.timer` is intentionally **not** enabled so it never overwrites `kanso-mirrorlist`).
7. **Live-Only Cleanup (`packages` + `shellprocess`):** Removes `calamares`, `kpmcore`, `archiso` scripts/hooks, the live `kanso` user, and `/opt/kanso-local` from the target chroot (`pacman -Rns`) so **zero Qt/KDE installer dependencies or live artifacts remain** on the installed OS.
8. **Initramfs, Snapshots & Bootloader (`initcpiocfg`, `initcpio`, `bootloader`):** Rebuilds `mkinitcpio` for `linux` and `linux-lts`, installs `systemd-boot` entries onto the 2 GB ESP, and initializes the baseline `snapper` root configuration.

#### Deferred to v2+: Custom QML Option Pages
Once the v1 ISO builds, boots, and installs reliably, Calamares's declarative `packagechooser` / `packagechooserq` (QML) pages and Python/shell jobs can be slotted in without altering the core install pipeline:
* **Shell Component Presets:** Optional alternatives to the v1 defaults (`sfwbar` vs. `waybar`, `kanso-launcher` vs. `fuzzel`, `kanso-notifications` vs. `mako`).
* **Acrylic Visual Presets:** Subtle / Standard / Vivid / Performance (blur disabled) `wayfire.ini` templates.
* **Optional Software Bundles:** Office (`libreoffice-fresh`), Gaming (`[multilib]` + 32-bit libs), or Container/Sandbox fallback (`distrobox`, `podman`, `flatpak`).
* **Legacy GPU Driver Support:** Optional pre-Turing NVIDIA support (`nvidia-580xx-dkms` [AUR]) if needed later.

### Pre-Configured System Packaging (`kanso-desktop-config`, `kanso-mirrorlist`, `kanso-repo-config`)

See [Desktop session reliability](session-reliability.md) for private test sessions, shared daemon socket ownership, document portal recovery, launcher diagnostics and `kanso-doctor` checks.

Instead of asking users to copy dotfiles or hand-edit `pacman.conf` after install, all default configuration lives in versioned Pacman packages installed into the ISO image:
* `kanso-desktop-config` (`/etc/skel/.config/` & `/etc/`): `wayfire.ini` (Acrylic blur, `pixdecor` right-side `min/max/close`, all Windows-style keybinds exposed in `wcm`), panel (`sfwbar`), greeter (`regreet` + minimal `wayfire` greeter config), terminal (`foot`, planned to be replaced by a custom Kanso terminal), Thunar defaults (`Thunar/uca.xml` "Open Terminal Here" restricted to folders and empty space, opening inside the clicked folder via `--working-directory %f`, plus `xfce4/helpers.rc` `TerminalEmulator=foot`), dual Dark (default) & Light Acrylic theme assets (`kanso/tokens-{dark,light}.css`, `kanso/typography.css`, `kanso/extruded.css`, `kanso/geometry.css`, `gtk-3.0/gtk.css`, `gtk-4.0/gtk.css`, `KansoAcrylicDark`/`KansoAcrylicLight` Kvantum themes, `Kanso-Dark`/`Kanso-Light` icon wrapper, `kanso-theme-toggle` switcher), `qt6ct`/`qt5ct`, `xdg-desktop-portal/portals.conf`, `greetd` installed template, `snapper` config, `systemd/user/` session units (`kanso-session.target`), and environment defaults (`SAL_USE_VCLPLUGIN=gtk3`, `MOZ_ENABLE_WAYLAND=1`, Wayland hints).
* `kanso-repo-config` & `kanso-mirrorlist`: Configure `pacman.conf` (`[kanso]` prioritized above `[extra]`, `[multilib]` ready, color/parallel downloads) and point Pacman at the active staged snapshot mirrors.

---

## 4. Update Infrastructure & AI-Audited Release Pipeline

### Core Architecture: Staged Snapshots (No Partial Upgrades, No Reinstalls)
On Arch Linux, cherry-picking individual packages from live rolling repos onto an older base breaks shared library (SONAME) compatibility (`glibc`, `openssl`, `wlroots`, `icu`). To deliver **steady general updates**, **fast security patches**, and **zero-reinstall GUI upgrades** without breaking installed systems, Kanso OS uses a **Staged Snapshot + Hosted Repo** model rolled out across two phases.

### Phase 1: Personal / Development Stage *(Build Now — Lean & Low Cost)*
Establishes all zero-reinstall abstractions immediately while keeping hosting free and maintenance light:

1. **Package-Managed Repos & Mirrors (`kanso-mirrorlist`, `kanso-repo-config`):**
   * All repo definitions and mirrorlists live in versioned packages rather than hardcoded ISO files. Moving from personal dev URLs to a public CDN later is a normal `pacman` update—no reinstalls required.
2. **GitHub-Hosted `[kanso]` Custom Repo (~50–200 MB):**
   * Host *only* self-maintained custom and pinned upstream binaries—patched `wayfire`, `wayfire-plugins-extra`, `pixdecor`, `sfwbar`, `thunar`, `satty`, `slurp`, `xdg-desktop-portal`, `paru`, `xfce-polkit`, `phinger-cursors`, `ttf-google-sans`, `ttf-google-sans-flex`, `ttf-google-sans-code`, `ttf-plus-jakarta-sans`, `ttf-geist`, `ttf-outfit`, `kanso-*` config/app packages (and `limine-snapper-sync` when adopted)—on **GitHub (GitHub Releases / GitHub Pages)** with zero AUR build dependency.
   * List `[kanso]` **above `[extra]`** in `pacman.conf` so `pacman -Syu` never overwrites patched `wayfire` with upstream Arch's unpatched package.
3. **Date-Pinned Arch Linux Archive (ALA) for Staged Snapshots (\$0 Mirror):**
   * Point `kanso-mirrorlist` at a frozen Arch Linux Archive date (`https://archive.archlinux.org/repos/YYYY/MM/DD/$repo/os/$arch`).
   * On a steady cadence (e.g., every 2–4 weeks, or earlier for critical CVEs), bump the pinned date, rebuild `wayfire` + `pixdecor` against that exact snapshot, verify in a VM, and publish updated `[kanso]` + `kanso-mirrorlist` packages to GitHub.
   * *Scope note:* ALA is rate-limited and strictly for personal / small-tester development—not public distribution.
4. **Local VM Smoke-Test Script (Deterministic Hard Gate):**
   * Before publishing a snapshot bump, run a local script that clones a VirtualBox/QEMU VM running release `N-1`, upgrades via `pacman -Syu` against the candidate ALA date + `[kanso]`, reboots, and checks: `greetd` → Wayfire starts cleanly, Acrylic GLSL shader compiles without errors, zero failed `systemd` units, and zero broken shared libs (`checkrebuild`).
   * See the [update runbook](update-runbook.md) for the available read-only candidate review and remaining release checks.
5. **On-Demand AI Audit CLI:**
   * A lightweight local script invoked prior to bumping a snapshot. It ingests Arch News RSS, Arch Security Advisories (ASAs/CVEs), and `pacman -Qu` / changelog diffs, using an LLM to:
     * Classify urgency (**Critical Security** vs. **Routine/Feature**).
     * Flag potential breakage (`wlroots`/`wayfire` ABI changes, `nvidia`/kernel regressions, `.pacnew` or `wayfire.ini` deprecations, manual Arch interventions).
     * Draft concise, human-readable release notes for the Updates page in `kanso-settings`.
6. **Unified Settings Hub — Updates Module (`kanso-settings` MVP):**
   * The **System Updates** page inside `kanso-settings` (standalone GTK3/Rust hub, zero GNOME/KDE deps; deep-linkable via `kanso-settings --page updates`) checks for updates, verifies free root/ESP space, displays release notes, runs `pacman -Syu` (with `snap-pac` automatically creating pre/post Btrfs rollback snapshots), and prompts for reboot when kernel, NVIDIA, or Wayfire packages change.

### Phase 2: Public Release Stage *(Add Only When Going Public)*
Graduates the exact same client architecture to public scale, faster security SLAs, and automated gating without requiring users to reinstall:

1. **Self-Hosted Staged Arch Mirrors (`testing` → `stable`):**
   * Replace Arch Linux Archive with self-hosted mirrored snapshots of Arch's `core`, `extra`, and `multilib` (~80–120 GB) on zero-egress object storage/CDN (e.g., Cloudflare R2) with atomic branch promotion and an opt-in `testing` channel for real-world hardware validation before `stable` release.
2. **Fast-Track `[kanso-security]` Overlay:**
   * Automated watcher on Arch Security Advisories (ASAs/CVEs) that rebuilds critical security fixes (`linux`, browsers, `openssl`, `sudo`, `nvidia`, etc.) **against the frozen `stable` snapshot's libraries** and pushes them within 24–48 hours—giving users timely security patches without waiting for the scheduled monthly batch. *(Core ABI security updates like `glibc` trigger an accelerated full-snapshot promotion.)*
3. **Automated CI/CD Release Gate + AI Triage Loop:**
   * Run clean-chroot package builds and `N-1 → N` VM upgrade smoke tests automatically in CI.
   * **Fail-closed gating:** If any build or VM assertion fails, promotion is blocked and the AI agent analyzes build/journal/Wayfire logs to diagnose the regression and open an issue or draft patch/config migration for human review and approval.
4. **Signed Trust Chain & Release Metadata:**
   * Introduce `kanso-keyring` with dedicated GPG signing keys (offline master key + CI signing subkey) signing all packages and repo databases.
   * Serve a signed JSON release manifest consumed by `kanso-settings` (Updates page) to clearly separate **"Security Update"** vs. **"Scheduled System Update"** with curated changelogs and minimum free-space guards.
5. **Non-Destructive User Config Migrations:**
   * Include a versioned migration runner triggered by `kanso-desktop-config` upgrades so breaking config syntax changes (e.g., renamed `wayfire.ini` or `sfwbar` keys) migrate cleanly without clobbering user customizations.
6. **Boot-Menu Btrfs Snapshot Rollback & Optional Secure Boot:**
   * Transition the bootloader on the existing **2 GB ESP** from `systemd-boot` to **Limine + `limine-snapper-sync` + `limine-mkinitcpio-hook` + `btrfs-overlayfs`** so any user hitting a hardware-specific driver regression can pick the pre-update snapshot (with matching kernel/modules) directly from the boot menu and restore via `btrfs-assistant`.
   * Optionally add **Secure Boot** support (`sbctl` or signed shim) if public dual-boot demand warrants it.

---

## 5. Patching & Customization Plan

### Mandatory Patch: Wayfire Acrylic Shader
Stock Wayfire provides multi-pass Kawase blur (`method = kawase`), window opacity (`alpha`), and saturation/brightness (`obs`), but **lacks native noise grain, contrast curve, and vibrancy shaders**.

* **Target Files:** `plugins/blur/blur-base.cpp` and `metadata/blur.xml` inside the `wayfire` source tree.
* **Modification Scope:** Extend the native-resolution `blur_blend_fragment_shader` (on `target_fb`, avoiding half/third-res downsampled blur FBO artifacts and partial-damage origin shifts) and expose live-configurable `wayfire.ini` plugin options (`noise_strength`, `vibrancy`, `contrast`, `tint_color`, `tint_alpha`) so both `kanso-settings` (Appearance page) and `wcm` can adjust Acrylic parameters in real time without recompiling Wayfire:
  1. **Vibrancy pass:** Boost saturation selectively on muted colors without clipping already-saturated pixels.
  2. **Contrast & tint curve:** Subtle luminosity/contrast adjustment and configurable acrylic tint overlay.
  3. **Procedural noise grain:** Lightweight screen-space hash noise blended at configurable opacity (~1.5%–3% default) to eliminate color banding and reproduce the Windows Acrylic frosted texture.
* **Distro Packaging Workflow:**
  * Maintain Arch's official `wayfire` PKGBUILD (`pkgctl repo clone --protocol=https wayfire`) under `packages/wayfire/` in the Kanso OS monorepo.
  * Keep the shader diff as a standalone `.patch` file applied in `prepare()`.
  * Build cleanly in a chroot (`pkgctl build` / `makepkg`) inside the Arch build VM against the active staged snapshot and publish the resulting `.pkg.tar.zst` into both `[kanso-local]` (for offline ISO builds) and the GitHub-hosted `[kanso]` repo (above `[extra]`) so end users receive ABI-matched updates out of the box.

### Global Acrylic Configuration (`wayfire.ini`)
* Enable `blur` with `method = kawase` and `blur_by_default = type is "toplevel" | type is "unmanaged" | app_id is "kanso-launcher" | app_id is "kanso-switcher" | app_id is "sfwbar-preview" | app_id is "sfwbar-tooltip"`.
* Configure `window-rules` + `alpha` to enforce a baseline opacity (e.g., `0.85`–`0.90`) across standard windows while explicitly exempting fullscreen applications, video players (`mpv`), and games so media and performance are unaffected.

### Acrylic Context Menus, Popups & Tracked Tradeoffs
The following describes the desktop toolkit themes. For Kanso's own GTK3
controls, see [native menus and dialogs](design-system.md#menus-and-dialogs).

Wayfire supplies Kawase blur, vibrancy, contrast, tint and noise behind
Wayland `xdg_popup` and shell surfaces. The [acrylic patch](../packages/wayfire/acrylic-kawase.patch)
clips blur to `wlr_xdg_surface.geometry` to exclude client shadow margins.
GTK paints [floating command menus](design-system.md#floating-command-menus)
with `@kanso_bg_menu`, derived from the per-mode `@kanso_bg_popover`.
Settings resolves the fill and live shell outline. Launcher uses native
`GtkMenu` surfaces for context and power menus so Wayfire can blur the grid
behind them without stacking translucent fills.

**Tracked Tradeoffs & Known Platform Limitations:**
* **Electron & Chromium apps *(Antigravity, VS Code, Discord, Obsidian, Chromium)*:** Native `Menu.popup()` menus render via Chromium Views/Skia as opaque (`alpha = 1.0`) `xdg_popup` surfaces and ignore `gtk.css` / `tokens.css` / Kvantum; in-window HTML/CSS menus use the app's own CSS. Because `1.0 - wp.a = 0`, Wayfire cannot show blur or noise behind them without dimming the entire window's text.
* **Firefox / Thunderbird (Gecko):** Gecko paints opaque XUL `menupopup` surfaces by default; translucent menus would require fragile per-profile `userChrome.css` overrides outside system token sync, so Firefox menus remain app-styled.
* **Third-party GTK3 `GtkPopover` widgets:** GTK3 draws `GtkPopover` inside the parent window's single surface (unlike GTK3 `GtkMenu` and GTK4 `GtkPopover`, which create standalone `xdg_popup` surfaces). Wayfire cannot blur parent widgets behind an in-window GTK3 `GtkPopover`, and double-compositing raises effective opacity; Kanso's own `kanso-launcher` avoids this by using `GtkMenu`.
* **Sandboxed, custom-toolkit & XWayland (`type is "x-or"`) apps *(Flatpak without host CSS access, `libadwaita`, Steam, Wine/Proton, Blender, SDL/games, legacy X11)*:** Draw opaque/custom menus or mix helper overlays under `x-or`; intentionally excluded from compositor popup blur to prevent frosted artifacts on non-menu overlays.
* **Popup chrome** applies separately from `pixdecor`, which decorates only toplevel windows. GTK uses the shared two-layer menu shadow. Settings supplies the shell radius through `geometry.css`. Kvantum rounds the menu fill to whole percentages (70% Dark, 95% Light by default) and keeps its own shadow-free SVG frame.
* **Broad `type is "unmanaged"` matching:** Wayland context menus, dropdowns, and tooltips share `type is "unmanaged"`; all translucent Wayland popups receive Acrylic blur, so third-party popups with unusual CSD padding should be monitored for clipping edge cases.
* **Qt / Kvantum maintenance & reload semantics:** Qt menus require custom Kvantum SVG assets (`KansoAcrylicDark.svg` / `KansoAcrylicLight.svg`) for the rounded border and `2px` top light bevel, and `.kvconfig` opacity sync (`reduce_menu_opacity`) only takes effect in newly launched Qt apps rather than hot-reloading already-running Qt processes.

### Dual-Mode Theming (Dark Default + Light Mode)
Both **Dark** (default) and **Light** modes are first-class, maintained together inside `kanso-desktop-config`:
* **GTK3 and GTK4 overlays** keep the upstream `adw-gtk-theme` intact. The [live theme wrappers](../configs/skel/.local/share/themes/) load the [shared palette and overlays](design-system.md#color-and-materials) so mode, accent and geometry changes can reach running apps.
* **Qt5/Qt6 Kvantum Parity:** Ship two Kvantum themes (`KansoAcrylicDark` and `KansoAcrylicLight`) with custom SVG assets (`KansoAcrylicDark.svg` / `KansoAcrylicLight.svg`) providing `10px` rounded corners, `@kanso_outline` borders, and `2px` inset top specular light bevels on `QMenu`s (`menu_shadow_depth=0`, Kvantum `blurring=false`, `popup_blurring=false` so Wayfire renders unified Kawase + noise Acrylic blur), with user-local `.kvconfig` opacity (`reduce_window_opacity` / `reduce_menu_opacity`) synced from `kanso-settings`.
* **Atomic Mode Switcher (`kanso-theme-toggle`):** Packaged in `kanso-desktop-config` (accessible from the panel/launcher) to switch Dark ↔ Light cleanly in one action across:
  * GTK3/GTK4 theme (`adw-gtk3-dark` ↔ `adw-gtk3`) and `gtk.css` overlay variant.
  * `xdg-desktop-portal-gtk` `color-scheme` (`prefer-dark` ↔ `prefer-light` via `gsettings`) so Firefox, Electron apps, and Flatpaks follow automatically.
  * `qt5ct`/`qt6ct` + Kvantum (`KansoAcrylicDark` ↔ `KansoAcrylicLight`).
  * Icon wrapper variant (`Kanso-Dark` ↔ `Kanso-Light` configured in `configs/icons/theme.toml`, inheriting `Papirus-Dark` / `Papirus-Light` monochrome symbolic/tray and app icons).
  * Desktop shell palettes (`sfwbar`, `kanso-launcher`, `kanso-notifications`, `kanso-volume`, `kanso-calendar`, `kanso-switcher`, `kanso-window-menu`, `kanso-share-picker`, `foot`, `hyprlock`, and `pixdecor` titlebar/border colors).

### Window Chrome & Default Keybindings (GUI-Rebindable)
* **Window Decorations (`pixdecor`):** Configured with Windows-style right-side button layout (`minimize / maximize / close`), clean rounded corners, and Dark/Light Acrylic-matched titlebar chrome.
* **Single Source of Truth for GUI Rebinding:** **All** default Kanso OS keybindings are defined strictly inside `wayfire.ini` (via Wayfire's native plugin bindings and `[command]` entries—no scattered external hotkey daemons). As a result, **100% of default keybindings are listed, inspectable, and rebindable in GUI via `wcm`** (Wayfire Config Manager).

| Default Shortcut | Action | Wayfire Plugin / Command (`wcm`) |
| :--- | :--- | :--- |
| `Super` *(tap)* | Open App Launcher | `[command]` → `kanso-launcher toggle` |
| `Alt + Tab` / `Alt + Shift + Tab` | Switch Windows (Forward / Backward) | `[command]` → `kanso-switcher next` / `kanso-switcher prev` |
| `Alt + F4` / `Super + Q` | Close Active Window | `[core]` (`close_top_view`) |
| `Super + Shift + Q` | Force-Close / Kill Focused App | `[command]` → `kanso-kill-app` |
| `Super + D` | Show / Toggle Desktop | `wm-actions` (`toggle_showdesktop`) |
| `Super + E` | Open File Manager | `[command]` → `thunar` |
| `Super + L` | Lock Screen | `[command]` → `kanso-lock` |
| `Super + V` *(planned)* | Clipboard History Picker | Planned `kanso-launcher show --mode clipboard` milestone |
| `Super + N` | Toggle Notification Center | `[command]` → `kanso-notifications toggle` |
| `Super + T` / `Ctrl + Alt + T` | Open Terminal | `[command]` → `foot` |
| `Super + Up` | Maximize / Restore Window | `wm-actions` (`toggle_maximize`) |
| `Super + Down` | Unmaximize / Minimize Window | `wm-actions` (`minimize`) |
| `Super + Left` / `Super + Right` | Snap Window Left / Right Half | `grid` (`slot_l` / `slot_r`) |
| `Super + Tab` / `Super + Shift + Tab` | Window Overview Mosaic (Current / All Workspaces) | `scale` (`toggle` / `toggle_all`) |
| `Super + Esc` | Workspace Overview | `expo` (`toggle`) |
| `Super + G` | Open or close Kanso Media | `[command]` → `kanso-media toggle` |
| `Super + Alt + G` | Save replay with the last chosen sources and duration | `[command]` → `kanso-media save` |
| `Super + Alt + R` | Start or stop recording | `[command]` → `kanso-media record` |
| `Super + Shift + M` | Toggle microphone mute | `[command]` → `kanso-media mic-mute` |
| `Ctrl + Print` | Region Screenshot to Clipboard (click notice for Satty) | `[command]` → `kanso-screenshot region` |
| `Print` | Full-Screen Screenshot to Clipboard (click notice for Satty) | `[command]` → `kanso-screenshot full` |
| `Ctrl + Shift + Esc` | Open System Monitor | `[command]` → `foot -e btop` |
| `XF86AudioRaiseVolume` / `Lower` / `Mute` / `MicMute` | Volume Up / Down / Mute / Mic Mute (with live taskbar volume OSD & `sound.ini` over-amplification) | `[command]` → `kanso-media-key vol-*` / `mic-mute` |
| `XF86AudioPlay` / `Pause` / `Next` / `Prev` / `Stop` / `Forward` / `Rewind` | MPRIS Media Playback Controls (`playerctl` + `mpv-mpris`, active on lock screen) | `[command]` → `kanso-media-key play-pause` / `next` / `prev` / `stop` / `seek-*` |
| `XF86MonBrightnessUp` / `Down`, `XF86KbdBrightness*` | Display & Keyboard Backlight Controls | `[command]` → `kanso-media-key bright-*` / `kbd-bright-*` |
| `XF86Calculator` / `WWW` / `HomePage` / `Explorer` / `Search` / `Tools` / `ScreenSaver` / `Calendar` | Hardware / `Fn` Consumer App & Utility Keys | `[command]` → `galculator`, `kanso-media-key open-*`, `thunar`, `kanso-settings`, `kanso-launcher`, `kanso-calendar`, `kanso-lock` |

The global **Play/Pause** key pauses one playing source per press. When
several MPRIS players report playback, the key favors those with running,
unmuted audio streams at nonzero volume. Track titles can distinguish
sessions from the same app. If the audio server is unavailable, selection
uses MPRIS status and the last successful target. A failed pause can try
another playing source but never starts a paused one on the same press.
Once a playing source changes to Paused or Stopped, that press cannot
pause another app. Audio outputs can stay open briefly after pausing.
Among apps with active audio, a player reporting playback takes precedence
over a paused controller with a conflicting title.
The key also considers a paused player when its only active audio stream
identifies a different track and the app exposes just one controller.
Once no playing source remains, the key resumes the last successfully
controlled paused source when available. If a player accepts Play but
stays paused, the next press checks for a delayed start before trying the
next paused source. One press never sends a second Play after an accepted
request.

**Now Playing** has its own taskbar panel. Hover for a preview or click to
keep it open. Right-click the widget or use the taskbar’s Now Playing submenu
to configure visibility, animation, hover (on by default) and click-only mode.
Click-only suppresses hover and media-key previews. Disabling the widget
removes playback feedback without changing media shortcuts or the compact
speaker percentage. Preferences live in `~/.config/sfwbar/media.ini`.

The panel stacks one row per playing or paused MPRIS player and scrolls
after three rows. Each row shows the track above a muted app and artist
line. The round button controls only that player and uses the accent for
Pause and a neutral fill for Play. The wave stays on the taskbar. Browser
tabs can appear separately only when the browser exposes separate players.
For any app with one player and one identifiable active media stream, the
panel uses the stream title if the player reports a different track. It
omits the unrelated artist. Generic stream labels, paths, URLs, notification
sounds and ambiguous matches leave the player's metadata in place.
The row and keyboard helper send an explicit Pause for a conflicting title
and check whether the stream actually paused. If the player cannot pause
the stream, the helper directs the user to the app. If Firefox still
reports playing the same identifiable track, the helper retries Pause
once. When a paused Firefox controller matches an idle
stream and another named tab keeps playing, the helper releases the paused
controller with MPRIS Stop. It pauses the new target only after its title
matches the running tab.
Telegram Desktop sessions show the app name without the account suffix.
Rows from the same app share volume. Each slider displays the highest volume of the matching
writable PulseAudio playback streams and sets them to the chosen percentage,
preserving channel balance. The volume line collapses without a writable
match and returns when one appears, independently of playback state. Every system
volume shortcut continues to use the same percentage display as the wheel.

### High-Value Fork & Customization Targets (Userland)
These modular userland components are clean to theme, extend, or fork independently:
* **Panel:** `sfwbar` (modular C/GTK3 widget architecture, ideal for custom Windows-style taskbar behavior).
* **Launcher:** `kanso-launcher` (`apps/kanso-launcher/`, Rust + GTK3 + `gtk-layer-shell`, taskbar-attached Start menu; see `apps/kanso-launcher/SPEC.md` for full roadmap).
* **Notifications:** `kanso-notifications` (`apps/kanso-notifications/`, Rust + GTK3 + `gtk-layer-shell`, Acrylic toast overlay & Notification Center).
* **Decorations:** `pixdecor` (isolated Wayfire plugin; ideal if you want custom Acrylic titlebar geometry or button behavior).

---

## 6. Custom Software Registry & Goals

All Kanso-owned applications, patches, and tools are tracked explicitly with clear scope boundaries, zero-DE-bloat constraints, and headless testability. Every standalone app lives under `apps/<name>/` (with a matching `packages/<name>/PKGBUILD` and a concise `SPEC.md` defining goals, non-goals, and acceptance criteria) and progresses through four tracked stages: **Planned → MVP → Hardened → Public**.

### Custom Software Tracking Matrix
| Component | Stack | Monorepo Path | Target Phase | Core Goal | Automated Verification Contract |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **`wayfire` (Acrylic + Capture Patches)** | C++ / GLSL patches | `packages/wayfire/` | v1 MVP | Real Kawase blur + live-tunable noise grain, vibrancy, contrast, and tint exposed via `blur.xml` / `wayfire.ini` (`acrylic-kawase.patch`), plus temporary `ext-foreign-toplevel-image-capture-source-v1` bridge in `plugins/protocols/ext-toplevel.cpp` (`ext-toplevel-capture.patch`, **rework/drop once upstream Wayfire ships native per-toplevel capture**). | Clean chroot build + shader compile check + `meson test` + headless Wayfire protocol/capture check. |
| **`sfwbar` (Live DND + Hover Previews)** | C / GTK3 patches | `packages/sfwbar/` | v1 MVP | Wayland drag-and-drop fix with immediate live drag-reordering (`taskbar-dnd.patch`) and live graphical hover window previews via standard `ext-foreign-toplevel-list-v1` + `ext-image-capture-source-v1` + `ext-image-copy-capture-v1` (`window-previews.patch`, **rework/drop if upstream `sfwbar` adds native live hover previews / Wayland DND**). | Clean build + `check-pkg-deps.sh` zero-DE audit + live Wayfire hover/capture test. |
| **`kanso-desktop-config` + `kanso-theme-toggle`** | Configs + Python/Bash CLI | `configs/` + `packages/kanso-desktop-config/` | v1 MVP | Turnkey `/etc/skel` & `/etc/` defaults, dual Dark/Light Acrylic themes, `Kanso-Dark`/`Kanso-Light` icon wrapper, `systemd/user/` session supervision (`kanso-session.target`), `wcm`-editable keybinds, and atomic Dark ↔ Light mode switching. | INI/CSS/YAML/TOML syntax lints + `--dry-run` theme switch & contract tests. |
| **`kanso-launcher`** | Rust + GTK3 + `gtk-layer-shell` | `apps/kanso-launcher/` | v1 MVP | Taskbar-attached Acrylic app launcher with pinning, context menus and [configurable search](../apps/kanso-launcher/SPEC.md#launcher-search). | Core unit tests + headless CLI checks + zero-DE `depends` audit. |
| **`kanso-notifications`** | Rust + GTK3 + `gtk-layer-shell` + GDBus | `apps/kanso-notifications/` | v1 MVP | Native Acrylic `org.freedesktop.Notifications` v1.2 daemon, floating toast overlay, and taskbar-attached Notification Center (replaces `swaync`). | Core unit tests + headless CLI checks + zero-DE `depends` audit. |
| **`kanso-switcher`** | Rust + GTK3 + `gtk-layer-shell` | `apps/kanso-switcher/` | v1 MVP | Horizontal rounded live-preview Alt+Tab window switcher. | Core unit tests + headless CLI checks + zero-DE `depends` audit. |
| **`kanso-calendar`** | Rust + GTK3 + `gtk-layer-shell` | `apps/kanso-calendar/` | v1 MVP | Taskbar-attached Acrylic calendar, plans, timer, and offline `tzdata` world clock. | Core unit tests + headless CLI checks + zero-DE `depends` audit. |
| **`kanso-window-menu`** | Rust + GTK3 + `gtk-layer-shell` | `apps/kanso-window-menu/` | v1 MVP | Acrylic window header right-click menu (Maximize/Restore, Comfort Size, Minimize, Close) via Wayfire IPC. | Core unit tests + headless CLI checks + zero-DE `depends` audit. |
| **`kanso-volume`** | Rust + GTK3 + `libpulse` | `apps/kanso-volume/` | v1 MVP | Taskbar-attached Acrylic quick volume popover (`gtk-layer-shell`) with scrollable per-app playback sliders, pinned Master volume slider, live `sfwbar` sync, and one-click link to `kanso-settings --page sound` (replacing `pavucontrol` for everyday volume control). | Pure-logic unit tests (`kanso-volume-core`) + headless `check`/`--dry-run`/`list --json` CLI checks + zero-DE `depends` audit. |
| **`kanso-audio-router`** | Rust + `libpipewire` | `apps/kanso-audio-router/` | v1 MVP | Universal multichannel PipeWire audio routing daemon, WirePlumber/PipeWire-Pulse policy manager, and diagnostics CLI. | Core unit tests + headless `check`/`--dry-run`/`diagnose --json` + zero-DE `depends` audit. |
| **`kanso-appimage` & `kanso-flatpak`** | Rust + GTK3 | `apps/kanso-appimage/`, `apps/kanso-flatpak/` | v1 MVP | Native Acrylic MIME/URI installers, integrators, and Thunar thumbnailers for AppImages and Flatpak/Flathub bundles. | Core unit tests + headless checks + zero-DE `depends` audit. |
| **`kanso-prompter` & `kanso-share-picker`** | Rust + GTK3 | `apps/kanso-prompter/`, `apps/kanso-share-picker/` | v1 MVP | D-Bus-activated GTK3 `org.gnome.keyring.SystemPrompter` for `oo7-daemon`, and Acrylic screen/window share picker for `xdg-desktop-portal-wlr`. | Core unit tests + headless checks + zero-DE `depends` audit. |
| **`kanso-media`** | Rust + GTK3 + Wayland + Wayfire plugin | [`apps/kanso-media/`](../apps/kanso-media/SPEC.md) | v1 | On-demand media overlay, independent window and display replay, recording, screenshots, sound, performance and shortcut editing. | Isolated Wayfire, FFmpeg, PipeWire, shortcut migration and ABI checks. |
| **`kanso-screenshot-freeze`** | C11 / Wayland | `packages/kanso-screenshot-freeze/` | v1 MVP | Zero-copy `wlr-screencopy` + `wlr-layer-shell` screen-freeze and region-crop helper for `kanso-screenshot`. | Clean build + `scripts/tests/test_screenshot.py` + zero-DE `depends` audit. |
| **`kanso-ui`** | Rust + GTK3 | [apps/kanso-ui/](../apps/kanso-ui/SPEC.md) | Shared library | Theme loading, focus, layout and controls used by all native GTK apps. Compiled into each package. | Workspace checks and `make test-ui-visuals`. |
| **`kanso-studio`** *(optional)* | Rust + GTK3 (`kanso-ui`) | `apps/kanso-studio/` | Dev / Optional | Interactive Kanso design-system gallery with independent preview modes and experiments (kept off default ISO). | Workspace unit/clippy tests + headless `--check`/`--dry-run`. |
| **`kanso-paint`** | Rust + GTK3 (`kanso-ui`) | [`apps/kanso-paint/`](../apps/kanso-paint/SPEC.md) | v1 | Image editing with mixed pixel and object layers, reversible filters and undo history. | Project round trips, isolated UI tests and headless `--check`/`--dry-run`. |
| **`kanso-settings`** | Rust + GTK3 | `apps/kanso-settings/` | Phase 1 Dev | Unified Kanso Settings hub with 14 native pages (**Appearance & Acrylic**, **Wallpaper**, **Fonts**, **Taskbar**, **Launcher Search**, **Workspaces**, **Displays**, **Input**, **Sound**, **Bluetooth**, **Storage & Drives**, **Language & Region**, **Time & Date**, **System Updates**), plus sidebar launchers to remaining tools (`nm-connection-editor`, `wcm`, `btrfs-assistant`, `nwg-look`, `qt6ct`/`kvantummanager`). | Pure-logic unit tests (`kanso-settings-core`) + headless `--check`/`--dry-run` CLI modes + zero-DE `depends` audit + VM upgrade smoke test. |
| **`kanso-repo-config` & `kanso-mirrorlist`** | Pacman configs | `packages/kanso-repo-config/`, `packages/kanso-mirrorlist/` | v1 MVP | Package-managed `[kanso]` repo priority and staged snapshot mirrors enabling zero-reinstall stage migration. | `pacman-conf` validation + repo priority assertion (`[kanso]` above `[extra]`). |
| **Config Migration Runner** | Rust / Python | `configs/lib/kanso-migrate-user-config.py` *(Phase 2: `apps/kanso-migrate/`)* | v1 MVP / Phase 2 | Non-destructive, value-guarded user config migrations run before Wayfire starts on `kanso-desktop-config` upgrades without clobbering user edits. | Fixture-based snapshot & idempotency tests (`scripts/tests/test_user_config_migration.py`). |
| **Pipeline & Audit Tooling** | Bash + Python | `scripts/` | v1 MVP / Dev | Unattended `build-repo.sh`, `build-iso.sh`, `smoke-test-vm.sh`, and `ai-audit.py` powering autonomous PR verification and batched releases. | `shellcheck` + `pytest`/`unittest` + dry-run pipeline validation. |

### Unified System Settings Hub (`kanso-settings`)
Rather than fragmenting Kanso's user-facing tools into disconnected mini-apps, `kanso-settings` provides a single, lightweight GTK3/Rust control center (zero GNOME/KDE deps; see `apps/kanso-settings/SPEC.md` for full specifications) with 12 shipped native pages:
* **Shipped Native Pages (Phase 1 / Stage 5):**
  1. **Appearance & Acrylic (`--page appearance`):**
     * One-click **Dark / Light** toggle (`kanso-settings theme` / `kanso-theme-toggle`) atomically across GTK3/GTK4, Kvantum, `xdg-desktop-portal-gtk` `color-scheme`, `Kanso-Dark`/`Kanso-Light` icon wrapper (`Papirus-Dark`/`Papirus-Light`), and all native shell components.
     * Independent per-mode Dark & Light material sliders for glass surface opacity, inner section opacity, Kawase blur strength/iterations/degrade, procedural noise grain, vibrancy boost, contrast curve, tint color/alpha, `pixdecor` rounded corners (coupled with 2-tier shell corner radii in `geometry.css`), shadow radius, Window & Shell Outline (with optional *Follow Window Outline*), Window Top Bevel, per-app Always Opaque & Acrylic rules, curated presets (*Subtle*, *Standard*, *Performance*), and **Reset `<Mode>` Defaults**.
  2. **Wallpaper (`--page wallpaper`):** Built-in Dark/Light backdrop tiles and custom PNG/JPEG/WebP picker synced via `awww` and `hyprlock.conf`.
  3. **Fonts (`--page fonts`):** Unified UI font + size picker (default **Google Sans**, with curated pre-installed alternatives **Plus Jakarta Sans**, **Geist**, **Outfit**, **Inter**, **Ubuntu**, **Carlito**, **DejaVu Sans**, **IBM Plex Sans**, **Noto Sans**, plus any installed font), Monospace font + size picker (default **JetBrains Mono Nerd Font**), Font Rendering presets, Subpixel Antialiasing, and FreeType Stem Weight—applied atomically across GTK3/GTK4, Qt5/Qt6, `~/.config/fontconfig/conf.d/50-kanso-settings.conf` (preserving unmanaged `~/.config/fontconfig/fonts.conf`), `~/.config/environment.d/60-kanso-fonts.conf`, `kanso/typography.css`, `foot.ini`, `hyprlock`, and `wayfire.ini` (`pixdecor`).
  4. **Taskbar (`--page taskbar`):** Native `sfwbar` edge, monitor mirroring, layer, sizing, auto-hide, grouping/hover previews, and module toggles.
  5. **Workspaces (`--page workspaces`):** Interactive Cairo workspace map, strip/grid layout, switching, Super+Tab mosaic (`scale`), Expo, touchpad `vswipe`, and workspace names.
  6. **Displays (`--page displays`):** Native `wlr-output-management` multi-monitor arrangement, resolution/refresh/scaling/VRR, Identify badges, 15s revert guard, and `kanshi` persistence (replacing `wdisplays`).
  7. **Input (`--page input`):** Mouse sensitivity, libinput acceleration curves with live Wayfire IPC velocity plot, middle-click autoscroll & primary-selection toggles, cursor size, touchpad, and keyboard repeat/NumLock.
  8. **Sound (`--page sound`, paired with `kanso-volume` & `kanso-audio-router`):** Native `libpulse` audio control center and PipeWire routing hub replacing `pavucontrol` (output/input devices & ports, live VU meters, balance/channels, multichannel output splitting, mono XLR mic extraction, RNNoise/AEC/AGC voice protection, per-app Volume Mixer & routing, card profiles, ALSA quirks, Bluetooth policy, latency presets, diagnostics, and speaker/mic self-tests).
  9. **Storage & Drives (`--page storage`):** Auto-mount & Quick Removal policy (`kanso-automount.service`), live mount/eject, and persistent `/mnt/<Name>` pinning via `kanso-storage-helper`.
  10. **Language & Region (`--page language`):** Preferred Display Languages (`locale-gen` via polkit), XKB Keyboard Layouts, Language Switching Shortcut (with release-only modifier option), and Regional Formats.
  11. **Time & Date (`--page time`):** NTP sync (`systemd-timesyncd`), searchable IANA timezone picker, manual date/time, RTC mode, and taskbar clock/calendar formatting.
  12. **System Updates (`--page updates`):** Checks staged snapshot + `[kanso]` updates, verifies free root and 2 GB ESP space, displays release notes, runs `pacman -Syu` (with `snap-pac` pre/post Btrfs snapshots), handles `archlinux-keyring` refreshes, and prompts for reboot when kernel, NVIDIA, or Wayfire packages change.
  13. **Bluetooth (`--page bluetooth`)** handles discovery, pairing, controller readiness and saved devices via BlueZ. The graphical session runs `kanso-settings bluetooth --applet` for the tray, connection notifications and pairing prompts.
* **Day-1 Unified Sidebar Launchers (Remaining Standalone Utilities):** Gives users a single "Settings" entry point by linking directly to remaining lightweight standalone utilities where not yet native: **Network** (`nm-connection-editor`), **Window Manager & Keybindings** (`wcm`), **Snapshots & Rollback** (`btrfs-assistant`), and **Advanced GTK/Qt Theming** (`nwg-look`, `qt6ct`/`kvantummanager`).
* **Planned Native Expansion (v1.2+ / Phase 2):** Incrementally add native sidebar pages for **Power & Idle** (`power-profiles-daemon` D-Bus toggle + `swayidle` dimming/lock/suspend timers), **Users / Accounts & Password Management & Default Apps**, **Clipboard / System Behavior**, and **About Kanso OS** (version, active snapshot date, kernel, GPU driver).
  * *Deferred Live Test Gate (`kanso-lock --sleep`):* Once the native Users / Accounts & Password Management UI is in place, run live end-to-end suspend/resume verification of `kanso-lock --sleep` on a passworded account (confirming `hyprlock` locks via `onLockLocked called` before suspend with no unlocked flash on resume; on passwordless dev accounts `kanso-lock` intentionally skips locking and is currently covered by automated stub tests in `scripts/tests/test_lock.py`).
* **Architecture Rule:** Keep all business logic (update checks, space guards, manifest parsing, `wayfire.ini` & `tokens.css` mutations) in a pure, headless-testable library (`kanso-settings-core`) beneath a thin GTK3 UI layer, with deep-link flags (`--page <id>`) and headless CLI modes (`kanso-settings updates --check`, `kanso-settings appearance --dry-run`) so AI agents can verify every feature without a display server.

---

## 7. Agentic Development & Autonomous Pipeline Guidelines

Kanso OS's development branch and custom software are designed to be **mostly agentically patched, maintained, and built without manual babysitting**. A feature request, bug report, or upstream patch should travel from prompt/issue → branch → verified, build-ready state autonomously.

### Two-Tier Batched Pipeline (No Full ISO Rebuild Per Commit)
Rebuilding a full multi-gigabyte `archiso` ISO on every commit is slow and noisy. Instead, work flows through **two distinct tiers**:

#### Tier 1: Autonomous Per-Feature / Per-PR Loop *(Fast — Minutes, No ISO Rebuild)*
Every feature prompt, bug fix, or upstream patch runs independently:
1. **Intake & Scoping:** Agent reads `AGENTS.md` (repo invariants) and the target component's `SPEC.md` before writing code.
2. **Isolated Implementation:** Agent works in a dedicated branch/worktree, updates code/configs/patches, adds or updates unit/integration tests, and adds a concise changelog fragment under `.changes/` (so release notes assemble automatically later).
3. **Deterministic Unattended Verification Gate:** Before opening or marking a PR build-ready, the agent must run and pass all relevant fast gates—iterating automatically on failures up to a bounded retry limit:
   * **Static & Unit Checks:** `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, `pytest`, `shellcheck`, and config/schema validators (INI/YAML/CSS/Calamares `settings.conf`).
   * **Affected-Package-Only Build:** Compiles *only* the modified package(s) in a clean Arch chroot (`pkgctl build` / `makechrootpkg`) against the pinned `snapshot.env` date.
   * **Hard Architecture Invariants:** Automated dependency-bleed check (fails immediately if any `plasma-*`, `kf6-*`, `kio`, `gnome-shell`, or `libadwaita` enters target package `depends`) and GLSL shader compile check whenever `packages/wayfire/` changes.
4. **Build-Ready Merge:** Once all Tier 1 checks pass, the PR is build-ready and merges onto `main` (dev branch) with machine-generated test proof—**gathering changes cleanly without cutting a new distro version or ISO yet**.

#### Tier 2: Batched Version Bump & Release Cut *(Scheduled or On-Demand)*
Multiple verified changes accumulate on `main` until a scheduled release cadence (e.g., biweekly/monthly), an urgent CVE, or a manual `cut-release` trigger starts the full release pipeline:
1. **Batch Aggregation & Version Bump:** Collects all `.changes/` fragments, bumps `snapshot.env` (if advancing the Arch snapshot) and affected `pkgver`/`pkgrel` values, and runs `ai-audit.py` on upstream Arch News/ASAs/changelogs.
2. **Full Repo & Single ISO Build:** Rebuilds all changed/ABI-affected packages (such as `wayfire` + `pixdecor` on a `wlroots` bump) into `[kanso-local]`, updates the dev/candidate `[kanso]` repo, and runs `mkarchiso` **once** for the entire batch.
3. **Unattended End-to-End VM Gate:** Runs `smoke-test-vm.sh` automatically across:
   * Fresh UEFI install test (Calamares offline install → reboot → `greetd-regreet` → Wayfire + Acrylic shader check + `pacman -Q` zero-KDE check).
   * `N-1 → N` in-place upgrade test (`pacman -Syu` / `kanso-settings updates --check` → reboot → zero failed `systemd` units + `checkrebuild`).
4. **Release Candidate Output:** Produces a verified ISO, updated `[kanso]` repo, release notes, and verification report. Dev builds can publish automatically; public releases pause at a single human promotion gate.

### Repository Guardrails for Zero-Babysitting Agentic Work
To keep autonomous agents reliable and prevent silent drift:
* **Root `AGENTS.md` Contract:** Machine-readable instructions at the repo root specifying locked platform decisions (`Section 0`), forbidden dependency list, code/config conventions (e.g., all keybinds in `wayfire.ini`, shared CSS tokens in `tokens.css`, pure core + thin GTK3 UI), and exact non-interactive commands to verify every directory.
* **Non-Interactive, Idempotent Scripts:** Every script in `scripts/` must run headless without interactive prompts, passwords, or TTY assumptions, returning clean exit codes and structured logs so agents can parse failures directly.
* **Headless-Testable Custom Software:** Kanso's GUI hub (`kanso-settings`) and CLI tools must expose `--check` / `--dry-run` CLI modes and decouple business logic (`kanso-settings-core`) from GTK widgets so agents can validate logic and config mutations in CI/chroots without a display server.
* **Bounded Self-Healing & Fail-Closed Escalation:** Agents are expected to self-heal compile errors, linter warnings, test failures, and minor `acrylic-kawase.patch` rebases—but **must halt and escalate** with a structured diagnostic summary if a fix requires violating a locked decision, introducing a forbidden dependency, weakening a test/invariant, or exceeds the retry budget.

---

## 8. Design Concerns, Risks & Mitigations

### 1. Wayfire Renderer Lock-In (GLES2 vs. Vulkan)
* **Concern:** Wayfire's experimental Vulkan renderer disables OpenGL-based plugins, including `blur`.
* **Mitigation:** Keep Wayfire strictly on its default GLES2 renderer. Do not set `WLR_RENDERER=vulkan`.

### 2. Forced Global Opacity vs. Native Transparency
* **Concern:** Applying global window opacity (`alpha`) to opaque apps makes blur visible, but it also makes text, images, and icons semi-transparent, reducing readability.
* **Mitigation:** Pair compositor blur with semi-transparent themes wherever possible—ship custom GTK3 CSS (`~/.config/gtk-3.0/gtk.css` with `rgba(...)` window backgrounds) for Thunar/Mousepad, native translucent CSS/alpha configs for `sfwbar`, `kanso-launcher`, `kanso-notifications`, `kanso-volume`, `kanso-calendar`, `kanso-switcher`, `kanso-window-menu`, `kanso-settings`, and `foot`, and a translucent Kvantum theme for Qt apps in `kanso-desktop-config`. Reserve forced compositor `alpha` only for stubborn proprietary/Electron apps.

### 3. NVIDIA Driver & Explicit Sync Fragility
* **Concern:** XWayland flickering, frame-pacing glitches, or suspend/resume corruption on NVIDIA—plus live ISO boot failures across mixed GPU generations.
* **Mitigation:**
  * Ensure the entire chain supports explicit sync (`nvidia` 555+, `egl-wayland` 1.1.14+, `xorg-xwayland` 24.1+, `wayfire` 0.11+).
  * Rely on Arch's current defaults (`modeset=1` and `fbdev=1` are already enabled out of the box) and avoid legacy env vars like `GBM_BACKEND=nvidia-drm`.
  * Bake official `nvidia-open-dkms` + `nvidia-utils` alongside `mesa` into the default live ISO boot (since `libglvnd` and kernel PCI binding keep AMD/Intel/VMs unaffected while giving Turing+ NVIDIA full Wayfire Acrylic blur immediately), and provide a secondary **"Fallback / Legacy NVIDIA"** ISO boot entry (`module_blacklist=nvidia,nvidia_modeset,nvidia_uvm,nvidia_drm`). During install, let the Calamares `lspci` hardware job keep + configure NVIDIA (enabling `nvidia-suspend.service`, `nvidia-hibernate.service`, `nvidia-resume.service`, and `LIBVA_DRIVER_NAME=nvidia`) on modern NVIDIA machines or cleanly purge `nvidia-*` on AMD/Intel/VM systems.

### 4. Maintenance Friction on Patched Wayfire & ABI Sync
* **Concern:** Rolling Arch updates to `wlroots` or `wayfire` can break ABI compatibility with the patched Wayfire binary or `pixdecor` on installed machines.
* **Mitigation:** The **staged snapshot model** eliminates unsynchronized upstream `wlroots` surprises. Keep the shader diff isolated as a minimal git patch, rebuild `wayfire` + `pixdecor` together in a clean chroot against each new snapshot date before promoting `kanso-mirrorlist`, host `[kanso]` above `[extra]` (on GitHub in dev; self-hosted mirror in public), and rely on `snap-pac` Btrfs snapshots (and Limine boot-menu rollback when adopted) if anything regresses on specific hardware.

### 5. Live-Only KDE/Qt Bleed from Calamares
* **Concern:** Calamares depends on Qt6 and `kpmcore` (KDE Partition Manager / KDE Frameworks), which conflicts with the zero-KDE philosophy if left behind on the installed system.
* **Mitigation:** Keep an explicit live-only package list and configure Calamares's `packages` cleanup job (`pacman -Rns`) to strip `calamares`, `kpmcore`, and all orphaned KDE Frameworks packages from the target chroot. Verify zero KDE/KF6 packages remain via `pacman -Q` as part of automated VM testing.

### 6. Calamares on Wayfire (Wayland Elevation & `greetd`)
* **Concern:** Launching a root Qt6 GUI (`calamares`) under Wayland can fail due to `WAYLAND_DISPLAY` / `XDG_RUNTIME_DIR` permission isolation under `pkexec`, and Calamares's stock `displaymanager` module does not natively manage `greetd`.
* **Mitigation:** Launch Calamares through a dedicated live wrapper script (using `pkexec` with a polkit policy and explicit XWayland/Wayland display bridging) and replace Calamares's `displaymanager` job with a small `shellprocess`/Python job that writes the target `/etc/greetd/config.toml` and disables live autologin.

### 7. Offline ISO Staleness & Arch Linux Archive (ALA) Scaling Limits
* **Concern:** An offline SquashFS ISO freezes package versions at build time; additionally, date-pinned Arch Linux Archive (ALA) mirrors are rate-limited and unsuitable for public distro traffic, and enabling `reflector.timer` would silently overwrite pinned snapshot URLs.
* **Mitigation:** Keep `reflector.timer` disabled under staged snapshots (`kanso-mirrorlist` owns the mirrorlist), rebuild fresh ISOs on a regular cadence tied to `stable` snapshot promotions, include `archlinux-keyring` refresh handling in `kanso-settings` (Updates page), and migrate from ALA to self-hosted staged mirrors before any public launch.

### 8. Proprietary `.deb` / `.rpm` Ecosystem Gap
* **Concern:** Commercial Linux software frequently ships only `.deb` or `.rpm` binaries.
* **Mitigation:** Follow a strict 3-tier hierarchy:
  1. AUR `*-bin` package (automates official `.deb`/`.rpm` repacking for `pacman`).
  2. `distrobox` (Ubuntu or Fedora container with `--nvidia`) + `distrobox-export --app` for obscure vendor binaries.
  3. Flatpak for sandboxed mainstream apps.

### 9. Dependency Creep (GNOME / KDE Bleed)
* **Concern:** Adding a single convenience app to the ISO package list can silently pull in `plasma-workspace`, `kio`, or half of `gnome-shell`/GVfs backends.
* **Mitigation:** Enforce an automated dependency-bleed linter in Tier 1 PR checks and ISO builds that audits `packages.x86_64` and built package `depends` trees, failing immediately on GNOME/KDE bleed. Favor GTK3/C/Rust/Wayland-native tools over GTK4/libadwaita or Qt/KF6 apps.

### 10. Agentic Drift & Silent Regressions
* **Concern:** Autonomous AI agents modifying patches, configs, or custom GTK/Rust apps without babysitting could subtly break Wayfire syntax, introduce unrequested dependencies, or weaken tests to force a green build.
* **Mitigation:** Enforce `AGENTS.md` invariants with deterministic, fail-closed Tier 1 checks (linters, unit tests, schema validation, clean-chroot `makepkg`, dependency-bleed guard) plus Tier 2 unattended VM install/upgrade gates. Require agents to escalate rather than bypass failing invariants or modify locked platform decisions.

### 11. Smoother Clipboard UX & Wayland Persistence
* **Compositor-Level Persistence (Implemented in `wayfire` via `clipboard-persist.patch`):** Wayfire stays lazy while the source app is open and asynchronously caches curated canonical MIME types (`text/uri-list`, `x-special/gnome-copied-files`, `text/plain;charset=utf-8` + aliases, `text/html`, and at most one primary image format preferring `image/png`) with a default `64 MiB` cap (`core/clipboard_persist`, `core/clipboard_persist_max_size_mb`, `core/clipboard_persist_notify_on_loss`; disabled in the `greetd` greeter). Cached content has no expiry timer: it persists until replaced by a new selection or until `core/clipboard_persist` is disabled, and buffers are zero-scrubbed on replacement/teardown. On unexpected app close/crash, Wayfire installs an in-memory fallback `wlr_data_source` re-wrapped through the `portal-dnd` selection bridge (same source attribution as the original owner) so Flatpak file-paste survives file manager exit. `portal-dnd` exports copied/dragged files to Flatpak targets via `xdg-document-portal`: provisional read-only grants while a drag hovers a Flatpak window (revoked on leave/cancel, upgraded on drop), committed grants on drop or on paste into the requesting Flatpak client (identified via `wl_protocol_logger` on `wl_data_offer.receive` so `wlr-data-control`/`ext-data-control`/XWayland readers bypass rewriting); Flatpak sources may only re-export document-portal entries they can already read (host paths from sandboxed or unattributable XWayland/data-control sources are never exported), and a canonical sensitive-path denylist (`$HOME`, `~/.ssh`, `~/.gnupg`, `~/.config`, keyrings, `/etc`, `/proc`, `/sys`, `/run/user`, and their ancestors for directory exports) applies in every mode; password-manager secrets (`x-kde-passwordManagerHint`) and explicit clears (`set_selection(NULL)`) are respected silently. Oversized copies proactively emit a persistent (`transient = false`) desktop notification (`kanso-notifications`) warning the user to paste before closing the app, and lost/truncated/oversized content on exit updates/emits a persistent notice.
* **Future Settings & Clipboard History Direction:**
  * Expose `core/clipboard_persist`, `core/clipboard_persist_max_size_mb`, and `core/clipboard_persist_notify_on_loss` in `kanso-settings` once an appropriate system/clipboard settings page is added (currently tunable in `wayfire.ini` / `wcm`).
  * Build read-only clipboard history management in `kanso-launcher` (`apps/kanso-launcher/SPEC.md` roadmap #1)—watching `wlr-data-control` read-only with consecutive-hash deduplication for text/image previews, pinned clips, and `Super + V` (`kanso-launcher show --mode clipboard`), cleanly separated from Wayfire's app-exit ownership buffer.

---

## 9. Development Stages & Progress Tracker

> **Current Stage:** `Stage 6 — Autonomous Tier 2 Batched Release & Update Pipeline` *(Ready to Start — Stage 5 Completed)*

### Stage Status Overview
| Stage | Name | Status | Primary Milestone |
| :--- | :--- | :--- | :--- |
| **Stage 0** | Monorepo, Agentic Guardrails & Build VM Setup | `Completed` | Repo skeleton, `AGENTS.md`, `snapshot.env`, lint checks, Arch VirtualBox build VM |
| **Stage 1** | Patched Wayfire & Package Repo (`[kanso-local]` / `[kanso]`) | `Completed` | Clean chroot builds of patched `wayfire`, `wayfire-plugins-extra 0.11.2`, `pixdecor`, pinned upstream stack (`paru`, `sfwbar`, `xfce-polkit`, `phinger-cursors`, `ttf-google-sans`, `ttf-google-sans-flex`, `ttf-google-sans-code`, `ttf-plus-jakarta-sans`, `ttf-geist`, `ttf-outfit`, live-only `calamares`), `[kanso-local]` & GitHub `[kanso]` staging (zero AUR dependency) |
| **Stage 2** | Turnkey Desktop & Dual-Mode Acrylic Config | `Completed` | `kanso-desktop-config` (`/etc/skel`, Dark/Light Acrylic CSS & Kvantum, `wayfire.ini`, `greetd-regreet`, `kanso-theme-toggle`, wallpapers) |
| **Stage 3** | UEFI Live ISO & Calamares v1 MVP Installer | `Completed` | Offline UEFI `archiso` ISO + Calamares v1 MVP verified in air-gapped VirtualBox UEFI tests (both unencrypted Btrfs and LUKS2+Btrfs installs, dual-kernel `systemd-boot`, `greetd-regreet` -> Wayfire login, pristine `snapper`, offline PGP keyring, zero KDE/Calamares remnants) |
| **Stage 4** | Real Hardware Validation (NVIDIA & Acrylic Polish) | `Completed` | Verified on real NVIDIA RTX 3070 hardware: full-res screen-space Acrylic shader (`wayfire 0.11.0-1.2`), explicit sync (`wp_linux_drm_syncobj_manager_v1`), sandbox-safe Firefox Vulkan Video + `mpv` NVDEC, reliable NVIDIA suspend/resume, and `kanso-lock` blank-password safety (`kanso-desktop-config 0.1.0-2`) |
| **Stage 5** | Unified Settings Hub (`kanso-settings`) | `Completed` | Standalone GTK3/Rust `kanso-settings` (`0.1.0-1`, zero GNOME/KDE deps) with Appearance & Acrylic (neutral grayscale surfaces + unified Accent Color), Wallpaper, Fonts (`Geist`/`Outfit` optional fonts), Taskbar (`sfwbar` wrapper + patched `sfwbar 1.0_beta17-1.2` live drag-reorder & hover window previews), Input, System Updates, Wayfire blur shimmer fix + temporary `ext-toplevel` capture bridge (`wayfire 0.11.0-1.4`, planned to drop once upstream Wayfire adds native per-toplevel capture), and Wayfire keyboard-focus self-healing |
| **Stage 6** | Autonomous Tier 2 Batched Release & Update Pipeline | `In progress` ([runbook](update-runbook.md), first full VM and hardware validation pending) | `smoke-test-vm.sh`, `ai-audit.py`, and unattended `N-1 → N` batched snapshot bump & upgrade via `kanso-settings` |
| **Stage 7** | v2+ Installer Extensibility & Public Release Graduation | `Not Started` | Calamares v2+ QML pages, Limine boot-menu snapshots, self-hosted staged mirrors, `[kanso-security]`, `kanso-keyring`, `kanso-migrate` |

---

### Stage 0 — Monorepo, Agentic Guardrails & Build VM Setup
* **Goal:** Establish the repository layout, snapshot pinning, non-interactive Tier 1 guardrails, and Arch build environment.
* **Deliverables:**
  * Initialize the **Kanso OS** monorepo layout: `apps/`, `packages/`, `configs/`, `calamares/`, `archiso/`, `scripts/`, `.changes/`, `snapshot.env`, `Makefile`, `.gitignore`, and root `AGENTS.md` (encoding Section 0 invariants, forbidden GNOME/KDE dependencies, and Tier 1/Tier 2 verification commands).
  * Provision an Arch Linux **VirtualBox** build VM (with EFI enabled for test VMs and sufficient disk/RAM for clean chroot builds + `mkarchiso` work directories) with `archiso`, `devtools`, and `base-devel`.
  * Add baseline non-interactive Tier 1 lint and dependency-bleed guard scripts.
* **Exit Gate:** `make lint` runs non-interactively and passes; the VirtualBox build VM successfully compiles a clean chroot package against the pinned ALA date in `snapshot.env`.

### Stage 1 — Patched Wayfire & Package Repo (`[kanso-local]` & GitHub `[kanso]`)
* **Goal:** Pre-compile all patched and pinned upstream binaries directly from official source releases against the pinned Arch snapshot (zero AUR dependency) so nothing needs compiling during or after install.
* **Deliverables:**
  * Build patched `wayfire` (with `plugins/blur/blur-base.cpp` + `metadata/blur.xml` live-tunable Acrylic GLSL patch) and all pinned local `packages/*` recipes (`wayfire-plugins-extra`, `pixdecor`, `sfwbar`, `thunar`, `satty`, `slurp`, `xdg-desktop-portal`, `paru`, `xfce-polkit`, `phinger-cursors`, `ttf-google-sans`, `ttf-google-sans-flex`, `ttf-google-sans-code`, `ttf-plus-jakarta-sans`, `ttf-geist`, `ttf-outfit`, and live-only `calamares`) via clean-chroot `makepkg`.
  * Build `kanso-repo-config` (`[kanso]` prioritized above `[extra]`) and `kanso-mirrorlist` (pinned to the ALA snapshot date in `snapshot.env`).
  * Implement `scripts/build-repo.sh` (`repo-add` into `[kanso-local]`) and `scripts/publish-repo.sh` (uploading custom/pinned-upstream binaries to GitHub Releases / GitHub Pages `[kanso]`).
* **Exit Gate:** All packages build cleanly in chroots, `[kanso-local]` and GitHub `[kanso]` databases validate cleanly, and the dependency-bleed guard confirms zero GNOME/KDE bleed in target package `depends`.

### Stage 2 — Turnkey Desktop & Dual-Mode Acrylic Config (`kanso-desktop-config`)
* **Goal:** Package the complete out-of-the-box Dark (default) and Light Acrylic desktop into `/etc/skel` and `/etc/`.
* **Deliverables:**
  * Author and package `wayfire.ini` (Acrylic Kawase blur, `pixdecor` right-side `min/max/close`, all Windows-style shortcuts exposed in `wcm`), `sfwbar`, `kanso-launcher`, `kanso-notifications`, `foot`, `greetd-regreet` + minimal `wayfire` greeter config, `~/.config/kanso/tokens.css`, GTK3/GTK4 Acrylic overlays (`adw-gtk-theme`), `KansoAcrylicDark`/`KansoAcrylicLight` Kvantum themes, `kanso-theme-toggle`, `snapper` baseline config, and default dark/light wallpapers into `kanso-desktop-config` / `kanso-launcher` / `kanso-notifications`.
* **Exit Gate:** `kanso-desktop-config` builds cleanly in a chroot; INI/CSS/`rasi`/YAML validators and `kanso-theme-toggle --dry-run` pass across all target files.
* **Dual-Mode Theming Status (Phase A Completed / Phase B Deferred):**
  * **Phase A (Completed):** Independent per-mode `AcrylicMaterial` (`material_dark` / `material_light` in `appearance.ini` v2), full semantic token contract with zero inline `alpha(@kanso_...)` or hardcoded danger/close literals across GTK3/GTK4, `sfwbar`, ReGreet, and all 11 native Kanso apps, two-layer `/etc/skel` + user token loading, Light Kvantum tooltip SVG fix, fail-closed WCAG/contract gate (`scripts/tests/test_theme_token_contract.py`), and value-guarded `dual-mode-material-v2` user config migration.
  * **Phase B (Deferred — To Be Done Later):** Final artistic Light theme polish once the Dark theme visual language settles:
    * Fine-tune Light Acrylic material defaults (`surface_opacity`, `inner_surface_opacity`, `noise_strength`, `vibrancy`, `contrast`, `tint_color`/`tint_alpha`, bevel/outline weights, and `pixdecor` Light shadow balance) across bright, mid-tone, and dark wallpapers.
    * Recolor remaining legacy Kvantum Light SVG widget artwork beyond tooltips (`configs/kvantum/KansoAcrylicLight/KansoAcrylicLight.svg` buttons, tabs, scrollbars, checkboxes, sliders, and gradients) so Qt apps match the Light GTK/native shell surface hierarchy.
    * Full side-by-side visual QA pass in Light mode across all 11 native Kanso apps, Thunar, Firefox, and Qt apps (hover/active feel, symbolic icon contrast, and Light accent preset tuning).

### Stage 3 — UEFI Live ISO & Calamares v1 MVP Installer
* **Goal:** Build a bootable, 100% offline UEFI ISO that launches straight into the live Acrylic Wayfire desktop and installs cleanly via Calamares (strict v1 MVP — standard built-in UI pages only).
* **Deliverables:**
  * Copy Arch's `releng` profile into `archiso/`, configure UEFI-only boot (`x86_64`, no legacy BIOS) with two boot entries—**Default** (`nvidia-open` + `mesa`) and **Fallback / Legacy NVIDIA** (`module_blacklist=nvidia,nvidia_modeset,nvidia_uvm,nvidia_drm`)—and point `pacman.conf` at the pinned Arch snapshot repos plus `[kanso-local]`.
  * Populate `packages.x86_64` with the full desktop stack, utilities, dual kernels (`linux` + `linux-lts`), official GPU drivers (`nvidia-open-dkms`, `nvidia-utils`, `lib32-nvidia-utils`, `libva-nvidia-driver`, `mesa`, `vulkan-radeon`, `vulkan-intel`), `kanso-*` packages, and live-only installer packages (`calamares`, `kpmcore`).
  * Configure `airootfs` with `greetd` live autologin (`kanso` user) into Wayfire, polkit wrapper for Calamares, and embed `/opt/kanso-local`.
  * Configure `calamares/` v1 MVP (`welcome`, `locale`, `keyboard`, `partition` with **2 GB ESP** + Btrfs subvolumes `@/@home/@log/@pkg/@.snapshots` + optional LUKS2, `users`, `unpackfs`, `initcpio`, `bootloader` for `systemd-boot`) plus custom backend jobs (`greetd-target.sh`, `lspci` `gpu-detect.sh`, `snapper-init.sh` with `paccache.timer` enabled and `reflector.timer` disabled, and `cleanup-live.sh`).
  * Implement `scripts/build-iso.sh` wrapping `mkarchiso`.
* **Exit Gate (VirtualBox UEFI Verification):** Clean UEFI VirtualBox VM tests pass for both unencrypted Btrfs and LUKS2+Btrfs installs *(using `WLR_RENDERER_ALLOW_SOFTWARE=1` if needed solely for VirtualBox VMSVGA installer flow testing)*. On first reboot: `systemd-boot` offers `linux` and `linux-lts` on the 2 GB ESP, `greetd-regreet` logs into Wayfire with dotfiles active, `snapper` works, `[kanso]` sits above `[extra]`, and `pacman -Q` confirms zero KDE/Calamares remnants.

### Stage 4 — Real Hardware Validation (NVIDIA & Acrylic Polish)
* **Goal:** Validate real GPU rendering, Acrylic shader quality, explicit sync, hardware video decode, and power management outside a VM.
* **Deliverables:**
  * Boot the live ISO on target NVIDIA hardware, verify live Acrylic blur/noise and Calamares Wayland elevation, and complete a full offline install.
  * Dial in final default values for Kawase blur, noise grain, vibrancy, contrast, tint, and opacity in `wayfire.ini` and `tokens.css`.
* **Exit Gate:** Smooth Wayfire GLES2 Acrylic blur + noise with zero visual artifacts, glitch-free explicit sync, working `mpv`/`firefox` VA-API (`LIBVA_DRIVER_NAME=nvidia`), and reliable NVIDIA suspend/resume.

### Stage 5 — Unified Settings Hub (`kanso-settings`)
* **Goal:** Build and ship Kanso's standalone GTK3/Rust control center via the Tier 1 autonomous PR workflow.
* **Deliverables:**
  * Build `apps/kanso-settings/` (`kanso-settings-core` headless library + thin GTK3 UI) with its MVP native pages: **Appearance & Acrylic** (`--page appearance`: Dark/Light toggle, atomic system-wide UI/monospace font selector, live `wayfire.ini` shader + `tokens.css` sliders, `pixdecor` corner radius, per-app exemptions, presets, `awww` wallpaper picker, Reset to Defaults) and **System Updates** (`--page updates`: staged update check, root + 2 GB ESP space guard, release notes view, `pacman -Syu` + `snap-pac` snapshots, reboot prompt).
  * Wire day-1 unified sidebar quick-launchers to remaining standalone utilities (`nm-connection-editor`, `wcm`, `btrfs-assistant`, `nwg-look`, and `qt6ct`/`kvantummanager`) alongside native **Sound** (`kanso-settings --page sound` + `kanso-volume`, replacing `pavucontrol`).
* **Exit Gate:** `kanso-settings` passes Tier 1 unit/lint/zero-DE tests (including `updates --check` and `appearance --dry-run`), packages cleanly into `[kanso]`, and works end-to-end on installed Kanso OS.

### Stage 6 — Autonomous Tier 2 Batched Release & Update Pipeline (Personal/Dev)
* **Goal:** Check metadata daily on the builder. Start builds and disposable VMs only on demand, publish explicitly after verification and leave installation to the user.
* **Deliverables:**
  * Implement `scripts/smoke-test-vm.sh` (unattended fresh UEFI install + `N-1 → N` upgrade gate across unencrypted Btrfs and LUKS2+Btrfs, dual kernels `linux` + `linux-lts`, asserting `greetd` → Wayfire startup, GLSL shader compile, zero failed `systemd` units, `checkrebuild`, zero KDE remnants, and an ESP + Btrfs snapshot recovery drill).
  * Include automated **first-login XDG & app-interop checks** in `smoke-test-vm.sh`: `~/.config/user-dirs.dirs` populated, `xdg-desktop-autostart.target` active with zero duplicate applets (`kanso-bluetooth`, `nm-applet`, `xfce-polkit`), Flatpak `xdg-download` bind-mount + portal `OpenDirectory` / `FileManager1` reveal, `xdg-terminal-exec` / GLib `Terminal=true` launch, secret storage (`oo7`), and passworded `kanso-lock --sleep` suspend/resume lock verification.
  * Implement `scripts/ai-audit.py` (Arch News RSS, ASAs/CVEs, `pacman -Qu` diff triage & release-note drafting) and a batched `cut-release` workflow that aggregates `.changes/`, bumps `snapshot.env` + `pkgver`/`pkgrel`, rebuilds affected packages, and cuts a single ISO per batch.
* **Exit Gate:** A full `N-1 → N` batched snapshot bump runs unattended in VM verification and cleanly upgrades a real hardware install via `kanso-settings --page updates`.

### Stage 7 — v2+ Installer Extensibility & Public Release Graduation
* **Goal:** Expand optional features and graduate existing Personal/Dev installs to public infrastructure with zero reinstalls.
* **Deliverables:**
  * **Hard Pre-Public-Release Gate — Trusted Package Signing (`kanso-keyring`):** Replace `SigLevel = Optional TrustAll` in `packages/kanso-repo-config/kanso-repo.conf` with GPG-signed `[kanso]` packages and repo databases + `kanso-keyring` before distributing builds to external users (verified by accepting signed updates and rejecting unsigned/untrusted `[kanso]` packages on a clean install).
  * **Everyday Hardware & Localization Decisions (v1.x / Settings):**
    * *Driverless Printing (`cups` + `ipp-usb` + `nss-mdns`, ~7.5 MiB download):* Decide whether to ship socket-activated (`cups.socket`, zero idle RAM) by default in v1.x or expose as a one-click install/toggle + printer page in `kanso-settings` (keeping vendor-specific printer/scanner stacks optional).
    * *CJK Font Coverage (`noto-fonts-cjk`, ~189 MiB download / ~299 MiB installed):* Keep out of the default ISO to avoid ~190 MB bloat while evaluating on-demand installation via `kanso-settings` Region & Language (`kanso-locale-helper`) when a CJK locale or input layout is selected (or shipping on ISO if targeting global markets out of the box).
  * Add v2+ Calamares `packagechooserq` (QML) pages (optional shell presets, Acrylic intensity presets, Office/Gaming/Distrobox bundles, optional legacy NVIDIA).
  * Expand `kanso-settings` with remaining native v1.2+ pages (Power & Idle via `power-profiles-daemon` + `swayidle`, Users / Accounts & Password Management & Default Apps, Clipboard / System Behavior, About Kanso OS), and run live end-to-end `kanso-lock --sleep` suspend/resume lock verification once password management UI is in place.
  * Expand `kanso-launcher` per `apps/kanso-launcher/SPEC.md` roadmap (read-only clipboard history watcher paired with Wayfire's compositor persistence buffer, custom category editing and layout controls).
  * Build a custom Wayland-native **Kanso terminal (`kanso-terminal`)** to replace `foot` across Wayfire keybindings, `/etc/xdg/xdg-terminals.list`, `TERMINAL`, `xfce4/helpers.rc`, and Thunar's "Open Terminal Here" action.
  * Complete **Phase B Light Theme Artistic Polish** (deferred from Stage 2 once Dark theme settles: final Light Acrylic shader/opacity/shadow tuning across wallpaper brightnesses, remaining `KansoAcrylicLight.svg` Qt widget artwork recoloring, and full Light-mode visual QA across all native/GTK/Qt apps).
  * Transition the bootloader on the existing 2 GB ESP to **Limine + `limine-snapper-sync` + `btrfs-overlayfs`** for boot-menu snapshot rollback.
  * Migrate `kanso-mirrorlist` / `kanso-repo-config` (via normal package update, zero reinstalls) from ALA + GitHub to self-hosted staged Arch mirrors (`testing` → `stable`), add the fast-track `[kanso-security]` overlay, automate the CI/AI fail-closed release gate, ship signed JSON release manifests alongside `kanso-keyring`, ship `apps/kanso-migrate/` for non-destructive config migrations, and evaluate optional Secure Boot.
* **Exit Gate:** Existing Stage 6 installs migrate seamlessly to public signed mirrors via a single standard update—no reinstalls required.
