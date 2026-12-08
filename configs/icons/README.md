# Kanso OS Systemic Papirus Monochrome Icons (`Kanso-Papirus`)

Kanso OS uses **Papirus** (`papirus-icon-theme` from Official Arch `[extra]`) system-wide for both **monochrome UI chrome icons** (`*-symbolic`, tray/panel, actions, window controls) and **colorful application, folder, and mimetype icons**, wrapped in a minimal overlay:

1. **Overlay Layer (`Kanso-Papirus-Dark` & `Kanso-Papirus-Light`):**
   * Inherits `Papirus-Dark,hicolor` (Dark mode) and `Papirus-Light,hicolor` (Light mode) directly so all native Papirus monochrome symbolic icons (`16x16/symbolic/*`–`32x32/symbolic/*`), mode-tuned panel tray icons (`nm-applet`, `blueman-tray`), window buttons (`window-*-symbolic`), and colorful app/folder/mimetype icons come directly from `papirus-icon-theme`.
   * Provides thin relative symlinks in `papirus-aliases.tsv` pointing into `/usr/share/icons/Papirus/` for the few Freedesktop `*-symbolic` names used by Kanso apps that are not present verbatim in stock `papirus-icon-theme`.
   * Provides curated Papirus-compliant programmatic app icon overrides emitted by `custom_app_icons.py` (currently `system-file-manager` / `org.xfce.thunar` across all 6 Papirus sizes `16`–`64` + `@2x`, pure flat Soft Pewter `#969696` / `#6e6e6e` open 3/4 folder with Blue/Green/Yellow sheets, zero gradients).
2. **Base Layer (`Inherits=Papirus-Dark,hicolor` / `Inherits=Papirus-Light,hicolor`):**
   * Supplies all Papirus monochrome UI icons (`FollowsColorScheme=true`, `.ColorScheme-Text` recoloring in GTK3/GTK4/Qt) and all application, desktop folder, device, and mimetype icons.

## Adding a Symbolic Icon Alias

1. Prefer standard `*-symbolic` names that already exist in `/usr/share/icons/Papirus/16x16/symbolic/`.
2. If a Kanso app requires a Freedesktop `*-symbolic` name missing from stock `papirus-icon-theme`, add a tab-separated alias row to `configs/icons/papirus-aliases.tsv` (`category`, `icon_name`, `papirus_rel_target`).
3. Run `python3 scripts/lint.py` — the icon audit verifies that **100%** of `*-symbolic` icons referenced across `apps/`, `configs/`, and `packages/sfwbar/` resolve to native Papirus SVGs or valid `papirus-aliases.tsv` symlinks.
