# `kanso-prompter` — Standalone Secret Service Prompter for Kanso OS

* **Status:** `MVP` *(Provides `org.gnome.keyring.SystemPrompter` for `oo7-daemon` and `libsecret`/`gcr` callers without legacy GTK3 `gcr`)*
* **Tech Stack:** Rust + GTK3 + `zbus` (zero GNOME, libadwaita, Qt, or KDE runtime dependencies)
* **Architecture:** Pure headless library (`kanso-prompter-core`) + thin D-Bus-activated GTK3 binary (`kanso-prompter`)

---

## 1. Design Principles

1. **Zero Idle Overhead (D-Bus Activated):**
   * Activated on demand via `/usr/share/dbus-1/services/org.gnome.keyring.SystemPrompter.service` when `oo7-daemon` (or any `org.gnome.keyring.SystemPrompter` caller) needs to prompt for a keyring unlock, creation, or password change.
   * Exits cleanly after an idle timeout (default `30s`) with zero active or queued prompts, using 0 MB RAM during normal sessions where `pam_oo7.so` unlocks at login.
2. **Standards-Compliant `org.gnome.keyring.SystemPrompter` + `sx-aes-1`:**
   * Serves `org.gnome.keyring.internal.Prompter` at `/org/gnome/keyring/Prompter` (`BeginPrompting`, `PerformPrompt`, `StopPrompting`) and calls back to the requesting client's unique D-Bus name on `org.gnome.keyring.internal.Prompter.Callback` (`PromptReady`, `PromptDone`).
   * Implements the `sx-aes-1` secret exchange protocol (RFC 3526 1536-bit MODP Diffie-Hellman, HKDF-SHA256, AES-128-CBC with PKCS7 padding, zeroizing key material on drop) so passwords are never sent in plaintext over D-Bus.
   * Handles both single-wrapped and GCR double-wrapped D-Bus `Variant` property maps, multi-step prompts (wrong-password retries and two-step password changes) in-place without window flicker, and serial queuing of concurrent prompts.
3. **First-Class Support for Blank-Password Accounts & Live ISO Autologin:**
   * Interactive prompts allow submitting an empty password (which `oo7-daemon` maps to an unencrypted keyring) without artificially disabling the action button.
   * Provides a one-shot `kanso-prompter unlock-blank` helper invoked on Wayfire session start: for accounts with no login password (`passwd -S` == `NP` or `unix_chkpwd` empty check), silently probes `oo7-daemon` once with an empty secret — unlocking brand-new or unencrypted `Login` keyrings with zero UI flash while leaving any explicitly password-encrypted keyring securely locked.
   * Initializes GTK lazily only when an interactive dialog is required, so silent blank-password unlock never fails or blocks on display initialization.
4. **Unified Kanso Acrylic Design System:**
   * Initialize the shared prompt style only for interactive requests. A theme change must preserve the prompt and the current masking state.
5. **Decoupled Headless Core:**
   * All `sx-aes-1` cryptography, D-Bus property parsing, prompt validation, queue state transitions, theme path resolution, and blank-password detection live in `kanso-prompter-core` with zero GTK/Wayland linkage and full headless unit tests.

---

## 2. CLI Interface

| Command | Behavior |
|---|---|
| `kanso-prompter [--idle-timeout <secs>]` | Default D-Bus-activated service mode owning `org.gnome.keyring.SystemPrompter` at `/org/gnome/keyring/Prompter`. Exits after `<secs>` idle (default `30`; `0` disables auto-exit). |
| `kanso-prompter unlock-blank [--dry-run] [--timeout-ms <ms>]` | One-shot session helper for accounts without a login password: if the user has a blank OS password and the default `oo7` collection is locked, performs a single silent empty-password unlock probe without displaying a window (silently dismissing if the keyring is encrypted with a custom password). |
| `kanso-prompter check [--json]` | **Headless verification mode** (zero `WAYLAND_DISPLAY`/`DISPLAY` required): runs an `sx-aes-1` round-trip self-test, inspects theme token paths, checks D-Bus service file installation, and reports blank-password account status. |
| `kanso-prompter --dry-run` | Headless summary of resolved service paths, idle timeout, and theme mode without acquiring a D-Bus name or opening a window. |
| `kanso-prompter demo [--mode unlock\|create\|confirm]` | Opens an interactive preview dialog locally (without D-Bus) to inspect Kanso Acrylic styling. |

---

## 3. Non-Goals

* Never depend on GNOME (`gnome-shell`, `libadwaita`, `gnome-desktop`, `gnome-keyring`, legacy `gcr`) or KDE (`kf5-*`, `kf6-*`, `plasma-*`, `kio`) packages.
* Never bypass password protection for accounts that have a password or for keyrings that have been encrypted with a password.
* Never log user passwords or decrypted secrets.

---

## 4. Automated Acceptance Contract

* `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` across the `apps/kanso-prompter` workspace.
* Headless CLI checks (`kanso-prompter check`, `kanso-prompter check --json`, `kanso-prompter --dry-run`, `kanso-prompter unlock-blank --dry-run`) succeed with `WAYLAND_DISPLAY` and `DISPLAY` unset.
* Built Arch package passes `scripts/check-pkg-deps.sh` with zero GNOME/KDE dependency bleed.
* Live Kanso OS verification: D-Bus activation of `org.gnome.keyring.SystemPrompter` starts `kanso-prompter`, `oo7-daemon` unlocks the `Login` collection cleanly via `sx-aes-1`, `kanso-prompter unlock-blank` unlocks an unencrypted/fresh `Login` keyring silently on blank-password accounts, and `kanso-prompter` exits cleanly after the idle timeout.

### Dialog controls

Use [kanso-ui](../kanso-ui/SPEC.md) for the standalone prompt, password
fields, choice, warning and actions. Password strength remains a local meter.
Run `shared_fields_preserve_password_validation_and_masking` in an isolated
GTK session to check that blank input is permitted, a mismatch disables
confirmation and cancellation clears both masked entries.
