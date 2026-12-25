# AGENTS.md — Kanso OS Agentic Development Contract

This repository is engineered for mostly autonomous AI patching, maintenance, and building with **zero manual babysitting**. Read this file and the relevant component `SPEC.md` before modifying code, PKGBUILDs, configs, or scripts.

Canonical architecture & stage tracker: `docs/custom_arch_wayland_system_plan.md`.

For desktop, theme or app UI changes, read the [global Kanso UI rules](docs/design-system.md).
Reuse the listed tokens and components. Record shared decisions there and keep
component specs focused on local behavior and acceptance tests. Follow the
[Studio index](docs/design-system.md#studio-index) for Production, Examples
and Experiments. Keep proposals local until approved. Update the index and
sidebar together when adding or moving pages. Native GTK3 apps
use [kanso-ui](apps/kanso-ui/SPEC.md). Record scoped exceptions in the
[registry](docs/design-system/exceptions.toml). When shared controls change,
run `make test-ui-visuals` and rebuild every affected consumer.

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
6. **Default v1 Stack:** `wayfire` (Acrylic Kawase patch), `pixdecor` (Windows right-side `min/max/close`), `sfwbar`, `kanso-launcher` (GTK3/`gtk-layer-shell`/Rust), `kanso-notifications` (GTK3/`gtk-layer-shell`/Rust), `greetd-regreet` (minimal `wayfire` greeter session), `kanso-volume` (GTK3/`gtk-layer-shell`/`libpulse`/Rust quick taskbar volume controller), `firefox`, `thunar`, `foot`, `kanshi`, `power-profiles-daemon`, `kanso-settings` (GTK3/Rust, including native `wlr-output-management` Displays manager replacing `wdisplays` and native `libpulse` Sound controller replacing `pavucontrol`).
7. **Dual-Mode Theming & Fonts:** Both **Dark (default)** and **Light** modes are first-class via `kanso-theme-toggle`. Default UI font `Google Sans` (`ttf-google-sans`), default monospace `JetBrains Mono Nerd Font` (`ttf-jetbrains-mono-nerd`). Shared visual styling variables live in `~/.config/kanso/tokens.css`.
8. **Single Source of Truth for Keybindings:** Define **all** default Kanso OS keybindings strictly in `wayfire.ini` (so 100% are inspectable and rebindable in GUI via `wcm`). Do not add separate hotkey daemons.
9. **Calamares v1 MVP Boundary:** Standard built-in UI pages only (`welcome`, `locale`, `keyboard`, `partition`, `users`) plus backend jobs (`greetd`, `lspci` GPU detection, `snapper`, live-only cleanup). Defer all custom QML chooser pages (`packagechooserq`) to v2+.
10. **Linux Filesystem & Line Endings:** Never build inside a VirtualBox Shared Folder (`vboxsf`). All shell scripts, Python files, PKGBUILDs, patches, INI/CSS/YAML/TOML configs, and `Makefile` MUST use **LF** line endings (enforced by `.gitattributes` and `scripts/lint.py`).
11. **Zero AUR Dependency (Self-Contained Upstream Packaging):** Kanso OS MUST NOT rely on the Arch User Repository (`aur.archlinux.org`) in any way—neither at build time, install time, nor OS runtime/update time. Every package not sourced from Official Arch `[core]`/`[extra]`/`[multilib]` MUST be maintained directly under `packages/` as a version-pinned, checksum-verified `PKGBUILD` pulling from its official upstream release/repository (never via `aur.archlinux.org` or an AUR manifest). *(Optional user convenience tools such as `paru` are themselves built from pinned upstream GitHub releases.)*

---

## 2. Forbidden Target Dependencies & Packaging Gates (Hard Gate)

`scripts/lint.py` and `scripts/check-pkg-deps.sh` fail closed on:

* **Zero AUR build/packaging gate:** Any `packages/aur-packages.txt` manifest or any `aur.archlinux.org` reference under `packages/`, `scripts/`, `archiso/`, or `calamares/`.
* **Zero GNOME/KDE target bleed:** Any **target** package (`packages/` except `# kanso:live-only`, or target entries in `archiso/packages.x86_64`) depending on:

* `plasma-*`, `kwin*`, `kio*`, `kinit`, `kded*`, `kf5-*`, `kf6-*`, real Arch KDE Frameworks 6 members (`kcoreaddons`, `kconfig`, `kwidgetsaddons`, `ki18n`, `kiconthemes`, `kguiaddons`, `karchive`, `kwindowsystem`, `kxmlgui`, `kwallet`, `solid`, etc.), `discover`, `konsole`, `dolphin`, `systemsettings`, `sddm`, `kpmcore`, `calamares`
* `gnome-shell`, `gnome-session`, `gnome-control-center`, `gnome-software`, `gnome-desktop*`, `gdm`, `mutter`, `nautilus`, `file-roller`, `libadwaita`, `packagekit*`

*(Exceptions: `adw-gtk-theme` is a pure CSS theme with zero `libadwaita` runtime dep; `kwindowsystem` is allowed **only** as a transitive dependency of `kvantum` — never as a direct target package dependency; `calamares` and `kpmcore` are allowed ONLY inside explicitly marked `live-only` blocks and must be stripped during install.)*

---

## 3. Coding & Architecture Standards

* **User files:** Follow the [file safety policy](docs/design-system.md#user-file-safety) for desktop actions, jobs, and CLI entry points. Use [Kanso Files](apps/kanso-files/SPEC.md) in Rust or the shared Thunar helpers in C. Trash removals and replacements, default conflicts to numbered **Save as New**, and default permanent confirmations to **Cancel**. A failed Trash operation must never fall back to deletion or overwrite. Test recovery, cancellation, and failures in isolation. Direct cleanup is for owned temporary files and generated metadata.
* **Clipboard file transfers** — When copying or cutting files, use GTK's native Wayland clipboard to offer `text/uri-list`. Wayfire needs to identify the source client to grant Flatpak recipients access on paste. Never publish file transfers through `wl-copy` or Wayland data-control. Reserve `wl-copy` for plain text (including explicit Copy Path actions) and image bytes such as `image/png`.
* **Custom Kanso Apps (`apps/<name>/`):**
  * Must have a `SPEC.md` defining goals, non-goals, CLI flags, and acceptance tests.
  * Separate pure headless business logic into `<name>-core` beneath a thin GTK3 UI layer.
  * Must provide non-interactive headless CLI verification modes (e.g., `--check`, `--dry-run`) runnable with no `WAYLAND_DISPLAY` / `DISPLAY`.
* **Persistent Wayfire IPC subscriptions**
  * Rust apps must subscribe through [kanso-wayfire-ipc](apps/kanso-wayfire-ipc/SPEC.md). The `wayfire-ipc` lint check reserves direct `window-rules/events/watch` requests for that crate. Native sfwbar uses the same recovery rules in C.
  * Retry missing sockets, rejected subscriptions and lost connections with bounded backoff. Keep blocking I/O off GTK's main loop. Confirm the watch before refreshing state, reconcile events that arrive during refresh and discard stale state from the previous connection.
  * Session daemons report subscription readiness to [kanso-doctor](docs/session-reliability.md). Mark a subscription ready only after synchronization. Test delayed startup, forced disconnect, recovery of changes missed while offline and delivery of subsequent events.
* **Wayfire Acrylic Patch (`packages/wayfire/`):**
  * Keep upstream changes minimal and isolated in `acrylic-kawase.patch` against `plugins/blur/` (`blur-base.cpp`, `kawase.cpp`, `blur.cpp`, `blur.hpp`, `meson.build`) and `metadata/blur.xml` (do not vendor the entire Wayfire source tree).
  * Expose shader tuning options (`noise_strength`, `vibrancy`, `contrast`, `tint_color`, `tint_alpha`) in `metadata/blur.xml` so `kanso-settings` and `wcm` can adjust them live.
* **Scripts (`scripts/` and `calamares/jobs/`):**
  * Bash scripts must start with `#!/usr/bin/env bash` and `set -euo pipefail`.
  * Must be non-interactive, idempotent, and pass `shellcheck`.
  * Return explicit non-zero exit codes with actionable diagnostics on stderr.

---

## 4. Two-Tier Batched Workflow

### Tier 1 — Per-Feature / Per-PR Autonomous Loop (Fast, No Full ISO Rebuild)
1. Work on the active branch (`main` by default, or an isolated branch/worktree when explicitly requested).
2. Implement the change and add/update unit or config tests.
3. Add a concise changelog fragment under `.changes/<type>-<slug>.md` (types: `feat`, `fix`, `perf`, `refactor`, `chore`, `security`, `docs`).
4. Run all applicable Tier 1 checks non-interactively before concluding:
   * Always: `python3 scripts/lint.py --strict` (or `make lint-strict` on Linux; `python scripts/lint.py` on Windows; if optional linters like `shellcheck`/PyYAML are unavailable on the live host, run `python3 scripts/lint.py`).
   * If Rust code under `apps/` changed: `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`.
   * If a package under `packages/` changed (on Arch Build VM or live Kanso OS): build ONLY the affected package(s) and run `bash scripts/check-pkg-deps.sh <pkg.tar.zst>`.
   * **Isolate desktop tests, including ad hoc commands and scripts in `build/` or `/tmp`.** Run `scripts/run-isolated-session.py -- COMMAND [ARG ...]` around the entire test before starting a session bus, UI daemon, Xvfb, Broadway or headless Wayfire. The helper supplies a private D-Bus session, home and XDG directories, clears display variables, blocks the live system bus, cleans up descendants and checks existing caller mounts and desktop sockets on exit. Set test-specific variables with `-- env NAME=value COMMAND`. Changing `XDG_RUNTIME_DIR` only in the client leaves bus-activated services using the live desktop. Never point a test back at live display, D-Bus, runtime or user configuration paths. This helper is for trusted test programs. Use a disposable VM for tests requiring a real system bus or destructive system changes.
   * **Do NOT** run `mkarchiso` or bump `SNAPSHOT_DATE` for routine Tier 1 changes.
5. **Automatically apply to the live OS, commit, and push** (see the mandatory delivery rule below).

### Mandatory Post-Prompt Delivery (Apply to Live OS, Commit & Push)
All repository changes produced as the result of a prompt MUST be **automatically applied to the live OS, committed, and pushed** once verification passes — do **not** stop at uncommitted repo edits or ask for confirmation, unless the user explicitly requests a dry-run, plan-only response, or no-commit/no-push:

1. **Apply to the Live OS** (whenever running on Kanso OS and OS-facing files changed):
   * **Desktop/system configs (`configs/skel/`, `configs/bin/`, `configs/etc/`, `configs/kvantum/`, `configs/wallpapers/`):** Sync updated user configs into the live user's `$HOME` (preserving user runtime state such as `~/.config/sfwbar/pinned.conf` and `~/.config/kanso/theme-state`) and update installed system/bin files (or rebuild and install `kanso-desktop-config`), then reload/restart the affected live component(s) so changes take effect immediately.
   * **Custom apps (`apps/*`) & custom packages (`packages/*`):** Bump `pkgrel` when package contents change, rebuild the affected package(s), install onto the live OS (`sudo pacman -U --noconfirm <pkg.tar.zst>`), and restart the affected app/service if running. *(Do not abruptly terminate the active `wayfire` compositor session; if a compositor/package update requires a re-login or session restart, apply/install it and inform the user.)*
   * **Safe Daemon Restarts (Never Trap Daemons in Agent Scopes):** NEVER restart long-running desktop daemons (`sfwbar`, `kanso-launcher`, `kanso-switcher`, `kanso-volume`, `kanso-settings`, `kanso-notifications`, `kanso-opacity-watcher`, `awww-daemon`, `kanshi`, etc.) using raw shell backgrounding (`nohup ... &`, `setsid ... &`, or `&`), because processes spawned inside an agent's transient systemd scope (`t3code-acp-*.scope`) are killed when that scope is torn down. Always restart managed session services via `systemctl --user restart --no-block kanso-<name>.service` (e.g., `systemctl --user restart --no-block kanso-sfwbar.service`), or for any unmanaged ad-hoc daemon use `systemd-run --user --collect --no-block --property=KillMode=process <command...>`.
   * **Desktop health verification:** On live Kanso OS run `kanso-doctor --json` when available before and after applying desktop changes. Investigate new failures before delivery. Do not automatically restart a healthy shared service to make a test pass.
   * **Repo-only changes** (docs, rules, CI, or scripts not installed on the live OS): No live OS reload is needed.
2. **Commit:** Stage only the files belonging to the prompt's changes (including the `.changes/<type>-<slug>.md` fragment) and create a clean Conventional Commit on the active branch. Do not sweep in unrelated pre-existing dirty files unless requested.
3. **Push:** Automatically push the commit(s) to `origin` (`git push`) before ending the turn.

### Autonomous Privileged Execution (`sudo`)
* **No Account Password:** The local development / live OS user account does **not** have a password set up. Do **not** pause to ask the user for a password, ask them to run privileged commands manually, or request confirmation before running routine `sudo` commands.
* **Use `sudo` Automatically When Needed:** Whenever root privileges are required to finish the task (e.g., installing rebuilt packages via `sudo pacman -U --noconfirm`, updating system files under `/etc/` or `/usr/`, refreshing system caches/units, or running build/chroot tooling), invoke `sudo` directly on your own to complete the work end-to-end.
* **Never Interrupt the Current User Session:** Only run privileged actions that will **not** disrupt or terminate the user's active interactive session. Never stop/restart the active `wayfire` compositor, `greetd` / display manager, or user login session, and never trigger a logout, reboot, or poweroff. If an applied update requires a re-login or reboot to take full effect, finish installing/applying it safely and inform the user instead.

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
