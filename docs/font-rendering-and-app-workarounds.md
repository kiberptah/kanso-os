# Font Rendering Architecture & App-Specific Workarounds

Kanso OS tunes Linux font rendering system-wide so text looks crisp, balanced, and consistent across Wayland, GTK, Qt, terminals, and web browsers—especially on **1080p (1×) displays**, where Linux font rasterization is noticeably more sensitive to hinting, subpixel antialiasing, and variable-font weight quantization than on HiDPI screens.

This document defines:

1. **What Kanso OS solves systemically** at the OS and desktop level.
2. **Where upstream engine boundaries begin** (things no OS configuration can fix globally).
3. **Documented app-specific workarounds** for third-party applications—such as Electron/Chromium apps—that do not follow OS-level font settings.

---

## 1. Systemic OS-Level Font Pipeline

Kanso OS manages typography and font rasterization across four coordinated layers.

### 1.1 `kanso-settings` Fonts Presets & FreeType Properties

The **Fonts** page (`kanso-settings --page fonts` and headless `kanso-settings fonts`) atomically synchronizes:

* **Font Rendering presets:** `Smooth (Default)`, `Balanced Dense (Windows)`, `Crisp (ClearType v40)`, `Soft (macOS / HiDPI)`, and `Classic Sharp (GDI v35)`.
* **Subpixel Antialiasing (orthogonal):** `RGB` (default for standard 1× LCD monitors), `Grayscale (OLED / HiDPI)`, and `BGR`.
* **Stem Weight (7–12 pt):** FreeType stem darkening (`Off`, `Balanced (DirectWrite)`, `Standard Dense (Dark Mode)`) written to `~/.config/environment.d/60-kanso-fonts.conf` (`FREETYPE_PROPERTIES`), sourced by `kanso-session` and `/etc/profile.d/50-kanso-session.sh`, propagated into live `systemd`/`dbus` user environments, and explicitly injected into spawned apps by `kanso-launcher`.
* **Cross-toolkit sync:** GTK3/GTK4 `settings.ini` and `gsettings`, `qt5ct`/`qt6ct`, Fontconfig, `foot.ini`, `kanso/typography.css` (shared by `sfwbar` and all native Kanso shell apps including `kanso-notifications`), `hyprlock`, and Wayfire `pixdecor`.

### 1.2 Non-Clobbering Fontconfig Layering

`/etc/fonts/conf.d/50-user.conf` loads per-user fragments in `$XDG_CONFIG_HOME/fontconfig/conf.d/*.conf` **before** `$XDG_CONFIG_HOME/fontconfig/fonts.conf`. Kanso OS structures its Fontconfig files around that load order so OS updates and `kanso-settings` changes never overwrite manual user overrides:

| Layer | Path | Owner | Purpose |
| --- | --- | --- | --- |
| System variable-font baseline | `/etc/fonts/conf.d/65-kanso-variable-fonts.conf` | `kanso-desktop-config` | Scoped per-family `variable=true` rules for bundled variable fonts (`Adwaita Sans`, `Google Sans`, `Google Sans Code`, `Google Sans Flex`, `Inter Variable`). |
| Managed user font settings | `~/.config/fontconfig/conf.d/50-kanso-settings.conf` | `kanso-settings` | Family aliases (`sans-serif`, `monospace`, script companions), rendering preset rules (`hintstyle`, `rgba`, `lcdfilter`), and dynamically generated per-family `variable=true` rules for every variable font currently installed on the machine. |
| Manual user overrides | `~/.config/fontconfig/fonts.conf` | User (unmanaged) | Loaded last; preserved untouched by `kanso-settings` (legacy Kanso-managed `fonts.conf` files containing the managed marker are automatically retired on next `kanso-settings` apply). |

### 1.3 Why `variable=true` Must Be Scoped Per Family

Variable TrueType/OpenType fonts register both their variable master (`index=0`, `variable=True`) and static named instances (`Light`, `Regular`, `Medium`, `Bold`, `variable=False`) in Fontconfig's cache. Without `variable=true` on a variable family's pattern, Fontconfig snaps continuous CSS weights (for example, `350` → Fontconfig weight `55`) down to the nearest static named instance (`Light 300`, `index != 0`), making body text look noticeably thinner and harsher than intended.

