# Kanso Archives

Kanso's GTK3 archive manager uses kanso-ui and a display-independent Rust
core. Open a local archive from Thunar or launch the app to choose files
or folders. The Thunar archive plugin passes its action, working directory
and selection through the installed kanso-archives.tap adapter.

## Workflows

- Create ZIP (default), 7z, TAR, TAR.GZ, TAR.BZ2, TAR.XZ and TAR.ZST.
  GZ, BZ2, XZ and ZST accept one ordinary file. ZIP and 7z accept a
  password. ZIP filenames stay visible. Encrypted 7z hides the headers.
  Enter a part size in MiB for a numbered ZIP or 7z set. Publish all parts
  together in a new .parts folder, returning the first volume. The writer
  needs temporary space for the complete archive and the parts.
- Keep parts together. Open .7z.001, .zip.001, a conventional split ZIP
  (.z01 plus .zip), or a RAR set (.part01.rar or .rar plus .r00).
  Opening a later part in the app resolves the first. Batch extraction
  deduplicates a selection of several volumes from one set.
- Browse, search below the current folder, select multiple entries and
  extract all or selected items. Enter opens a folder or extracts a file,
  Backspace goes up, Ctrl+F focuses search from the list and Escape
  cancels a job or closes the window. Packed sizes appear when available.
- Drop files or folders into the browser to add them at the root of a
  numbered revision. Drag selected members out to copy them. The private
  export lasts until the app closes. Add or remove entries through the
  actions menu to choose Save as New or Replace for a single ZIP, 7z or
  TAR archive. Verify the new archive before moving the original to Trash.
  The menu also displays properties and tests integrity by reading the data.
  Revisions rebuild files and directories. They do not preserve arbitrary
  archive metadata, comments or signatures.
- Extract Here starts immediately. Extract To offers destination, folder
  structure, optional enclosing folder and opening the destination. Keep
  a single existing top-level directory without double nesting. Each input
  archive in a batch is a separate job for file publication purposes.
- The libarchive adapter streams ZIP, TAR, compressed files and ISO.
  sevenz-rust2 handles 7z. unrar-rs handles RAR, including password-protected
  headers. Never pass a destination to a decoder. RAR, ISO and split sets
  are read-only. RAR creation, remote URIs, mounting, and launching embedded
  programs are out of scope.

## File safety

Only extract ordinary files and folders into a private staging tree.
Reject absolute paths, parent traversal, unsupported names, link and
device creation, and conflicting files within the tree. Never restore
ownership, set-ID bits or writable group permissions. Limit each operation
to 200,000 entries, 128 path components and 32 MiB of names. Default to
64 GiB of decoded data per archive. Allow a positive, per-operation GiB
override for extraction, edits and testing. Do not cap listing or creation
by decoded size. Check declared and streamed sizes including skipped data
in solid archives. Preflight known selected sizes against free space.
A failed or cancelled decode publishes nothing. With an enclosing folder
disabled, separate top-level items publish individually. Report partial
completion if a later placement fails.

Use Kanso Files to claim each destination without overwriting. Keep
both on extraction. On creation offer Save as New by default. Explicit
Replace requires an unchanged ordinary file and successful Trash after
the archive is written. Cancellation discards only private work files.
Report errors on the form and allow retry. Never pass passwords on argv.

## CLI

- No arguments opens the launcher. One archive opens the browser.
- Thunar uses `--compress FOLDER INPUT...`, `--extract-here FOLDER ARCHIVE...`
  and `--extract-to FOLDER ARCHIVE...`.
- Headless modes are `--check`, `--dry-run INPUT...`, `--list ARCHIVE`,
  `--test ARCHIVE`, `--create OUTPUT INPUT...`, and
  `--extract FOLDER ARCHIVE...`. Supply `--password-stdin` first to read
  one password line. Use `--extract-selected FOLDER ARCHIVE MEMBER...`
  for selected relative paths. Headless edits use `--add ARCHIVE INPUT...`
  or `--omit ARCHIVE MEMBER...` with an optional `--replace-original` prefix.
  Prefix a job with `--limit-gib N` to set the decode limit, or a creation
  with `--volume-mib N` for split output. Output directories must exist. Output paths go to
  stdout and errors to stderr with nonzero status.

## Acceptance tests

Run Cargo format, Clippy and workspace tests with the lockfile. Run
`python3 scripts/tests/test-kanso-archives.py [binary]` from the checkout
for 7-Zip and bsdtar interoperability, malformed archives, unsafe paths,
link rejection, integrity, and ISO when xorriso is available. Verify
creation, browsing, search and selection with the ignored GTK test through
`scripts/test-ui-apps.py` in both themes and text sizes. In a private
desktop exercise the three Thunar actions, MIME defaults, Trash recovery,
failed Trash and cancellation. Test split ZIP and 7z sets from later parts
and with missing parts. Check an encrypted-header RAR with no password, an
incorrect password and the correct password. Verify RAR volume order, SHA-256
or byte equivalence on extraction, link rejection and missing-volume errors. Use scripts/run-isolated-session.py for
all desktop tests.
