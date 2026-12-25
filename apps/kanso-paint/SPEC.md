# Kanso Paint

Native GTK3 image editor for drawing, annotations and basic photo editing.
Preserve editable objects, layer order, transformations and live filters in
versioned .kpaint projects. The canvas and checkerboard have an opaque backing.
Kanso's live theme supplies acrylic around the canvas. Offer opaque panels in
Paint Settings. This is a document application, with no resident service.
Print production, plugin hosting and Paint.NET file compatibility are out of scope.

## Commands
- `kanso-paint [FILE]` opens an image or project.
- `--check` exercises the editor without GTK initialization.
- `--dry-run [FILE]` validates a document without displaying or changing it.

## Acceptance
1. Create and reopen a project with multiple editable text and shape objects
   on one layer. Reselect and change one object, keeping the others unchanged.
2. Draw, paint and erase pixels. Move objects, change stacking order and edit
   layer and global filters. Check Ctrl+Z, Ctrl+Shift+Z, Ctrl+Y and History
   across edits, including a drag as one step and branching after undo.
3. Change size with the wheel over the pixel field. Scroll a panel outside
   the field without changing size. Save a palette, reopen and verify colors.
4. Toggle Dark, Light and opaque. Check that exported pixels stay identical.
5. Save a flat PNG directly. With live edits, preserve the original PNG and
   offer project saving. Export a composite without marking edits saved.
   Use the shared desktop picker for documents, layer imports, palettes
   and exports. Start in the current document’s folder and suggest the
   intended filename on Save. Exercise collisions, cancellation, failure
   and recoverability in isolation.
6. Run desktop tests only via scripts/run-isolated-session.py. Run the CLI
   smoke checks without a display.
7. Copy and cut an off-center elliptical area. Paste in place, including
   after changing zoom. Verify the mask, undo, paste into a new image and
   pasting from a different clipboard owner. Check width-only and height-only
   overflow, cancellation, proportional fitting and one-step undo of expansion.
   Drag each edge midpoint and verify the opposite edge stays fixed.
8. Check non-Latin shortcuts, unchanged typing in an entry, sparse brush
   motion, uniform stroke opacity and interrupted pointer capture. Verify
   the compact document row and the safe default in the close dialog.
9. Check rendered icon colors in Dark and Light. Turn off tool colors and
   reopen Paint. Verify monochrome icons, selection and unchanged history.
10. Right-click a layer or object, then try Shift+F10 on a different row.
    Verify that each opens the Layers toolbar menu for that target. Check
    keyboard navigation and Escape. Open the palette actions from Color and
    run a command. Close the brush settings with Escape, then use Ctrl+K
    to enter a query and run the first available match. Check that Down
    focuses a result, Escape clears a query and an empty search can close.
11. At 10 and 15 pt in both themes, exercise all 16 tools at 800 px and
    full width. Check for clipped labels, overlapping controls and sidebar
    width changes. Open enough long filenames to overflow the tab strip.
    Switch in both directions and check the active tab and unsaved mark.
    Long paths wrap in dialogs and can scroll without hiding the buttons.
12. With Move active and an object selected, use arrow keys on controls.
    Verify the artwork stays still. Check Enter and Escape in the color
    field, including invalid input and a return to canvas focus.
13. In Filters switch between Layer and Whole image. Verify the sliding face
    stays mapped during stack updates, respects disabled animations and hides
    in Layers and History. Collapse a filter and confirm its bypass checkbox
    stays usable. Check that full-width sliders fit at both text sizes.

## Workspace and editing

The left tool column stays one icon wide. The top strip changes with the
tool and wraps related controls together when space is tight. Brush hardness and smoothing are under More. Scroll on the Size field
to step by one pixel, or hold Ctrl for five. Precision trackpad deltas
accumulate. Brackets also adjust the current brush size. Click a color slot
to target primary or secondary. Right-drag paints the other color.
Brush, Clone and Eraser smooth fast turns and stop at the release point.
Set Smoothing to zero for straight segments between samples. Pencil stays
pixel-aligned. Each tab remembers its current paint target, zoom and pan.

The left toolbar groups selection and crop in blue, freehand tools in amber,
fill, gradient, eyedropper and clone in teal, and editable objects in violet.
Pan and Zoom stay neutral. Spacing and the active tool highlight remain
visible with **Color-code tool icons** turned off in Paint Settings.

Shortcuts follow Latin layouts such as AZERTY and QWERTZ. With another
script active, Paint uses the same physical key in a configured Latin
layout, falling back to standard US key positions. Text entry keeps the
active keyboard layout.

