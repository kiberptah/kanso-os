---
type: feat
scope: pixdecor,desktop,kanso-settings
---

Add an inset 2px top light bevel (matching the rounded-corner crescent bevel style of taskbar app icons) to all windows with a glassy Kanso header: `pixdecor` (`0.11.0.d74909d-6`) renders an analytical GLES2 SDF top light bevel (`top_bevel_width`, `top_bevel_color`, `inactive_top_bevel_color`) tucked inside the 1px outer outline that wraps smoothly around both top rounded corners and tapers to zero at the vertical sides on every decorated window with a visible header (floating, tiled, or maximized; excluded on fullscreen/headerless views), while GTK3 and GTK4 CSD glassy headers apply the matching CSS `inset 0 2px 0` bevel via Dark/Light `@kanso_top_bevel` / `@kanso_top_bevel_inactive` tokens synced atomically by `kanso-theme-toggle` and `kanso-settings`.
