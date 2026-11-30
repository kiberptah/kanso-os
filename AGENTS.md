# AGENTS.md — Kanso OS Agentic Development Contract

This repository is engineered for mostly autonomous AI patching, maintenance, and building with **zero manual babysitting**. Read this file and the relevant component `SPEC.md` before modifying code, PKGBUILDs, configs, or scripts.

Canonical architecture & stage tracker: `docs/custom_arch_wayland_system_plan.md`.

---

## 1. Locked Platform Invariants (Never Violate Without Human Escalation)

Do **not** alter any of the following locked decisions on your own:

1. **Identity & Layout:** Distro name **Kanso OS** (`kanso` slug, ISO label prefix `KANSO_OS`, live user `kanso`, distro packages `kanso-*`, repos `[kanso-local]` / `[kanso]`, single monorepo).
2. **Window Management:** Classic floating/stacking only via **Wayfire** on its **GLES2 renderer** (`WLR_RENDERER=vulkan` is strictly forbidden because it disables OpenGL `blur`).
3. **Zero GNOME / KDE Bleed on Installed OS:** Target Kanso OS packages and `archiso/packages.x86_64` target lists MUST NOT depend on GNOME or KDE desktop infrastructure. Live-ISO-only installer packages (`calamares`, `kpmcore`) are strictly isolated to live-only sections and purged via `pacman -Rns` during install.
4. **Target Firmware & Boot:** **UEFI-only (`x86_64`)**, no legacy BIOS, no Secure Boot in v1. Start with **`systemd-boot`** (`linux` + `linux-lts`) on a **2 GB FAT32 ESP** and Btrfs subvolumes (`@`, `@home`, `@log`, `@pkg`, `@.snapshots`) + optional LUKS2.
5. **Staged Snapshot Discipline:**
   * `snapshot.env` (`SNAPSHOT_DATE`) is the single source of truth for the pinned Arch Linux Archive date.
   * `[kanso]` MUST remain prioritized **above `[extra]`** in `pacman.conf`.
   * Never enable `reflector.timer` under the staged-snapshot model.
   * Never introduce partial Pacman upgrades (`pacman -Sy <pkg>`).
6. **Default v1 Stack:** `wayfire` (Acrylic Kawase patch), `pixdecor` (Windows right-side `min/max/close`), `sfwbar`, `rofi` (Wayland), `swaync`, `greetd-regreet` (minimal `wayfire` greeter session), `pavucontrol`, `firefox`, `thunar`, `foot`, `wdisplays` + `kanshi`, `power-profiles-daemon`, `kanso-settings` (GTK3/Rust).
7. **Dual-Mode Theming & Fonts:** Both **Dark (default)** and **Light** modes are first-class via `kanso-theme-toggle`. Default UI font `Plus Jakarta Sans` (`plus-jakarta-sans-font`), default monospace `JetBrains Mono Nerd Font` (`ttf-jetbrains-mono-nerd`). Shared visual styling variables live in `~/.config/kanso/tokens.css`.
8. **Single Source of Truth for Keybindings:** Define **all** default Kanso OS keybindings strictly in `wayfire.ini` (so 100% are inspectable and rebindable in GUI via `wcm`). Do not add separate hotkey daemons.
9. **Calamares v1 MVP Boundary:** Standard built-in UI pages only (`welcome`, `locale`, `keyboard`, `partition`, `users`) plus backend jobs (`greetd`, `lspci` GPU detection, `snapper`, live-only cleanup). Defer all custom QML chooser pages (`packagechooserq`) to v2+.
10. **Linux Filesystem & Line Endings:** Never build inside a VirtualBox Shared Folder (`vboxsf`). All shell scripts, Python files, PKGBUILDs, patches, INI/CSS/YAML/TOML configs, and `Makefile` MUST use **LF** line endings (enforced by `.gitattributes` and `scripts/lint.py`).

---

## 2. Forbidden Target Dependencies (Hard Gate)

`scripts/lint.py` and `scripts/check-pkg-deps.sh` fail closed if any **target** package (`packages/` except live-only, `packages/aur-packages.txt` `target:` entries, or target entries in `archiso/packages.x86_64`) depends on:

