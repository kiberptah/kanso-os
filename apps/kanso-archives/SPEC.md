# Kanso Archives

Kanso's GTK3 archive manager uses kanso-ui and a display-independent Rust
core. Open a local archive from Thunar or launch the app to choose files
or folders. The Thunar archive plugin passes its action, working directory
and selection through the installed kanso-archives.tap adapter.

## Workflows

- Create ZIP (default), 7z, TAR, TAR.GZ, TAR.BZ2, TAR.XZ and TAR.ZST.
  GZ, BZ2, XZ and ZST accept one ordinary file. ZIP and 7z accept a
  password. ZIP filenames stay visible. Encrypted 7z hides the headers.
- Browse, search below the current folder, select multiple entries and
  extract all or selected items. Enter opens a folder or extracts a file,
  Backspace goes up, Ctrl+F focuses search from the list and Escape
  cancels a job or closes the window. Packed sizes appear when available.
- Drop files or folders into the browser to add them at the root of a
  numbered revision. Drag selected members out to copy them. The private
  export lasts until the app closes. The actions menu also creates copies without selected
  entries, displays properties and tests integrity by reading the data.
  Revisions rebuild files and directories. They do not preserve arbitrary
  archive metadata, comments or signatures.
- Extract Here starts immediately. Extract To offers destination, folder
  structure, optional enclosing folder and opening the destination. Keep
  a single existing top-level directory without double nesting. Each input
  archive in a batch is a separate job for file publication purposes.
- The libarchive adapter streams ZIP, TAR, compressed files, ISO and RAR.
  sevenz-rust2 handles 7z. For encrypted RAR data with readable headers,
  UnRAR supplies bytes through a pipe. RAR and ISO are read-only.
  Multi-volume archives, RAR header encryption, remote URIs, mounting,
  in-place mutation and launching embedded programs are out of scope.

## File safety

Only extract ordinary files and folders into a private staging tree.
Reject absolute paths, parent traversal, unsupported names, link and
device creation, and conflicting files within the tree. Never restore
ownership, set-ID bits or writable group permissions. Limit each operation
to 200,000 entries, 128 path components, 32 MiB of names and 64 GiB of
uncompressed data. Check streamed bytes as well as declared sizes.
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
  one password line. Output directories must exist. Output paths go to
  stdout and errors to stderr with nonzero status.

## Acceptance tests

Run Cargo format, Clippy and workspace tests with the lockfile. Run
`python3 scripts/tests/test-kanso-archives.py [binary]` from the checkout
for 7-Zip and bsdtar interoperability, malformed archives, unsafe paths,
link rejection, integrity, and ISO when xorriso is available. Verify
creation, browsing, search and selection with the ignored GTK test through
`scripts/test-ui-apps.py` in both themes and text sizes. In a private
desktop exercise the three Thunar actions, MIME defaults, Trash recovery,
failed Trash and cancellation. Use scripts/run-isolated-session.py for
all desktop tests.
