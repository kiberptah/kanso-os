feat(pixdecor,wayfire,desktop): keep rounded corners on maximized windows

- Add `pixdecor/maximized_rounded_corners` (default `true`) via `packages/pixdecor/maximized-rounded-corners.patch`, preserving `rounded_corner_radius` clipping, curved top light bevel, flush button hover-fill bevel clipping, and corner button glyph centering when windows are maximized or tiled (while keeping fullscreen windows unrounded).
- Sync `pixdecor_rounded_corners` onto maximized/tiled non-ignored CSD toplevels (Firefox, Electron/Chromium, GTK3/GTK4 HeaderBar apps) so both SSD and CSD maximized windows share crisp uniform rounded corners.
- Update `packages/wayfire/acrylic-kawase.patch` (`plugins/blur/blur.cpp`) so the Acrylic blur and noise clip region honors `maximized_rounded_corners` for both SSD and maximized CSD views without corner blur halos.
- Set `maximized_rounded_corners = true` in default `configs/skel/.config/wayfire.ini`.
