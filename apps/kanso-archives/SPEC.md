# Kanso Archives

Kanso's GTK3 archive manager uses kanso-ui and a display-independent Rust
core. Double-click a local archive in Thunar to extract it beside the original.
Use Open Archive to inspect it, or launch the app to choose files
or folders. The Thunar archive plugin passes its action, working directory
and selection through the installed kanso-archives.tap adapter.

## Workflows

- Create ZIP (default), 7z, TAR, TAR.GZ, TAR.BZ2, TAR.XZ and TAR.ZST.
  GZ, BZ2, XZ and ZST accept one ordinary file. ZIP and 7z accept a
  password. ZIP filenames stay visible. Encrypted 7z hides the headers.
  Enter a part size in MiB for a numbered ZIP or 7z set. Publish all parts
  together in a new .parts folder, returning the first volume. Write parts directly,
  including the 7z header, without a second full-size temporary archive.
  Confirm passwords on creation and use the eye icon to reveal or hide them.
  Keep creation settings under Advanced options. Show a colored warning beside
  Destination when the predicted output exceeds free space. Include required
  and available sizes, and refresh asynchronously when the folder changes.
  Disable Extract for a confirmed shortage and recheck every two seconds
  while blocked. Restore it when space is sufficient or unknown. Keep the
  final preflight check. Count selected outputs or the full batch using known sizes only.
  Size the extraction form to its contents. Share the bottom row between
  actions and progress controls without a permanent conflict hint. Prompt before browsing or extracting an
  encrypted archive. Check the password against encrypted headers or a
  small encrypted member without writing files. Allow retry and reuse the
  verified password for extraction. Check a batch before writing any output.
- Keep parts together. Open .7z.001, .zip.001, a conventional split ZIP
  (.z01 plus .zip), or a RAR set (.part01.rar or .rar plus .r00).
  Opening a later part in the app resolves the first. Batch extraction
  deduplicates a selection of several volumes from one set.
- Browse, search below the current folder, select multiple entries and
  extract all or selected items. Enter or double-click opens a folder
  or sends a private copy of a non-executable document or media file to
  its default viewer. Use Save As to keep edits. Temporary files last
  until the archive window closes.
  Open at the saved browser size with only the archive name in the title.
  Defer mapping during fast inspection. Show progress for slow reads.
  Backspace goes up. The search toggle or Ctrl+F from the list replaces
  the path with search without shifting the list. Double-click the path to
  search and click blank space to dismiss it. Match names including implicit folders, or paths
  for queries containing a slash. Escape cancels a job, exits search or
  closes the window. Use the arrows for folder history.
  Use Thunar-style breadcrumbs with “Archive” at the root,
  the current folder highlighted and scroll arrows and wheel support for
  long paths. Fade only edges with hidden crumbs. Hovering must preserve
  the scroll position. Keep the filename in the window title. Space navigation
  icons like Thunar, inset row icons and size Extract to its label.
  Sort by name, size, packed size or modification time. Large searches
  run on workers, discard stale results and page through 512 results at
  a time. Selections are local to the visible page. Window and column sizes
  are saved in the user configuration directory. Item properties show the
  selected path and available metadata.
- Dropping files or folders asks before adding them to the current folder.
  Cancel is the default. Add to Archive verifies a replacement, moves the
  previous file to Trash and reopens the same path with a saved status. Drag selected members out to copy them. The private
  export lasts until the app closes. Ctrl+C and Ctrl+V use GTK file URIs
  to copy to or from Thunar. Right-click items for Copy, Item properties,
  Rename and Remove. Right-click empty space for Paste, New folder and
  Add items. Support the keyboard menu key. Combine files and folders by
  dropping or picking them in the same Add items dialog. Edits offer
  Save as New or Replace for a single ZIP, 7z or TAR archive. Verify the new archive before moving the original to Trash.
  Keep the path bar borderless and hide unused progress, status and paging rows.
  Use a compact opaque Info popover. The Open icon precedes Back and Forward. The bottom row pairs archive
  totals with Info and extraction. Info shows properties and explains the
  integrity test. Mark success with a checkmark in the status area.
  Revisions rebuild files and directories. They do not preserve arbitrary
  archive metadata, comments or signatures.
