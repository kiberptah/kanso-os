# Launcher search configuration

Shared Rust library for Settings and Launcher. No process, UI, global key
bindings or CLI of its own. Defaults and validation are the same for both
consumers. Store only search preferences in `kanso/launcher-search.json`
under the configuration directory so editing pinned apps cannot undo changes.

Check with `cargo test --locked`. Check default and custom shortcuts, two
separate namespaces for triggers and target aliases, URL templates, language
tag syntax, precedence, recovery from invalid edits and atomic round trips.
Use `kanso-launcher search QUERY --json` for end-to-end headless checks.
