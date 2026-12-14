# Kanso OS Native Applications

Standalone GTK3/Rust utilities built for Kanso OS with **zero GNOME or KDE runtime dependencies**.

## Required Structure per App (`apps/<name>/`)
1. `SPEC.md` — Goals, non-goals, CLI flags, and automated acceptance criteria.
2. Pure headless core crate/library (`<name>-core`) containing all business logic and config mutations, verified with `cargo test` without a display server.
3. Thin GTK3 UI layer plus CLI flags (`--check`, `--dry-run`, `--page <id>`) so AI agents and CI can validate behavior headlessly.
4. Matching Arch `PKGBUILD` under `packages/<name>/PKGBUILD`.

## Global UI rules

Follow the [global Kanso UI rules](../docs/design-system.md) for all native
apps and shell surfaces. Use [kanso-ui](kanso-ui/SPEC.md) for
shared GTK3 controls. Keep app-specific behavior and acceptance tests in the
app's spec. The [Studio index](../docs/design-system.md#studio-index) maps each
rule to an example in the optional [gallery](kanso-studio/SPEC.md).

Start new GTK3 windows with `kanso_ui::foundation::initialize` and retain the
returned style handle. See the [library spec](kanso-ui/SPEC.md) for multi-window
setup, isolated tests and source staging. Keep custom controls in the
[reviewed exception registry](../docs/design-system/exceptions.toml).