- Offer Compress to ZIP for ordinary files and folders. Group Open Archive and
  Extract Archive... in the archive menu. The latter opens the destination
  form. Keep named extraction and testing available via the CLI. Immediate creation and extraction
  keep both on conflict. Quick tests allow password retries.
- Two GUI jobs run at
  once per user session. Further jobs wait in launch order. Pause, resume
  and cancel at worker checkpoints. Minimize to keep working with taskbar
  progress and notifications on background completion or failure.
- Double-click extracts immediately. Extract Archive... preserves nested folders
  and offers a destination, optional enclosing folder and opening the result.
  From the browser, Return replaces Cancel and reopens the same archive
  folder. Standalone forms retain Cancel. Keep
  a single existing top-level directory without double nesting. Each input
  archive in a batch is a separate job for file publication purposes.
- The libarchive adapter streams ZIP, TAR, compressed files and ISO.
  Prefer valid UTF-8 for ZIP names, including unflagged names. Decode legacy
  non-UTF-8 ZIP names as CP437 before normal path and conflict checks.
  sevenz-rust2 handles 7z. unrar-rs handles RAR, including password-protected
  headers. Never pass a destination to a decoder. RAR, ISO and split sets
  are read-only. RAR creation, remote URIs, mounting, and launching embedded
  programs are out of scope.

## File safety

Only extract ordinary files and folders into a private staging tree.
Reject absolute paths, parent traversal, unsupported names, link and
device creation, and conflicting files within the tree. Never restore
ownership, set-ID bits or writable group permissions. Limit each operation
to 200,000 entries, 128 path components and 32 MiB of names. Apply no default decode cap. For an explicit CLI budget,
check declared and streamed sizes including skipped data
in solid archives. Skip unselected entries when possible. Independent 7z
blocks and non-solid RAR entries can be skipped. Streamed formats may still
need to traverse earlier bytes. Preflight selected sizes against free space.
On insufficient space, show a modal with the archive name, required and
available space and the shortfall in human-readable units. OK or Escape
returns to the extraction form, which owns the destination selector. If the
disk fills during writing, report the failure without guessing sizes.
Use “Ensure new folder” for one archive and “Extract each archive
into a separate folder” for a batch.
A failed or cancelled decode publishes nothing. With an enclosing folder
disabled, separate top-level items publish individually. Report partial
completion if a later placement fails.

Use Kanso Files to claim each destination without overwriting. Keep
both on unattended extraction. On interactive extraction show the proposed
numbered name and default to Save as New. Allow Skip and apply either
choice across subsequent conflicts in the job. Require explicit confirmation
per ordinary file for Trash-backed Replace. Never replace a whole folder.
On creation offer Save as New by default. Explicit
Replace requires an unchanged ordinary file and successful Trash after
the archive is written. Cancellation discards only private work files.
Report errors on the form and allow retry. Never pass passwords on argv.

## CLI

- No arguments opens the launcher. One archive opens the browser.
- Open With Kanso Archives and desktop MIME launches browse the archive.
  Thunar uses `--auto-extract [ARCHIVE]` for implicit activation. Without a file
  it launches the app. With a file it uses Extract Here, including collision
  numbering, free-space checks and password retries.
  Show progress after 300 ms and report errors immediately. Keep the
  extraction form at the same size during progress, retries and completion.
  Show the result and Show in Files and Done actions in place.
- Thunar uses `--compress FOLDER INPUT...`, `--extract-here FOLDER ARCHIVE...`
  and `--extract-to FOLDER ARCHIVE...`. The native extension passes
  `--quick-zip`, `--quick-extract` or `--quick-test` followed by a local
  folder and one or more paths.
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
desktop exercise the Thunar actions and double-click extraction, MIME defaults, Trash recovery,
failed Trash and cancellation. Test split ZIP and 7z sets from later parts
and with missing parts. Check an encrypted-header RAR with no password, an
incorrect password and the correct password. Verify RAR volume order, SHA-256
or byte equivalence on extraction, link rejection and missing-volume errors. Use scripts/run-isolated-session.py for
all desktop tests.

Exercise password mismatch and masked entry fields, sorting, paging and
rapid search changes with 20,000 entries in GTK. Verify selective budgets,
nested changes, file conflicts, paused cancellation, queue order and
recoverability. Check viewer dispatch and both clipboard directions with
the Wayfire integration script.
