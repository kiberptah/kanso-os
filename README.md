# Kanso OS

**Kanso OS** is a minimalist, turnkey Arch Linux Wayland distribution built around classic floating/stacking window management (**Wayfire** with a custom Kawase + vibrancy + noise Acrylic shader), zero GNOME/KDE desktop bloat, a dark/light dual-mode aesthetic, and a deterministic offline GUI installer (**Calamares**, live-ISO only).

* **Repository:** `https://github.com/kiberptah/kanso-os`
* **Architecture Plan & Stage Tracker:** [docs/custom_arch_wayland_system_plan.md](docs/custom_arch_wayland_system_plan.md)
* [Global Kanso UI rules](docs/design-system.md) and [open design decisions](docs/design-system/studio-review.md#open-decisions)
* **Build VM Setup Guide:** [docs/build-vm-guide.md](docs/build-vm-guide.md)
* **Font Rendering & App Workarounds:** [docs/font-rendering-and-app-workarounds.md](docs/font-rendering-and-app-workarounds.md)
* **Wayland Window Activation:** [docs/wayland-window-activation.md](docs/wayland-window-activation.md)
* **Audio Reliability & WebRTC Validation:** [docs/audio-reliability-and-validation.md](docs/audio-reliability-and-validation.md)
* **Firefox Wayland Popup Bug Tracker:** [docs/firefox-wayland-popup-pointer-bug.md](docs/firefox-wayland-popup-pointer-bug.md)
* **Agentic Development Contract:** [AGENTS.md](AGENTS.md)

## Monorepo Layout

```text
kanso-os/
├── AGENTS.md                 # Machine-readable invariants & Tier 1/2 verification rules
├── Makefile                  # Non-interactive dev & build entrypoints
├── snapshot.env              # Single source of truth for pinned ALA date & release version
├── .changes/                 # Changelog fragments aggregated on batched Tier 2 releases
├── docs/                     # Architecture plan, stage tracker, and VM build guides
├── apps/                     # Standalone Kanso GUI/CLI apps (e.g., kanso-settings)
├── packages/                 # Self-contained pinned custom & upstream PKGBUILDs (zero AUR dependency)
├── configs/                  # Source dotfiles & /etc templates packaged by kanso-desktop-config
├── calamares/                # Live-only Calamares v1 MVP installer config & backend jobs
├── archiso/                  # UEFI-only (x86_64) archiso profile
└── scripts/                  # Bootstrap, Tier 1 lint/guards, chroot smoke build, & Tier 2 release tooling
```

## Quick Start

1. **Run Tier 1 static checks locally (Windows or Linux):**
   ```bash
   python scripts/lint.py
   # Or on Linux / Arch Build VM:
   make lint-strict
   ```
2. **Provision the Arch Linux VirtualBox Build VM:**
   Follow [docs/build-vm-guide.md](docs/build-vm-guide.md) to install minimal Arch into the `kanso-build` VM, clone this repo natively inside `~/kanso-os` (never inside a `vboxsf` shared folder), and run:
   ```bash
   bash scripts/bootstrap-build-vm.sh
   make lint-strict
   make test-chroot
   ```
