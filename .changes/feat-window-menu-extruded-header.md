### Extruded Window Header Context Menu
- Upgraded `kanso-window-menu` to render as a canonical Kanso extruded surface (`~/.config/kanso/extruded.css`: `.kanso-extruded.host-window.seam-top` with automatic `.flush-left`/`.flush-right` at screen edges) growing seamlessly downward from the exact bottom edge of Kanso (`pixdecor`) window headers (`y = base-geometry.y`, horizontally clamped within the header span).
- Preserved detached floating Acrylic fallback (`.kanso-extruded.floating`) for CSD windows and whenever the header is too close to the screen bottom or narrower than the menu.
- Registered `kanso-window-menu` in `scripts/lint.py`'s `extruded.css` single-source-of-truth parity check and added unit + regression tests.
