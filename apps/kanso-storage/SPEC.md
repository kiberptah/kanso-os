# Kanso Storage

Native disk analyzer. Launch with an optional folder, or open a
mounted volume from Settings. No drive mounting or system changes.
Use --check and --dry-run headlessly, or --summary PATH for a real scan.
Verify the tree, file groups, linked treemap, drive switching, cancellation,
folder zoom and unreadable entries in dark and light themes. Test sparse files,
hard links, symlinks and mount boundaries. The privileged scanner only returns
file metadata after system authorization. Never elevate the GTK process.

## Integration and accounting

- Settings → Storage & Drives passes a mount path to the desktop entry. Also
  test a directory with spaces through Thunar → Send To → Kanso Storage.
- Scan regular files and sum allocated blocks once per inode. Skip links,
  nested mounts and snapshots. Include Kanso's home, log and package-cache
  subvolumes when on the same Btrfs device. The drive summary uses filesystem
  counters. Metadata, shared extents, snapshots and unreadable directories
  can make it differ from the scan. Totals do not predict reclaimable space.
- Change drives during a scan and verify that old results never reappear.
  Open a folder or dense map group by double-clicking. The parent button goes
  back up. Zoom to resolve files below the pixel limit. Empty files remain
  in the tree. Large folders are split into numbered ranges.
- Include protected files is offered for incomplete volume scans. It runs
  the installed scan helper via pkexec. Declining preserves existing results.
  The helper accepts only local volume roots. It never reads file contents.
- While scanning, a centered spinner covers the map and the root is visible
  immediately. Expand incoming folders before sizes are known. The preview
  shows up to 4,096 folders. Finishing restores the selection in folder mode.
  Stop and failure clear the preview. Protected rescans keep previous results.

## Removing files

Right-click a regular file in the tree or treemap in either view. The
context menu targets the clicked file. Menu or Shift+F10 opens it for the
selected row. Verify that folders and blank space never open a previous
file’s menu. Choose Move to Trash or press Delete to move it to Trash. Shift+Delete or Delete
Permanently opens a warning with the path and Cancel focused by default.
Folders, groups and scans in progress never offer removal. Check device,
inode and change time before removal. All changes run as the desktop user,
even after a protected scan. Success starts a fresh unprivileged scan.

Run the ignored GTK test under an isolated session with Broadway. Verify
Cancel preserves the file, permanent confirmation removes it, blocked Trash
leaves the original intact and a trashed file can be recovered with its
contents intact. The core tests also cover stale results and symlinks.
