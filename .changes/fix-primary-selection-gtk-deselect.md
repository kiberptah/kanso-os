---
type: fix
scope: wayfire
---

Avoid sending `zwp_primary_selection_source_v1.cancelled` when `[input] primary_selection = false` ignores a client's primary-selection request, fixing instant text deselection on `Ctrl+A` and selection gestures in GTK3 entries such as the `kanso-launcher` search bar while keeping primary selection disabled.
