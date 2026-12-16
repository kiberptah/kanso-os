# Kanso Files

Headless Rust library for user files. There is no standalone executable or
CLI. Callers own the destination directory, selection, and consent checks.

- `move_to_trash` asks GIO to create a recoverable Trash entry. Propagate
  failures to the user and leave the file in place. Never retry as a delete.
- `move_to_new_name` publishes a file on the same filesystem using Linux
  `RENAME_NOREPLACE`. On collision, retry with a number before the final
  extension, starting at 2. Continue unpadded counters below 1000. Return the
  actual path to the caller. A cross-device move requires a staged copy.
- Internal caches, generated metadata and in-place document saves are outside
  this library's scope.

Run `cargo test --locked --manifest-path apps/kanso-files/Cargo.toml` to
verify numbering, collision handling (including broken links), and failures.
The [AppImage tests](../kanso-appimage/SPEC.md) exercise real Trash metadata
and failure handling in a disposable home. The UI app staging script includes
this library for consumers with a direct crate dependency.