> **Critical invariant — never set `variable=true` globally or with default `qual="any"`:**
> In Fontconfig's matcher priority table, `FC_VARIABLE` outranks both `FC_FAMILY` and `FC_CHARSET`.
> * A global `<edit name="variable"><bool>true</bool></edit>` breaks static-only families (`JetBrainsMono Nerd Font`, `Noto Sans`, `Plus Jakarta Sans`, `Geist`, etc.).
> * Even a per-family `<test name="family" compare="eq">` using the default `qual="any"` hijacks static sans-serif fonts (`Noto Sans`, `Inter`, `Plus Jakarta Sans`) because Fontconfig's `45-generic.conf` appends `sans-serif` → `Google Sans` to their fallback list.
> * Without an absent-`charset` guard, single-glyph fallback queries (e.g. `Google Sans:charset=1f600` for emoji or `charset=3042` for Japanese) also prefer a variable font lacking the glyph over a static fallback font that covers it.
>
> Kanso OS therefore **always** scopes `variable=true` with `qual="first"` and an absent-`charset` guard (`qual="all"` is vacuously true when `charset` is absent and false when a glyph-fallback query supplies a `charset`):
> ```xml
> <match target="pattern">
>   <test name="family" qual="first" compare="eq"><string>Google Sans Flex</string></test>
>   <test name="charset" qual="all" compare="eq"><charset><int>0</int></charset></test>
>   <edit name="variable" mode="assign"><bool>true</bool></edit>
> </match>
> ```

### 1.4 Bundled Variable Fonts & Default UI Font Separation

Kanso ships pinned, checksum-verified OFL variable font packages with zero AUR dependency:

* `ttf-google-sans` (`Google Sans`, default UI font)
* `ttf-google-sans-flex` (`Google Sans Flex`, 5-axis variable font: `ROND,opsz,slnt,wdth,wght`)
* `ttf-google-sans-code` (`Google Sans Code`, variable monospace Regular + Italic)
* `inter-font` (`Inter` / `Inter Variable`)

`Google Sans` and `Google Sans Flex` are intentionally kept separate (never aliased to each other). `Google Sans Flex` defaults its `opsz` axis to `18`, which looks vertically squashed at 13–14 px in apps that do not activate optical sizing (see Section 2.1), whereas `Google Sans` renders well at UI sizes everywhere.

### 1.5 Exact `app_id` Matching in Wayfire Translucent Window Rules

In `configs/skel/.config/wayfire.ini` and `kanso-settings` (`acrylic.rs`), `rule_electron_acrylic` uses exact Wayfire matching (`app_id is "code" | app_id is "code-oss" | app_id is "discord" | app_id is "obsidian"`) rather than substring `contains "code"`. This prevents unrelated Electron or coding applications (such as `T3Code` or `opencode`) from inadvertently receiving 90% window alpha and washed-out text contrast.

---

## 2. Upstream Boundaries (What Cannot Be Fixed at the OS Level)

Even with an optimal OS Fontconfig, FreeType, and Wayland setup, several rendering differences happen **inside** third-party browser/Electron engines and application CSS and cannot be overridden system-wide by Kanso OS:

### 2.1 Chromium / Electron Bare Local Variable-Font Axis Bug (Linux)

On Linux, when a Chromium/Electron app references a locally installed variable font with a bare CSS rule (`font-family: "Google Sans Flex"`), Blink resolves it through `FontCache::CreateFontPlatformData` (`font_cache_skia.cc`), which does **not** invoke `FontCustomPlatformData::ResolveVariations()`. As a result, Chromium silently ignores:

* `font-optical-sizing: auto` (leaving `opsz` stuck at its `fvar` default—e.g. `18` instead of `14`),
* `font-variation-settings` (`wdth`, `ROND`, `slnt`), and
* continuous `wght` values (`350`, `490`, `550`, `650`).

No Chromium CLI flag, environment variable, or Fontconfig rule fixes this globally. By contrast, declaring an explicit `@font-face` rule with `src: local("<PostScriptName>")` (or a bundled WOFF2/TTF `url(...)`) routes through Blink's `LocalFontFaceSource` → `FontCustomPlatformData`, where all variable axes and optical sizing work identically to web fonts.

