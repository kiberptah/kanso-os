---
type: fix
scope: desktop,kanso-settings
---

Match app window headers (`pixdecor` SSD titlebars and GTK3/GTK4 CSD `headerbar`/`.titlebar`) seamlessly to the `@kanso_bg` acrylic body color across Dark and Light modes and all Glass Surface Opacity levels by writing premultiplied Wayfire `wf::color_t` values (`rgb * alpha`) for `[pixdecor]` `fg_color`/`bg_color` and making GTK `headerbar`/`.titlebar` backgrounds transparent without `adw-gtk3`'s opaque gradient.
