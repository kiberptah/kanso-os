# Kanso daemon socket ownership

This headless Rust library has no CLI, protocol or session management policy.
Each daemon holds the returned guard until its event loop stops. A second
instance must leave a live or ambiguous endpoint alone, including listeners
from older releases. A crashed process may leave a refused socket behind.
The next owner can reclaim it. Cleanup only unlinks the inode that was bound.

Run `cargo test` without a display to exercise contention, crash recovery,
mode bits, replacement and non-socket paths in private temporary directories.
