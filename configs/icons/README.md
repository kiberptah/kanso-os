# Kanso OS Systemic Monochrome Icons (`Kanso-Fluent`)

Kanso OS separates **small monochrome UI chrome icons** from **colorful application, folder, and mimetype icons** using a two-layer Freedesktop icon theme stack:

1. **Top Layer (`Kanso-Fluent-Dark` & `Kanso-Fluent-Light`):**
   * Provides monochrome `*-symbolic` icons (launcher, settings, taskbar, switcher, prompter, Thunar toolbar, GTK dialogs) plus monochrome tray/menu chrome (`nm-applet`, `blueman-applet`, `sfwbar` taskbar actions), sourced from **Microsoft Fluent UI System Icons** (`https://github.com/microsoft/fluentui-system-icons`, MIT license — see `LICENSE.fluent-ui-system-icons`), pinned in `fluent-manifest.tsv`.
   * Also provides curated Papirus-compliant programmatic app icon overrides emitted by `custom_app_icons.py` (currently `system-file-manager` / `org.xfce.thunar` across all 6 Papirus sizes `16`–`64` + `@2x`, pure flat Soft Pewter `#969696` / `#6e6e6e` open 3/4 folder with Blue/Green/Yellow sheets, zero gradients).
   * Materialized from a single source of truth at package time by `build-themes.py` so GTK `*-symbolic` icons recolor dynamically and non-symbolic tray/menu/Qt icons adapt cleanly between Dark (`#ececec`) and Light (`#212121`) modes.
2. **Base Layer (`Inherits=Papirus-Dark,hicolor` / `Inherits=Papirus-Light,hicolor`):**
   * Provides all colorful application icons, desktop folders, devices, and file-type mimetypes (`papirus-icon-theme` from Official Arch `[extra]`).

## Adding or Updating a Monochrome Icon

1. Add a tab-separated row to `configs/icons/fluent-manifest.tsv` (`category`, `icon_name`, `svg_file`, `upstream_asset_path`).
2. Run `python3 scripts/sync-fluent-icons.py` to fetch/verify any new SVG from the pinned upstream commit.
3. Run `python3 scripts/lint.py` — the symbolic-icon audit automatically verifies that **100%** of `*-symbolic` icons referenced across `apps/`, `configs/`, and `packages/sfwbar/` are mapped in `fluent-manifest.tsv` with zero missing or orphaned SVGs.
