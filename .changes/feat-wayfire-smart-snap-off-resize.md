feat(wayfire): smart 3/4 snap-off sizing when moving tiled or maximized windows

- Add `packages/wayfire/move-snap-off-resize.patch` (`wayfire 0.11.0-1.15`) so dragging a non-maximized tiled window off its slot keeps the current width and shrinks height to 3/4 (cut from bottom, with the WM top edge anchored to the pointer) whenever the stored pre-tiling windowed size is not smaller than the current tiled size in any dimension.
- When moving a maximized window off its maximized state and the restore target exceeds 3/4 of the workarea's width or height (or no prior windowed size exists), resize to 3/4 of the workarea width and height instead of restoring the oversized unmaximized geometry.
- Retarget active `grid` live-resize (`type = resize`) animations cleanly around the drop point when a snapped-off window is released mid-animation, and add `doctest` unit tests in `test/plugins/move/snap-off-test.cpp`.
