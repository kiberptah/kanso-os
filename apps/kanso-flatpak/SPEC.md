# `kanso-flatpak` — Native Flatpak & Flathub Handler, Installer & Thumbnailer for Kanso OS

* **Status:** `MVP` *(Provides native double-click and browser click-to-install support for `.flatpakref`, `.flatpak` bundles, `.flatpakrepo`, `flatpak+https://`, and `appstream://` links without GNOME Software, Discover, or PackageKit bloat)*
* **Tech Stack:** Rust + GTK3 + `gdk-pixbuf2` + `flatpak` (`libflatpak`) + `curl` (zero GNOME, `libadwaita`, Qt, or KDE runtime dependencies)
* **Architecture:** Pure headless library (`kanso-flatpak-core`) + thin GTK3 / CLI binary (`kanso-flatpak`)

---

## 1. Design Principles

1. **Zero Idle Overhead (MIME + URI Activated, No Resident Daemon):**
   * Registered as the default handler for `application/vnd.flatpak.ref`, `application/vnd.flatpak`, `application/vnd.flatpak.repo`, `x-scheme-handler/flatpak+https`, and `x-scheme-handler/appstream` via `/usr/share/applications/kanso-flatpak.desktop` (`NoDisplay=true`) and `/etc/xdg/mimeapps.list`.
   * Spawns on demand when opening a Flatpak file in Thunar, clicking **Install** on Flathub in Firefox, generating a `.flatpak` bundle thumbnail via `tumbler`, or running CLI commands; uses 0 MB RAM when idle.
2. **Safe Pre-Install Inspection (Zero Execution Before Confirmation):**
   * Local `.flatpakref` and `.flatpakrepo` files are parsed as strict INI descriptors without running anything.
   * Local `.flatpak` single-file bundles are inspected in-process via `libflatpak` (`FlatpakBundleRef`) to extract metadata, AppStream details, sandbox permissions, and embedded icons without executing or installing any bundle payload.
   * `flatpak+https://...` links strictly enforce HTTPS-only transport (rejecting `flatpak+http://` and non-HTTPS schemes), bounded downloads (<= 1 MiB, strict timeout), and INI descriptor validation before displaying the confirmation dialog.
   * `appstream://...` links validate reverse-DNS AppStream IDs and resolve against configured remotes (preferring `flathub`).
3. **Minimalistic Acrylic UX with Rich Metadata & Sandbox Clarity:**
   * Use the shared standalone prompt with a top-aligned 72 px app icon. Keep permission details and operation progress intact when the theme changes.
   * Enriches Flathub apps with clean display names, summaries, publisher names, latest version, verified badges, and 128×128 icons (preferring local AppStream cache, falling back to Flathub API v2 when remote is Flathub, and degrading gracefully offline).
   * Summarizes Flatpak sandbox permissions cleanly (highlighting broad host/home filesystem access while keeping details neatly collapsible) and supports in-place live progress with clean cancellation and one-click **Open** upon completion.