### 2.2 Chromium 152+ / Electron 44+ Fontations (Skrifa) Migration

Modern Chromium (152+) and Electron (44+) builds replace FreeType with Rust **Fontations / Skrifa** for font rasterization (zero imported `FT_*` symbols in the binary). Consequently:

* `FREETYPE_PROPERTIES` stem darkening (`cff:no-stem-darkening=0`, `autofitter:no-stem-darkening=0`, `truetype:interpreter-version=40`) improves **GTK3/GTK4, Qt5/Qt6, Firefox, Pango, and `foot`**,
* but is **not read** by modern Electron/Chromium binaries.

### 2.3 App-Hardcoded `-webkit-font-smoothing` & Composited Text Layers

On 1080p (1×) monitors, LCD RGB subpixel antialiasing triples effective horizontal resolution for small text. Two common app-level CSS patterns silently disable it—and neither Fontconfig nor GTK settings can override them:

1. **Hardcoded `-webkit-font-smoothing: antialiased`:** Commonly enabled for macOS Retina aesthetics, this forces grayscale antialiasing on Linux 1× screens, making text look noticeably thinner, softer, and fuzzier.
2. **Compositor layer promotion over text:** Applying `backdrop-filter`, `mask-image`, grain/noise overlays, translucent alpha backgrounds, or transparent `overflow-y: auto` scroll containers over text forces Blink to demote that subtree from LCD RGB subpixel AA to grayscale AA.

### 2.4 Optional Per-App Chromium / Electron Launch Flags

When troubleshooting a specific Electron or Chromium app on 1080p Linux, two per-app flags can be evaluated (intentionally **not** forced globally because they carry app-specific trade-offs):

* `--ozone-platform=wayland` (or `--ozone-platform-hint=auto`): runs natively on Wayland instead of XWayland, avoiding blurry compositor scaling.
* `--disable-prefer-compositing-to-lcd-text`: instructs Blink to prefer LCD RGB subpixel AA over composited scrolling layers inside `overflow: auto` containers (trade-off: higher CPU raster work during scrolling).

---

## 3. Documented App-Specific Workarounds

### 3.1 T3 Code (Electron 44 / Chromium 152 on 1080p Linux)

**Why it diverges from OS rendering:**

* T3 Code defaults `"fontSmoothing": true` (applying `-webkit-font-smoothing: antialiased`) while hiding the Font Smoothing toggle in its Linux settings UI.
* Its default UI layers `mask-image` (`.topbar-scroll-fade`), `backdrop-filter` (`[data-slot="composer-shell"]::before`), `--surface-grain`, and transparent `overflow-y: auto` scrollers over message and composer text, demoting them off LCD RGB subpixel AA on 1× monitors.
* Using bare `font-family: "Google Sans Flex"` hits Chromium's Linux bare-local-font variable-axis bug (Section 2.1).

**Install-exclusive workaround (`~/.t3/userdata/`):**

1. **Disable forced grayscale smoothing & translucent glass** in `~/.t3/userdata/client-settings.json`:
   ```json
   {
     "fontSmoothing": false,
     "glassOpacity": 100
   }
   ```
2. **Route local variable fonts through `@font-face` (`LocalFontFaceSource`)** inside your custom theme (`~/.t3/userdata/themes/<theme>.json`) using the exact PostScript names of Kanso's packaged variable masters:
   ```css
   @font-face {
     font-family: "Google Sans Flex";
     font-style: oblique 0deg 10deg;
     font-weight: 100 1000;
     font-stretch: 92% 100%;
     src: local("GoogleSansFlex-Regular");
   }

   @font-face {
     font-family: "Google Sans Code";
     font-style: normal;
     font-weight: 100 1000;
     src: local("GoogleSansCode-Regular");
   }

   @font-face {
     font-family: "Google Sans Code";
     font-style: italic;
     font-weight: 100 1000;
     src: local("GoogleSansCode-Italic");
   }
   ```
   With `@font-face` in place, Chromium activates `FontCustomPlatformData::ResolveVariations()`, so `font-optical-sizing: auto` (`opsz=14`), `font-variation-settings` (`"wdth" 92`, `"ROND" 20`, `"slnt" -10`), and continuous weights (`350`, `490`, `550`, `650`) render identically to bundled web fonts.
