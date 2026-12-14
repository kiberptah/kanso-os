# Kanso OS Native Applications

Standalone GTK3/Rust utilities built for Kanso OS with **zero GNOME or KDE runtime dependencies**.

## Required Structure per App (`apps/<name>/`)
1. `SPEC.md` — Goals, non-goals, CLI flags, and automated acceptance criteria.
2. Pure headless core crate/library (`<name>-core`) containing all business logic and config mutations, verified with `cargo test` without a display server.
3. Thin GTK3 UI layer plus CLI flags (`--check`, `--dry-run`, `--page <id>`) so AI agents and CI can validate behavior headlessly.
4. Matching Arch `PKGBUILD` under `packages/<name>/PKGBUILD`.

## Design reference

[Kanso Studio](kanso-studio/SPEC.md) is the optional interactive gallery for
the [Kanso design system](../docs/design-system.md). Its [kanso-ui library](kanso-studio/crates/kanso-ui/)
owns reusable GTK3 controls. Use [`kanso_ui::category`](kanso-studio/crates/kanso-ui/src/category.rs)
for primary navigation, category names and group headings. Compare them in
**Foundations → Typography** with `cargo run --manifest-path apps/kanso-studio/Cargo.toml --bin kanso-studio -- --page type`
from the repository root on Kanso OS.
