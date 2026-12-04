fix(wayfire): apply 3/4 height snap-off when old tiled size is not smaller in either dimension

- Fix `compute_snap_off_geometry` in `packages/wayfire/move-snap-off-resize.patch` (`wayfire 0.11.0-1.17`) to trigger the keep-width / 3/4-height cut-from-bottom override whenever the previous windowed size is not smaller than the current tiled size in either dimension (`old.width >= cur.width || old.height >= cur.height`), instead of requiring both dimensions to be `>=` current.
- Expand `test/plugins/move/snap-off-test.cpp` to cover single-dimension cases including wide windows slightly shorter than the workarea height (e.g. `1823x1075` tiled into `932x1080`).
