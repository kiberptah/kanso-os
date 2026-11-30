# Kanso OS Native Applications

Standalone GTK3/Rust utilities built for Kanso OS with **zero GNOME or KDE runtime dependencies**.

## Required Structure per App (`apps/<name>/`)
1. `SPEC.md` — Goals, non-goals, CLI flags, and automated acceptance criteria.
2. Pure headless core crate/library (`<name>-core`) containing all business logic and config mutations, verified with `cargo test` without a display server.
3. Thin GTK3 UI layer plus CLI flags (`--check`, `--dry-run`, `--page <id>`) so AI agents and CI can validate behavior headlessly.
4. Matching Arch `PKGBUILD` under `packages/<name>/PKGBUILD`.
