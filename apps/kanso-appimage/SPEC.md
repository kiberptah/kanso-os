# `kanso-appimage` — Native AppImage Handler, Integrator & Thumbnailer for Kanso OS

* **Status:** `MVP` *(Provides native double-click execution, desktop integration, Thunar thumbnails, and automatic orphan cleanup for AppImages without `binfmt_misc` hacks or GNOME/KDE dependencies)*
* **Tech Stack:** Rust + GTK3 + `gdk-pixbuf2` + `squashfs-tools` (`unsquashfs`) + `fuse2` / `fuse3` (zero GNOME, `libadwaita`, Qt, or KDE runtime dependencies)
* **Architecture:** Pure headless library (`kanso-appimage-core`) + thin GTK3 / CLI binary (`kanso-appimage`)

---

## 1. Design Principles

1. **Zero Idle Overhead (MIME-Activated, No Resident Daemon):**
   * Registered as the default handler for `application/vnd.appimage` and `application/x-iso9660-appimage` via `/usr/share/applications/kanso-appimage.desktop` (`NoDisplay=true`) and `/etc/xdg/mimeapps.list`.
   * Spawns on demand when opening an `.AppImage` from Thunar, generating a thumbnail via `tumbler`, or running CLI commands; uses 0 MB RAM when idle.
   * Deliberately avoids `binfmt_misc` interception so CLI scripts, build pipelines, and `--appimage-extract` invocations run directly without unexpected GUI dialogs.
2. **Safe Pre-Execution Inspection:**
   * Parses ELF headers and locates the embedded SquashFS (Type 2) or ISO9660 (Type 1) payload directly in Rust, then reads only the `.desktop` entry and icon via `unsquashfs` / `bsdtar` **without setting `+x` or executing a single byte of an untrusted AppImage** before the user chooses to run or integrate it.
3. **Seamless Desktop & Launcher Integration:**
   * Integrates AppImages into `~/Applications/`, writes content-hashed extracted icons to `~/.local/share/icons/kanso-appimage/`, and atomically writes `.desktop` entries with `TryExec=`, `X-Kanso-AppImage-Id=`, `X-Kanso-AppImage-Path=`, and `[Desktop Action Uninstall]` to `~/.local/share/applications/`.
   * Deterministic app IDs allow newer AppImage versions to update existing integrations in place while preserving pinned tiles in `kanso-launcher` and `sfwbar`.
   * Use [Kanso Files](../kanso-files/SPEC.md) to place incoming bundles under unused names. If `Notes.AppImage` exists, try `Notes 2.AppImage` and continue numbering. A bundle already in `~/Applications` stays in place.
   * Publish the new launcher before moving the previous managed binary to Trash. If cleanup fails, report the retained file in the dialog, stderr or JSON `cleanup_warnings`. Keep the new launcher usable. For a move across filesystems, keep the source until the staged copy and launcher are ready, then move the unchanged source to Trash. Copy mode always retains the download.
   * Uninstall moves the managed AppImage to Trash before removing generated metadata. A Trash error leaves the installation intact. Restoring a bundle from Trash recovers the file. Integrate it again to recreate the launcher.
   * `kanso-launcher` detects `X-Kanso-AppImage-Id` to offer **Uninstall AppImage** directly in the Start menu right-click context menu.
4. **Thunar Thumbnails & Zero-RAM Auto-Prune:**
   * Ships `/usr/share/thumbnailers/kanso-appimage.thumbnailer` so `tumbler` renders real app icons on `.AppImage` files in Thunar.
   * Ships `kanso-appimage-prune.path` + `kanso-appimage-prune.service` systemd user units watching `~/Applications` via `PathChanged=%h/Applications` so manually deleting an `.AppImage` in Thunar automatically cleans up its `.desktop` shortcut and icon.
5. **Unified Kanso Acrylic Design System:**
   * Use the shared standalone prompt. Keep the chosen file operation and move-file state when the desktop theme changes.

---

## 2. CLI Interface