| Shortcut | Action |
| --- | --- |
| V, S, W, C | Move, select region, magic wand, crop |
| B, P, E | Brush, pencil, eraser |
| F, G, I, K | Fill, gradient, eyedropper, clone (Ctrl-click to sample) |
| T, U, L | Text, shapes, lines including curves and arrows |
| H, Z | Pan, zoom |
| Space + drag, Ctrl + wheel | Temporarily pan, zoom around the pointer |
| Ctrl+0, Ctrl+1 | Fit, actual pixels |
| Ctrl+K | Find a command |
| Ctrl+C, Ctrl+X, Ctrl+V | Copy, cut, paste in place |
| Ctrl+Shift+C, Ctrl+Alt+V | Copy flattened, paste into a new image |
| Ctrl+T | Transform an object or lift a pixel selection |
| Ctrl+Shift+N, Ctrl+J | New layer, duplicate |
| Ctrl+G, Ctrl+Shift+G | Group or ungroup objects in a layer |
| Ctrl+Z, Ctrl+Shift+Z or Ctrl+Y | Undo, redo |
| F6, F7, F8, F9 | History, Layers, Filters, toggle sidebar |
| Ctrl+S, Ctrl+Shift+S, Ctrl+Shift+E | Save, Save As, export |
| Ctrl+Tab, Ctrl+Shift+Tab | Next or previous document |

Layers contain ordered paint buffers, text and shapes. Select an item directly
with Move. Shift-click adds objects. Group members move together and remain
individually accessible from Layers. Drag rows to reorder or transfer items.
Select a layer heading for layer operations. A context menu on a selected
object keeps the rest of the selection. The eye and lock work independently.
Use Edit text or double-click a label to reopen its editor. Paint on top of a
shape to create a pixel item. Erase works on pixels. Use Rasterize a copy to
retain a hidden editable source. Cropping changes the frame and preserves
off-canvas content. Enter applies a crop, Escape cancels the current gesture.
Click to create a label that grows with its text. Drag to create a wrapping
text box. Projects remember the wrapping choice. Merge down checks whether
the pair's blend modes can retain the colors over lower layers.

New image (Ctrl+N) suggests the current clipboard image dimensions when
within canvas limits, otherwise 1024 × 768. Both fields remain editable.
Enter or keypad Enter in either size field applies the typed value and
creates a blank canvas, leaving the clipboard unchanged.

Paste selects movable objects on the active visible, unlocked layer. Keep
the copied position when it fits. Pasting a cut layer restores that layer.
If either dimension exceeds the canvas, offer proportional Fit to Canvas,
Expand Canvas without shrinking either dimension (within size limits), or
Cancel. Expansion and paste undo together. A new image starts at the region's
own origin. Drag a selection's edge midpoint to resize along one axis, or a
corner to resize both. Dragging a pixel selection handle lifts the pixels
and switches to Move.

Cutting or moving a pixel region acts on the targeted bitmap. On a transformed
bitmap, removing pixels first renders that bitmap at document resolution
including its off-canvas content. Undo restores its original transform.

In Filters the Layer and Whole image switch stays above the scrolling list.
Each filter has a tinted, collapsible panel with a bypass checkbox and
full-width controls. Add filter opens a compact command
menu with Light & Tone, Color, Blur, Detail and Effects submenus. Each filter
appears once. Opening or dismissing the menu leaves history unchanged.
Filters run in list order, first
within each layer, then across the visible composite. Adjust the controls,
toggle bypass, duplicate, reorder or remove a filter. Before temporarily
bypasses the displayed stack for comparison. Saving never uses that preview.
Color contains the current palette, recent colors and a document collection.
Its menu manages named palettes, extraction from artwork, JSON import/export,
GIMP palette import and palette undo/redo. The gear opens Paint Settings.

## History and files

Every document has its own in-memory timeline. Editing after a jump drops
the redo branch. History retains up to 128 states with a 384 MiB pixel and
selection buffer budget, keeping at least one undo even for a large image.
A brush stroke or filter slider drag is one step. View navigation, file
publication and preferences stay outside artwork history. Saved palettes are
per-user. Recovery copies are private to the user under the XDG cache folder.

Version 1 projects contain a signature, gzip-compressed length-prefixed JSON
scene metadata and straight RGBA8 pixel buffers. A project retains objects,
fonts by name, blend modes, groups and filter settings across sessions.
Undo timelines and temporary selections are session-only. A missing font
uses the system fallback. Embedded fonts and color profiles are unsupported.

A flat, representable PNG can be saved in place. Additional layers, custom
names, live objects, editable filters or a changed frame require a .kpaint
project. If a file changes during encoding, Paint stops the save. When
closing a modified image, Save is primary, Discard is destructive and
Cancel is the default.
Export renders the visible composite to PNG, JPEG (quality 92 on white)
or lossless WebP without marking the project saved. Raster codecs handle
still images only, in 8-bit RGBA, without metadata round trips. Files can
have at most 16,384 pixels per side and 40 megapixels. Native projects are
limited to 512 layers, 16,384 objects and 1 GiB of source pixels.
