### Shared Pre-Window Acrylic Blur for Extruded Window Header Menu
- Extended Wayfire's `acrylic-kawase.patch` (`plugins/blur/blur.cpp`) so `kanso-window-menu` surfaces extruded flush below a Kanso (`pixdecor`) window header share the host toplevel's exact pre-window `shared_blur_fb` texture in the same render pass (matching how taskbar extruded surfaces share `sfwbar`'s pre-panel blur).
- Eliminates double-blurring and double-tinting across the header-to-menu seam (including on opaque-body SSD windows and short windows where the menu extends past the window body).