3. **Unblock LCD RGB subpixel AA on 1× screens** in the same theme's custom CSS:
   * Force `-webkit-font-smoothing: subpixel-antialiased !important` on `html, body`.
   * Remove `--surface-grain`, `mask-image`, `backdrop-filter`, and composer `::before` / `::after` translucent overlays.
   * Give scrollable text containers (`.messages-timeline-scroll`, `.composer-tiptap`, and sidebar `[data-slot="scroll-area-viewport"]`) explicit opaque `background-color` values matching the canvas/composer card.

### 3.2 General Checklist for Other Electron / Chromium Apps

If another third-party Electron/Chromium app still renders poorly on 1080p Linux despite Kanso's system settings:

1. Confirm it is running natively on Wayland rather than XWayland (`--ozone-platform=wayland`).
2. Confirm its Wayland `app_id` is not unintentionally matched by a compositor translucency rule in `~/.config/wayfire.ini`.
3. Check the app's settings or custom CSS for `-webkit-font-smoothing: antialiased` and disable it on 1× monitors.
4. When using variable fonts in custom app CSS, bind them via `@font-face` with `src: local("<PostScriptName>")` (discoverable via `fc-list '<Family>' postscriptname variable index`).
5. Avoid transparent scroll containers, `backdrop-filter`, and `mask-image` directly over small body text on 1× displays.

---

## 4. Verification & Ownership Summary

### Quick Verification Commands

```bash
# 1. Variable fonts must resolve to their variable master (index=0, variable=True)
#    even for fractional/intermediate CSS weights (CSS 350 -> FC weight 55; CSS 550 -> FC weight 140)
fc-match -f '%{family} | style=%{style} | index=%{index} | variable=%{variable} | hintstyle=%{hintstyle} | rgba=%{rgba}\n' \
  'Google Sans:weight=140'
fc-match -f '%{family} | style=%{style} | index=%{index} | variable=%{variable}\n' \
  'Google Sans Flex:weight=55'
fc-match -f '%{family} | style=%{style} | index=%{index} | variable=%{variable}\n' \
  'Inter Variable:weight=55'

# 2. Static-only fonts & glyph fallback (emoji/CJK) must NEVER be hijacked by variable-font rules
fc-match -f '%{family} | variable=%{variable}\n' 'JetBrainsMono Nerd Font'
fc-match -f '%{family} | variable=%{variable}\n' 'Noto Sans'
fc-match -f '%{family} | variable=%{variable}\n' 'Google Sans:charset=1f600'
fc-match -f '%{family} | variable=%{variable}\n' 'Google Sans:charset=3042'

# 3. Verify PostScript names used by Chromium @font-face local() workarounds
fc-list ':postscriptname=GoogleSansFlex-Regular:scalable=true' file index variable
fc-list ':postscriptname=GoogleSansCode-Regular:scalable=true' file index variable
```

### OS-Managed vs. Install-Exclusive Boundary

| Path / Artifact | Scope | Tracked in `kanso-os`? |
| --- | --- | --- |
| `/etc/fonts/conf.d/65-kanso-variable-fonts.conf` | System-wide (`kanso-desktop-config`) | Yes |
| `~/.config/fontconfig/conf.d/50-kanso-settings.conf` | User desktop (`kanso-settings` + `skel`) | Yes |
| `~/.config/environment.d/60-kanso-fonts.conf` | User session (`kanso-settings` + `skel`) | Yes |
| `/usr/share/fonts/TTF/GoogleSans*.ttf` | System packages (`ttf-google-sans{,-flex,-code}`) | Yes |
| `~/.config/wayfire.ini` (`rule_electron_acrylic`) | User desktop (`kanso-settings` + `skel`) | Yes |
| `~/.config/fontconfig/fonts.conf` | Manual user overrides | No (preserved untouched) |
| `~/.t3/userdata/{client-settings.json,themes/*.json}` | Third-party app workaround (T3 Code) | No (install-exclusive; documented here) |
