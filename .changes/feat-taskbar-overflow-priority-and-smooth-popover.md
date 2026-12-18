# Taskbar Overflow Priority & Smooth Extruded Popover

- Default taskbar overflow now moves SNI tray icons (apps with tray icons) into the `⋯` overflow popover first while keeping taskbar app icons and fixed system widgets (Audio, Language, Clock, Notifications, Show Desktop) visible on the bar, falling back to spilling taskbar apps only if monitor bounds still require it.
- Added live overflow priority switching (**Tray icons** vs **Taskbar apps**) in both the taskbar context menu (`Hide on overflow` submenu and direct right-click menu on `⋯`) and **Kanso Settings → Taskbar** (`Hide on Overflow`, plus `kanso-settings taskbar --overflow <tray|apps>`).
- Eliminated overflow popover jitter and jagged extrusion by removing the nested `GtkScrolledWindow`/`GtkViewport` sub-`GdkWindow`, caching layer-shell/CSS geometry on the open popover, realizing before first measurement, and excluding `kanso-overflow-backdrop` from Wayfire `[blur] blur_by_default`.
