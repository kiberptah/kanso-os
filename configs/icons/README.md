# Kanso OS Systemic Icon Theme Wrapper (`Kanso-Dark` & `Kanso-Light`)

Kanso OS wraps the active upstream icon theme behind two stable, provider-agnostic Freedesktop icon theme names — **`Kanso-Dark`** and **`Kanso-Light`** — defined in a single source of truth: [`theme.toml`](theme.toml).

## Architecture

1. **Single Source of Truth (`configs/icons/theme.toml`):**
   * Declares the stable wrapper names (`Kanso-Dark`, `Kanso-Light`), the backing Arch package (`papirus-icon-theme`), the inherited upstream icon themes (`Papirus-Dark,hicolor` / `Papirus-Light,hicolor`), and the symbolic alias map (`papirus-aliases.tsv`).
   * Every system config (`gtk-3.0`, `gtk-4.0`, `qt5ct`, `qt6ct`, `50-kanso.gschema.override`, `kanso-regreet.toml`), `kanso-theme-toggle`, `kanso-desktop-config.install`, and Kanso Rust app references **`Kanso-Dark` / `Kanso-Light`** (enforced fail-closed by `scripts/lint.py`).
   * Swapping the backing icon pack system-wide requires editing **only** `configs/icons/theme.toml` (plus `depends` in `packages/kanso-desktop-config/PKGBUILD` and `aliases_file` if needed) — with zero config churn or user `$HOME` migration.
2. **Wrapper Layer (`Kanso-Dark` & `Kanso-Light`, built by `build-themes.py`):**
   * Inherits `Papirus-Dark,hicolor` (Dark mode) and `Papirus-Light,hicolor` (Light mode) directly so all native Papirus monochrome symbolic icons (`16x16/symbolic/*`–`32x32/symbolic/*`), mode-tuned panel tray icons (`nm-applet`, `blueman-tray`), window buttons (`window-*-symbolic`), and colorful app/folder/mimetype icons come straight from `papirus-icon-theme`.
   * Emits thin relative symlinks from `papirus-aliases.tsv` pointing into `/usr/share/icons/Papirus/` for the few Freedesktop `*-symbolic` names used by Kanso apps that are not present verbatim in stock `papirus-icon-theme`.
   * Emits curated Papirus-compliant programmatic app icon overrides from `custom_app_icons.py` (currently `system-file-manager` / `org.xfce.thunar` across all 6 Papirus sizes `16`–`64` + `@2x`).

## Adding a Symbolic Icon Alias or Switching Backing Packs

1. Prefer standard `*-symbolic` names that already exist in `/usr/share/icons/Papirus/16x16/symbolic/`.
2. If a Kanso app needs a Freedesktop `*-symbolic` name missing from the backing pack, add a tab-separated alias row to `configs/icons/papirus-aliases.tsv` (`category`, `icon_name`, `target_rel_path`).
3. Run `python3 scripts/lint.py` — the icon audit verifies that `theme.toml`, all system configs, `kanso-theme-toggle`, `kanso-desktop-config`, Rust app fallbacks, and **100%** of repo `*-symbolic` icons are consistent and covered.
