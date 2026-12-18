feat(settings,icons): tint folders with system accent color or neutral gray (never default blue)

Default `/usr/share/icons/Kanso-{Dark,Light}` folder icons to Papirus neutral gray across sizes 16–512 px so Thunar folders are never blue by default, and add a **Folder Color** (`Accent` | `Gray`) setting in `kanso-settings` Appearance (`appearance#folders` and `--folder-color <accent|gray>`) that dynamically recolors Papirus folder SVGs to match any chromatic system accent via live-reloading per-user A/B icon theme overlays (`~/.local/share/icons/Kanso-{Dark,Light}-{a,b}`).
