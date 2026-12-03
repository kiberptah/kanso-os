---
type: fix
scope: pixdecor
---

Patch `pixdecor` (`no-client-overlap.patch`) to remove the `+1px` titlebar height overhang in `deco-layout.cpp` and subtract the client interior rectangle from `cached_region` in `deco-subsurface.cpp`, eliminating the 1px double-composited seam at the bottom of translucent Acrylic app headers (both windowed and maximized).
