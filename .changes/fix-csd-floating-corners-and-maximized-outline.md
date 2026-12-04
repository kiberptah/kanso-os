fix(pixdecor,wayfire): round floating CSD windows and keep full border when maximized

- Add `packages/pixdecor/csd-corners-and-maximized-outline.patch` so `pixdecor_rounded_corners` applies uniformly to all non-ignored floating and maximized/tiled toplevel windows (both SSD and CSD — Electron/Chromium, Firefox, Telegram, GTK3/4 CSD, and future apps) while staying disabled on fullscreen views.
- Keep the crisp 1px rounded window outline (`outline_width`) drawn around the entire perimeter of maximized/tiled windows (including all four rounded corners) and preserve flush button hover-fill bevel/outline clipping in `compute_header_frame_insets`.
- Draw matching `pixdecor` rounded drop shadows on floating CSD windows that provide client shadow padding around `xdg_surface` geometry without producing clipped corner shadows on flush-buffer CSD apps, and repaint CSD outlines immediately on focus changes.
- Update `packages/wayfire/acrylic-kawase.patch` (`plugins/blur/blur.cpp`) so floating CSD windows also clip Acrylic blur and noise grain to `rounded_corner_radius`.