4. **Seamless Desktop, Launcher & Thumbnailer Integration:**
   * Ships `/usr/share/thumbnailers/kanso-flatpak.thumbnailer` so `tumbler` renders real embedded app icons on `.flatpak` single-file bundles in Thunar.
   * `kanso-launcher` detects `X-Flatpak` in exported `.desktop` entries to offer **Uninstall Flatpak** directly in the Start menu right-click context menu (`kanso-flatpak uninstall --gui <app-id>`), matching `kanso-appimage`.
   * Defaults install scope intelligently: matches existing installation scope on updates, uses system scope for `wheel` users (passwordless via Flatpak's polkit rule + pre-seeded Flathub), and offers a clean per-user toggle (`--user`, auto-seeding Flathub from `/usr/share/flatpak/remotes.d/flathub.flatpakrepo`).
5. **Future-Ready Core Boundary:**
   * All parsing, URI resolution, metadata enrichment, sandbox permission analysis, and transaction execution live in `kanso-flatpak-core` so a future full Apps Manager or Settings Installed-Apps page can reuse it with zero rewrite.

---

## 2. CLI Interface

| Command | Behavior |
|---|---|
| `kanso-flatpak open <file-or-uri>` | Default MIME & URI handler for `.flatpakref`, `.flatpak`, `.flatpakrepo`, `flatpak+https://...`, and `appstream://...`. Opens the Acrylic GTK3 confirmation, progress, and launch dialog. |
| `kanso-flatpak inspect <file-or-uri> [--offline] [--json]` | Safe headless inspection of metadata, sizes, verified status, existing install state, and sandbox permissions without installing. |
| `kanso-flatpak install <file-or-uri> [--user\|--system] [--reinstall] [--no-launch] [--json]` | Headless CLI install (or repository add for `.flatpakrepo`) with progress output. |
| `kanso-flatpak uninstall <app-id> [--user\|--system] [--delete-data] [--gui] [--json]` | Uninstalls an installed Flatpak app (and optionally removes `~/.var/app/<app-id>`). `--gui` shows an Acrylic GTK3 confirmation & progress dialog. |
| `kanso-flatpak list [--user\|--system] [--json]` | Lists installed Flatpak applications (ID, name, version, branch, origin, scope, size). |
| `kanso-flatpak remotes [--json]` | Lists configured system and user Flatpak remotes. |
| `kanso-flatpak thumbnail --input <file> --output <png> --size <px>` | Headless `tumbler` thumbnailer rendering embedded `.flatpak` bundle icons to a scaled PNG. |
| `kanso-flatpak check [--json]` | **Headless verification mode** (zero `WAYLAND_DISPLAY`/`DISPLAY` required): verifies `flatpak`, `curl`, Flathub remote availability, desktop handler, thumbnailer, MIME/URI defaults, theme tokens, and installed apps. |
| `kanso-flatpak --dry-run` | Headless summary of resolved paths, runtime checks, configured remotes, and installed apps without modifying files or opening a window. |
| `kanso-flatpak demo [--mode install\|installed\|update\|repo\|uninstall]` | Opens an interactive Acrylic preview dialog locally to inspect Kanso styling. |

---

## 3. Non-Goals

* Never depend on GNOME (`gnome-shell`, `libadwaita`, `gnome-software`, `packagekit`) or KDE (`kf5-*`, `kf6-*`, `discover`, `plasma-*`) packages.
* Never accept insecure `flatpak+http://` links or unbounded network fetches.
* Never run a resident background daemon or consume idle RAM.
* Never execute an untrusted `.flatpak` bundle merely to inspect its metadata or generate a thumbnail.

---

## 4. Automated Acceptance Contract
* Use the themed `system-software-install` icon for the desktop entry, window and installation fallback. Prefer the application’s own artwork in the dialog.

* `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` across `apps/kanso-flatpak`.
* Headless unit & integration tests verify `.flatpakref`, `.flatpakrepo`, real `.flatpak` single-file bundles (built via `ostree` + `flatpak build-bundle`), `flatpak+https://` & `appstream://` URI parsing/validation, Flathub API JSON parsing, sandbox permission classification, PTY progress parsing, and `.flatpak` thumbnail PNG rendering with `WAYLAND_DISPLAY` and `DISPLAY` unset.
* Headless CLI checks (`kanso-flatpak check`, `kanso-flatpak check --json`, `kanso-flatpak --dry-run`, `kanso-flatpak list --json`, `kanso-flatpak remotes --json`) succeed without a display server.
* Built Arch package passes `scripts/check-pkg-deps.sh` with zero GNOME/KDE dependency bleed.

### Dialog controls

Use [kanso-ui](../kanso-ui/SPEC.md) for actions, permission disclosures,
checkboxes, status panels and progress. Keep the titlebar aligned with
pixdecor and hide scrollbars during size transitions. When the content
overflows, add the scrollbar width to the measured content width. Cancel is the default
for removal and data deletion starts unchecked. Run
`confirmation_roles_match_the_default_action` in an isolated GTK session to
check that the highlighted action matches the default for install, launch,
update and repository previews.

While a dialog is open, its Wayfire subscription recovers automatically and
takes a fresh view snapshot on each connection. A dialog moved while offline
keeps its new center during the next resize. Missing IPC must leave GTK
responsive, and closing the dialog releases its watcher and command worker.

### Taskbar activity

Use [taskbar activity](../kanso-taskbar/SPEC.md) while inspecting, installing,
updating and removing. Show the spinner for unknown work, a ring for reported
fractions and a brief result symbol. Confirmation and cancellation leave the
normal icon. Verify with the inspecting, install, uninstall and error demos,
including minimization and closing mid-operation.
