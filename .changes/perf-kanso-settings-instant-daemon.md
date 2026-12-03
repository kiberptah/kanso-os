# Instant Kanso Settings startup via lazy pages, async probes, and resident daemon

- Switched `kanso-settings` to lazy on-demand `GtkStack` page construction (`homogeneous=false`) so startup only builds the active page instead of all 12 categories upfront.
- Eliminated blocking UI-thread startup work:
  - Replaced `GtkFileChooserButton` on the Wallpaper page with a lightweight button opening `FileChooserDialog` on demand, and moved wallpaper thumbnail decoding off-thread with built-in backdrop deduplication.
  - Collapsed font discovery from 3 `fc-list` spawns into a single asynchronous `fc-list` pass with lazy popover row construction in `FontPickerButton`.
  - Moved utility page system probes (`lspci`, `nmcli`, `systemctl`) off the UI thread and deferred `System Updates` checks until the Updates page is visited.
- Added resident hidden daemon mode (`kanso-settings daemon`, plus `hide`, `reload`, `status`, `quit`, and `--no-daemon`), autostarted by Wayfire (`settings = kanso-settings daemon`) and live-reloaded by `kanso-theme-toggle` so opening Settings via IPC skips GTK initialization completely.
