fix(pixdecor): clip flush window button hover fills cleanly behind top light bevel and 1px outline

- Add `flush-buttons-bevel-clip.patch` so flush titlebar button hover fills are cut along the exact inner curve of the 1px window outline and inset 2px top light bevel (`outline_width + top_bevel_width`, matching `pixdecor_rounded_corners_t` `in_pad ∩ in_shifted`), keeping the white specular top bevel uninterrupted while preserving full edge-to-edge Fitts's Law hit targets.
- Re-center button glyphs vertically within the visible below-bevel button region and invalidate button surfaces on live `outline_*` / `top_bevel_*` option updates.