* `plasma-*`, `kwin*`, `kio*`, `kinit`, `kded*`, `kf5-*`, `kf6-*`, `discover`, `konsole`, `dolphin`, `systemsettings`, `sddm`, `kpmcore`, `calamares`
* `gnome-shell`, `gnome-session`, `gnome-control-center`, `gnome-software`, `gnome-desktop*`, `gdm`, `mutter`, `nautilus`, `file-roller`, `libadwaita`, `packagekit*`

*(Exceptions: `adw-gtk-theme` is a pure CSS theme with zero `libadwaita` runtime dep; `calamares` and `kpmcore` are allowed ONLY inside explicitly marked `live-only` blocks and must be stripped during install.)*

---

## 3. Coding & Architecture Standards

* **Custom Kanso Apps (`apps/<name>/`):**
  * Must have a `SPEC.md` defining goals, non-goals, CLI flags, and acceptance tests.
  * Separate pure headless business logic into `<name>-core` beneath a thin GTK3 UI layer.
  * Must provide non-interactive headless CLI verification modes (e.g., `--check`, `--dry-run`) runnable with no `WAYLAND_DISPLAY` / `DISPLAY`.
* **Wayfire Acrylic Patch (`packages/wayfire/`):**
  * Keep upstream changes minimal and isolated in `patches/acrylic-kawase.patch` against `plugins/blur/kawase.cpp` and `metadata/blur.xml` (do not vendor the entire Wayfire source tree).
  * Expose shader tuning options (`noise_strength`, `vibrancy`, `contrast`, `tint_color`, `tint_alpha`) in `metadata/blur.xml` so `kanso-settings` and `wcm` can adjust them live.
* **Scripts (`scripts/` and `calamares/jobs/`):**
  * Bash scripts must start with `#!/usr/bin/env bash` and `set -euo pipefail`.
  * Must be non-interactive, idempotent, and pass `shellcheck`.
  * Return explicit non-zero exit codes with actionable diagnostics on stderr.

---

## 4. Two-Tier Batched Workflow

### Tier 1 — Per-Feature / Per-PR Autonomous Loop (Fast, No Full ISO Rebuild)
1. Work in an isolated branch/worktree.
2. Implement the change and add/update unit or config tests.
3. Add a concise changelog fragment under `.changes/<type>-<slug>.md` (types: `feat`, `fix`, `perf`, `refactor`, `chore`, `security`, `docs`).
4. Run all applicable Tier 1 checks non-interactively before concluding:
   * Always: `python3 scripts/lint.py --strict` (or `make lint-strict` on Linux; `python scripts/lint.py` on Windows).
   * If Rust code under `apps/` changed: `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`.
   * If a package under `packages/` changed (on Arch Build VM): clean-chroot build ONLY the affected package(s) and run `bash scripts/check-pkg-deps.sh <pkg.tar.zst>`.
   * **Do NOT** run `mkarchiso` or bump `SNAPSHOT_DATE` for routine Tier 1 feature PRs.

### Tier 2 — Batched Version Cut & Release (Scheduled or On-Demand)
1. Gather accumulated verified changes on `main` and aggregate `.changes/` fragments.
2. Run `scripts/ai-audit.py`, bump `snapshot.env` + affected `pkgver`/`pkgrel`, rebuild changed packages into `[kanso-local]`, and cut a single ISO via `make iso`.
3. Run unattended VM verification (`scripts/smoke-test-vm.sh`) covering fresh UEFI install + `N-1 -> N` upgrade + zero-KDE `pacman -Q` check.

---

## 5. Bounded Self-Healing & Escalation Rules

* **Self-heal autonomously:** Compiler errors, `clippy`/`shellcheck`/lint failures, test regressions, and clean rebases of `acrylic-kawase.patch` on minor upstream Wayfire updates.
* **Halt and escalate to a human with a structured diagnostic report if:**
  * Fixing an issue requires breaking a Section 1 invariant or adding a Section 2 forbidden dependency.
  * You would have to weaken, skip, or delete an existing test or invariant check to get a green build.
  * A failing build or VM smoke test persists after 3 targeted fix attempts.
  * Upstream Arch News / ASA requires a manual intervention that affects user data or LUKS/Btrfs layouts.
