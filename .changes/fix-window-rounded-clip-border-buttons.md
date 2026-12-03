---
type: fix
scope: pixdecor,desktop,kanso-settings
---

Clip entire `pixdecor`-decorated application surfaces to the rounded window perimeter via a GLES2 SDF view transformer, render a crisp 1px Dark/Light-aware rounded window outline (`outline_width`, `outline_color`, `inactive_outline_color`) and continuous outer drop shadow, inset titlebar window control buttons dynamically away from rounded corners, and keep GTK3/GTK4 popup/tooltip shells and SwayNC notification windows transparent so sharp corners never protrude behind rounded cards or app windows.