| Command | Behavior |
|---|---|
| `kanso-appimage open <file> [--prompt]` | Default MIME handler. Launches already-integrated AppImages in `~/Applications/` directly (unless `--prompt` is passed); otherwise opens the Acrylic GTK3 **Run Once / Integrate & Run / Update & Run** dialog. |
| `kanso-appimage inspect <file> [--json]` | Headless inspection of an AppImage (type, SquashFS offset, parsed `.desktop` metadata, icon detection, and matching existing integration) with zero execution. |
| `kanso-appimage add-to-launcher <file>` | Review the detected name and icon before copying a new regular bundle without execution. Allow choosing a local image, preview it and store a managed PNG. Reset restores both defaults. Keep Add disabled for a blank name. Cancel, Escape and close return 3 without writes. Reject changes to the bundle during review. Verify the download survives and duplicate drops cannot replace an existing integration under the integration lock. |
| `kanso-appimage install <file> [--copy] [--no-launch] [--json]` | Headless CLI integration into `~/Applications/`, `~/.local/share/applications/`, and `~/.local/share/icons/kanso-appimage/`. |
| `kanso-appimage run <file>` | Temporarily grants owner execute permission across `execve()`, launches `<file>` detached, and restores the original file mode without integrating. |
| `kanso-appimage uninstall <id-or-path> [--gui] [--json]` | Moves the managed bundle to Trash and removes the launcher and extracted icon. `--gui` shows a confirmation dialog with Cancel focused. |
| `kanso-appimage list [--json]` | Lists all Kanso-integrated AppImages and reports whether each target binary still exists. |
| `kanso-appimage prune [--quiet] [--json]` | Removes orphaned `.desktop` entries and icons whose target AppImage no longer exists on disk. |
| `kanso-appimage thumbnail --input <file> --output <png> --size <px>` | Headless `tumbler` thumbnailer helper rendering the embedded AppImage icon to a scaled PNG. |
| `kanso-appimage check [--json]` | **Headless verification mode** (zero `WAYLAND_DISPLAY`/`DISPLAY` required): verifies `fuse2`, `fuse3`, `unsquashfs`, `bsdtar`, desktop/thumbnailer assets, theme tokens, and managed entries. |
| `kanso-appimage --dry-run` | Headless summary of resolved paths, runtime checks, and integrated AppImages without modifying files or opening a window. |
| `kanso-appimage demo [--mode open\|update\|uninstall]` | Opens an interactive preview dialog locally to inspect Kanso Acrylic styling. |

---

## 3. Non-Goals

* Never depend on GNOME (`gnome-shell`, `libadwaita`, `gnome-desktop`, `nautilus`) or KDE (`kf5-*`, `kf6-*`, `plasma-*`, `kio`) packages.
* Never register global `binfmt_misc` execution hooks that interfere with CLI/scripted AppImages.
* Never execute an untrusted AppImage binary merely to read its name, icon, or thumbnail.
* Never permanently delete user bundles. Only remove generated launchers, cached icons and temporary files directly. Automatic pruning must never remove a bundle.

---

## 4. Automated Acceptance Contract
* Use the themed `system-software-install` icon for the desktop entry, window and installation fallback. Prefer the application’s own artwork in the dialog.

* `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` across `apps/kanso-appimage`.
* Headless unit & integration tests build real ELF + SquashFS Type 2 test bundles via `mksquashfs` and verify safe offset detection, `.desktop`/icon extraction (including symlinked `.DirIcon`), install/update/uninstall/prune lifecycles, and PNG thumbnail rendering with `WAYLAND_DISPLAY` and `DISPLAY` unset.
* Run tests in an [isolated session](../../docs/session-reliability.md#exercise-changes-in-isolation). Verify exact file bytes and original paths in Trash after same-name and versioned updates and uninstall. Exercise unavailable Trash, changed downloads, unrelated files, symbolic links, stale uninstall confirmations and metadata-only pruning. The lifecycle tests use disposable subprocess homes so GIO never sees the caller's Trash.
* Headless CLI checks (`kanso-appimage check`, `kanso-appimage check --json`, `kanso-appimage --dry-run`, `kanso-appimage list --json`) succeed without a display server.
* Built Arch package passes `scripts/check-pkg-deps.sh` with zero GNOME/KDE dependency bleed.

### Dialog controls

Use [kanso-ui](../kanso-ui/SPEC.md) for the standalone prompt, actions,
metadata, warnings and file-move checkbox. The uninstall dialog opens with
Cancel focused and set as the default. Exercise `uninstall_defaults_to_cancel`
in an isolated GTK session using a sample record. Closing the window must
leave the removal unconfirmed.

## Launch feedback

Run Once and integrated launches leave the native pointer alone. Test
that launching a child succeeds without sending a startup ring request,
including when the old compositor socket is still present.

### Taskbar activity

For GUI inspection, integration and removal, keep slow work off GTK and
show a temporary status window after 180 ms. Use [taskbar activity](../kanso-taskbar/SPEC.md)
for the spinner and result. Fast operations skip the window. Check both
paths with disposable files and ensure headless commands stay independent.
