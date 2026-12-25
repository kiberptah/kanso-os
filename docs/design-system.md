# Kanso UI global rules

**Use depth for surfaces, space for grouping and color for state.** People
should be able to find the current choice, the next action and keyboard
focus without reading every label.

This is the single source of truth for shared UI decisions across Kanso OS.
Apply it to native apps, the shell, new controls and Kanso's toolkit themes.
The [platform plan](custom_arch_wayland_system_plan.md) owns compositor and
toolkit constraints. App specs own task-specific behavior and acceptance tests.
Record a new shared decision here, update its implementation and show it in
[Studio](../apps/kanso-studio/SPEC.md). Historical baseline notes live in the
[Studio review log](design-system/studio-review.md).

[Studio's index](#studio-index) separates production references, examples and
experiments. Studio is optional and uses simulated data. Its sample text,
timers, item counts and comparison variants stay local to the gallery.

## Implementation owners

| What to change | Where to change it |
| --- | --- |
| Appearance, per-mode material and accent values | [Settings core](../apps/kanso-settings/crates/kanso-settings-core/src/acrylic.rs) and the [Dark](../configs/skel/.config/kanso/tokens-dark.css) and [Light](../configs/skel/.config/kanso/tokens-light.css) defaults |
| Type scale and icon theme | [typography.css](../configs/skel/.config/kanso/typography.css) and [theme.toml](../configs/icons/theme.toml) |
| Attached surfaces and shell corners | [extruded.css](../configs/skel/.config/kanso/extruded.css) and Settings-generated [geometry.css](../configs/skel/.config/kanso/geometry.css) |
| Reusable GTK3 widgets, spacing and interaction | [kanso-ui](../apps/kanso-ui/src/lib.rs), [segmented](../apps/kanso-ui/src/segmented.rs), [toggle](../apps/kanso-ui/src/toggle.rs), [settings layout](../apps/kanso-ui/src/settings.rs), [focus](../apps/kanso-ui/src/focus.rs), [sidebar](../apps/kanso-ui/src/sidebar.rs), [dropdown](../apps/kanso-ui/src/dropdown.rs) and [dialogs](../apps/kanso-ui/src/dialog.rs) |
| Native control geometry, lighting and states | [components.css](../apps/kanso-ui/src/components.css) with [Dark adjustments](../apps/kanso-ui/src/components-dark.css) |
| Toolkit equivalents | [GTK3](../configs/skel/.config/kanso/gtk-3.0.css), [GTK4](../configs/skel/.config/kanso/gtk-4.0.css) and [Kvantum](../configs/kvantum/) |
| Examples and experiments | [Studio pages](../apps/kanso-studio/crates/kanso-studio-ui/src/pages.rs) and [gallery styles](../apps/kanso-studio/crates/kanso-studio-ui/src/studio.css) |

## Native app integration

All GTK3 app crates depend on the independent [Kanso UI library](../apps/kanso-ui/SPEC.md).
Use [foundation::initialize](../apps/kanso-ui/src/foundation.rs) for a new
single-window app. Retain the handle to keep live styles active. For resident
and multi-window apps, install one live style per screen and bind focus on
each interactive window. The [exception registry](design-system/exceptions.toml)
records custom controls, providers, compact layouts and toolkit limits. Explain why the
shared behavior does not fit before adding a narrow exception. Run
`python3 scripts/lint.py --only ui` to check ownership and stale entries.
Register the exact selector for each local override, including descendant
selectors and individual states in a comma list. Remove empty records when
the last exception goes away. Use shared buttons with `add_action_widget`
for GTK dialog responses so their roles and keyboard behavior stay consistent.

The live loader watches user theme and GTK files, including atomic replacements.
Changing the system palette, typography or geometry updates running clients.
Settings inherits the live GTK palette at theme priority to avoid masking it.
Studio previews a chosen mode independently. Both use the shared controls.
Keep app-specific reactions such as redrawing the calendar canvas or updating
the launcher's icon cache in the application. Component code and styles are
compiled into each consumer, so changing them requires rebuilding those apps.
A gallery edit stays local until a shared treatment is approved.

Extend shared controls before adding app-specific styling. Keep business
logic, data and page navigation in the app. Preserve toolkit-native editing,
accessibility, inactive and multi-selection behavior in other toolkits.
The [platform plan](custom_arch_wayland_system_plan.md#acrylic-context-menus-popups--tracked-tradeoffs)
records GTK popup limits, Qt artwork and reload requirements, and custom
toolkits that draw their own menus.

## Color and materials

Dark is the default. Support Light at the same time. The active palette
import is `~/.config/kanso/tokens.css`. Load installed defaults for the chosen
mode before user overrides. GTK's live theme wrappers load the mode files,
the overlay with typography and extrusions, then generated geometry. Leave
mode imports out of the startup-only GTK user stylesheet. Use
`kanso-theme-toggle` for system changes. Never edit generated geometry by hand.
Studio reads the requested mode directly, then layers the shared type,
extrusions, geometry, controls, gallery styles, watched file and CSS lab.
Its previews leave the desktop mode and other apps untouched.

Use semantic roles for colors. Keep the chromatic palette limited to the
user's accent (`@kanso_accent` family) and destructive/urgent (`@kanso_urgent`
family) roles; keep all other chrome, surfaces and ordinary information,
success or warning messages neutral grayscale with explicit icons and wording.
Centralize any new role in both modes and the Settings generator. Keep local
artwork and experiments out of the palette.

| Intent | Roles and use |
| --- | --- |
| Text | `@kanso_fg` for content, `@kanso_fg_muted` for supporting text and `@kanso_fg_disabled` for unavailable controls |
| Accent | Pair solid `@kanso_accent` with `@kanso_accent_fg`. Use `@kanso_accent_text` for colored text or icons on ordinary surfaces. |
| Interaction | `@kanso_control_bg`, `@kanso_hover`, `@kanso_pressed` and `@kanso_active` for base, hover, press and persistent selection. Use `@kanso_accent_hover` for a hovered selection. |
| Focus and edges | `@kanso_focus_ring` for keyboard cues, `@kanso_control_edge` for control edges, `@kanso_border` and `@kanso_border_hi` for boundaries |
| Chrome | `@kanso_outline` for windows, `@kanso_shell_outline` for shell frames, `@kanso_top_bevel` and `@kanso_top_bevel_inactive` for the lit edge |
| Consequences | `@kanso_urgent`, `@kanso_urgent_subtle` and `@kanso_urgent_hover` for errors and destructive actions. Explain the consequence in text. |

Paint one acrylic background per outer surface. Wayfire supplies blur. Keep
content opaque and avoid stacking translucent window fills. Respect the user's
opacity and opaque mode without imposing a global minimum opacity floor; where
low opacity over bright or busy backgrounds lowers legibility, strengthen text
or its local backing instead. Let inactive windows recede without losing selection.

| Surface | Treatment |
| --- | --- |
| Window | `@kanso_bg` with a top bevel. Settings owns shell and window radii. |
| Elevated | `@kanso_bg_elevated` with a soft top highlight. A `.ku-panel` has 14 px corners. Let the sidebar tint rise from clear below the header to full by the first row. Keep the fade fixed while the list scrolls. |
| Attached | Use `.kanso-extruded` with the parent fill, normally `@kanso_bg_bar`. Match the host with `.host-window` or `.host-elevated`. Square the joining edge with `.seam-*`, omit its border and bevel the opposite edge. Square screen corners with `.flush-*`. Use `.floating` when detached. |
| Floating | Use `@kanso_bg_menu` for command menus and `@kanso_bg_popover` for other popovers. Give each surface one frame. See [menus and dialogs](#menus-and-dialogs). |
| Recessed | Give entries, wells, switch tracks and slider rails an inset face. Use `@kanso_bg_recessed` for fields and wells. |
| Raised | Light buttons, dropdowns and grips from above. Put the shallow shadow below the face. Keep choice rows flat. |

## Layout and typography

Use logical pixels. Start with **4 / 8 / 12 / 16 / 24 / 28 / 32**. Use
`GAP` (12) between an icon and label or sibling settings, 16–20 inside groups,
`SECTION` (24) between general sections and about 32 at a page edge.
Wrap or stack before clipping controls. Keep the main reading direction
free of horizontal scrolling at larger text sizes. Follow
[stable layout and zero state-driven resizing](#stable-layout-and-zero-state-driven-resizing)
so targets and containers stay fixed when text, focus, category or control state changes.

### Stable layout and zero state-driven resizing

Never resize a dialog, menu, popover, panel or neighboring control when the
user switches categories, toggles options, changes selection, hovers, focuses
or triggers live count or status updates.

- **Lock container geometry:** Give modal cards, dialogs, popovers and panels
  a fixed width (and stable height across state switches) so long entry text,
  changing match counts, status messages or error strings never grow or shrink
  the window. Ellipsize dynamic status labels, scroll long text inside entries
  instead of widening them, and reserve fixed minimum widths for dynamic action
  buttons (such as `Select` vs `Select 14` or `Apply` vs `Applying…`).
- **Keep controls and presets static in place:** Show the full preset or
  category set rather than dynamically hiding absent items and reflowing the
  grid. Keep conditional options (such as **Add to current selection** or
  unavailable quick-bar actions) in their slot as disabled controls instead of
  adding or removing rows between states.
- **Keep typography and box metrics constant across states:** Never change
  `font-weight`, `font-size`, padding, margins or border width on hover,
  active, selected or focus states. Express state through color, surface fill
  and border tint only.
- **Verify invariance in tests:** Graphical tests for dialogs, menus and
  category switchers should assert that container width and height remain
  unchanged across category switches, long inputs, error states and option
  toggles.

Use **Quiet** for settings. Follow Sound's hierarchy. Group the current device,
mute, level and value together, then show the unframed device list. Put
secondary adjustments under a collapsed disclosure. Use
`kanso_ui::settings::page`, `group`, `line`, `Summary` and `disclosure`.
Allow 28 px between settings sections (`SECTION_GAP`), 8 below headings,
6 above grouped sliders and 3 above descriptions. Single- and two-line
rows start at 40 and 56 px and grow with content. Prefer alignment and
headings to repeated dividers, cards and instructions.

Use the system font and relative sizes. Defaults are Google Sans for UI
and JetBrains Mono Nerd Font for monospace. One rem follows the user's UI
font. Use these classes directly and keep size and weight in the shared scale.

| Purpose | Role | Usage |
| --- | --- | --- |
| Window title | `.kanso-window-title` | Shared with client headers and pixdecor |
| Page title | `.kanso-page-title` | One per page, 1.65 rem |
| Category name | `.kanso-subtitle` | Primary destination or named app category, 1.2 rem bold |
| Category group | `.kanso-body-medium.ku-muted` | Organizing label, 1 rem medium and muted |
| Settings section | `.kanso-subtitle` | Meaningful group of settings |
| Subsection | `.kanso-heading` | Secondary group or general section |
| Setting or device | `.kanso-body-lg` | Primary row label |
| Body | `.kanso-body` | Controls, values and essential help, 1 rem |
| Action or value | `.kanso-body-medium` | Percentages and action labels. The primary button raises the weight to 600. |
| Supporting | `.kanso-body.ku-muted` | Additional information at body size |
| Caption | `.kanso-caption.ku-muted` | Occasional secondary metadata, 0.9 rem |
| Technical identifier | `.kanso-monospace` | Token names, code and identifiers |

Reserve micro text for compact indicators. Use symbolic icons from the
active icon theme. Give icon actions a tooltip and accessible name that
reflect the current action. Connect labels and useful descriptions to
controls. Keep important instructions and errors visible without a tooltip.

### Category navigation

Use [`kanso_ui::category`](../apps/kanso-ui/src/category.rs).
Use `row` for selectable destinations such as Sound, `heading` for a named
category above its contents such as Accessories, and `group` for organizers
such as Hardware & desktop, All apps, Pinned or A–Z dividers. Keep headings
out of selection and keyboard traversal. Wrap long names while keeping icons
and counts visible. Selection and focus leave the type unchanged.

## Controls and interaction

### Actions and choices

- Start actions at 36 px high and icons at 36 × 36. Compact toolbar actions
  start at 30 px. Actions and choice rows use 9 px corners. Compact list rows
  start at 36 px plus 3 px padding above and below.
- Use `Action::Primary` for the main action, with a solid accent and stronger
  hover and press contrast. Use top-lit neutral `Secondary` for alternatives,
  transparent `Quiet` for low emphasis and `Destructive` for consequential
  operations. Keep disabled actions flat and outside keyboard navigation.
- With staged edits, Apply commits, Cancel restores the last committed value
  and Reset changes the pending value. Keep immediate actions direct and
  provide recovery for reversible changes. Keep browsing history separate
  from edit undo and redo.
- Use flat hover, pressed and selected fills. The current value, a default,
  hover and keyboard focus can refer to different rows. Keep a checkmark
  where it identifies the committed choice while the user browses.
- In tabbed content, show the active tab with a flat tint and underline.
  Keep the view choice when switching collections. Use `kanso_ui::Segmented`
  (`segmented`, `with_icons`, or `icon_only` with tooltips and accessible names
  for narrow headers) for mutually exclusive mode and view switches: a subtle
  dome top-lit sliding face (`7 px` corners, `6 px` compact, `7 px` compact
  icon-only; `@ku_segment_face` with a gentle gloss gradient, soft bottom edge
  and `@kanso_shadow` lift) inside a recessed `10 px` track (`9 px` compact,
  `3 px` padding, `2 px` compact icon-only) sized to match `36 px` standard and
  `30 px` compact actions (`.ku-segmented`), supporting Left/Right arrows
  (mirrored in RTL), Home/End, disabled-item skipping, rapid switching and
  immediate snapping when GTK animations are off.
  Use `Segmented::accented()` for a higher-emphasis current choice. Keep
  the same geometry and motion, with `@kanso_accent` on the sliding face
  and `@kanso_accent_fg` for its label, icon and keyboard cue. Thunar uses
  this treatment for the current folder tab in each pane. Breadcrumbs and
  ordinary segmented controls keep the neutral subtle dome face.
- Use `kanso_ui::Toggle` (`Toggle::new`, `Toggle::with_icon`, or
  `Toggle::icon_only`, with `.compact()` for toolbar and pane headers) for
  latched toolbar toggles: a raised top-lit keycap seated inside an intruded
  recessed well (`.ku-toggle`), matching `Segmented` — resting muted inside the
  well when off, lifting to a lit keycap with `@kanso_accent_text` icon when on,
  and staying flat and muted when disabled.
- Use **Subtle dome** (matching `kanso_ui::Segmented`: borderless
  `@ku_segment_face`, gentle gloss gradient, `1 px` top bevel, soft bottom edge
  and light shadow) for checkboxes and radio buttons. Pressing seats the face
  1 px below the glass without moving the label. Keep the whole label
  clickable. Show a dash for mixed state and a solid accent dot for a selected
  radio. Skip disabled choices.

### Fields and values

- Use a recessed `.ku-entry` for text and search. Preserve the inset face
  while editing. Show invalid input with an error edge and an inline reason.
  Keep the last valid preview. Disable dependent controls without discarding
  their values. Explain empty results and offer a way back.
- Keep number steppers separate from editing the digits. Stepping must
  preserve pointer feedback without flashing a caret or selection. Mark the
  chosen swatch explicitly. Let Escape or Tab cancel shortcut capture. Global
  shortcuts still belong in `wayfire.ini`.
- Keep calendar accent distinct by purpose: in a date picker, fill the
  selected date with solid `@kanso_accent` and outline today
  (`@kanso_accent_edge`), committing forms with side effects on day activation
  or Apply. In the taskbar calendar, fill today with solid `@kanso_accent` and
  outline the day being browsed.
- Use `settings::toggle` for switches. Keep the recessed track neutral in both
  states. Only the raised thumb takes `@kanso_accent` when on, including in
  the GTK3 and GTK4 overlays. Support click, drag and Space.
- Use `slider`, `range` or `style_range` for horizontal scales. Center a
  raised 10 × 18 top-lit keycap (`@ku_key_face`, 5 px corners) carrying a
  centered 2 × 8 accent line on an intruded 6 px recessed well
  (`@kanso_bg_recessed`), matching the GTK3 and GTK4 toolkit overlays. Fill to
  the current value in accent, dim both the fill and keycap line when muted
  (`.ku-muted`), seat the keycap while dragging and keep the displayed value in
  sync. In scrollable lists, let the wheel scroll the list without accidentally
  editing a value.

### Menus and dialogs

#### Taskbar flyouts

Build interactive sfwbar panels with the [shared flyout controller](../packages/sfwbar/taskbar-flyout.patch).
Call `bar_flyout_new` once with the panel builder and hover preference, then
`bar_flyout_bind` for each taskbar button. Widgets own content and commands.
The controller owns the layer window, attached styling, input and motion.

- **Click** once to open or pin a preview, again to close. The taskbar
  dismisses outside presses and leaves the trigger to its single click
  handler. Keep the panel closed until a new click or pointer entry.
- **Hover** treats the trigger and panel as one area. Cancel pending timers
  on click or unmap. A pinned panel stays open across pointer movement.
- **Directional controls** point toward the desktop when closed and back
  toward the taskbar when open. The tray chevron opens upward on a bottom
  bar, downward on a top bar, rightward on the left and leftward on the
  right. It opens on click or when a tray icon is dragged over it.
- **Tray dragging** keeps the icon under the pointer across surfaces while
  its neighbors slide into place. Keep the cursor free of captions. Preview
  the icon at its destination size in an accent-filled cell. Shift neighbors
  and wrap rows before release.
  Use a soft fill on the chevron and leave the drawer frame unchanged.
  Commit the previewed order on release.
  Dropping outside both surfaces preserves the original placement and order.
- **Motion** slides the intact panel perpendicular to the current taskbar
  edge. Use the [shared animator](../packages/sfwbar/extruded-surfaces.patch)
  for opening and closing. Release input on dismissal, keep the seam joined
  until the final frame, and reverse from the current position if reopened.
  Snap immediately when GTK animations are disabled.

All these panels use `kanso-extruded-flyout`. [Wayfire](../configs/skel/.config/wayfire.ini)
excludes that role from overlay fades. Run `python3 scripts/lint.py --only ui`
to check ownership, trigger bindings and compositor rules. The [isolated
playback test](../scripts/tests/test_sfwbar_media.py) checks the slide frame,
rapid reopening, reduced motion and click behavior. The [tray drawer
test](../scripts/tests/test_sfwbar_tray_drawer.py) checks the rendered
chevron, panel seam, drag feedback and live reordering on all four edges.

#### Floating command menus

Context menus, submenus, Power and section actions share the launcher’s
[menu surface](../configs/skel/.config/kanso/extruded.css) in both themes.
Use the same surface at every row density.

In native Kanso GTK3 apps, build command menus and submenus with
`kanso_ui::context_menu()`. Use `actions_menu()` for Settings actions.
Add simple items with `append_command()` or attach native GTK menu items for
icons, checks and submenus. Use `icon_menu_button()` for an icon trigger.
GTK handles arrow keys, activation and Escape. For a row context menu,
support both right-click and the keyboard's Menu key or Shift+F10.

Keep interactive panels such as search, sliders and color editors separate.
Record custom popovers, popup windows and any exception to the shared menu
constructor in the [exception registry](design-system/exceptions.toml).
The UI lint check examines the constructor even inside a styling helper.

- Fill the menu once with `@kanso_bg_menu`. The palette mixes 40% of the
  double-alpha popover color (capped at full opacity) into the original.
  Default opacity is 70% in Dark and 95.2% in Light. Fully transparent
  and opaque settings stay at their endpoints.
- Use a 1 px `@kanso_shell_outline`, the live shell radius (10 px by
  default) and a 2 px inset top bevel in `@kanso_top_bevel`. Follow the
  user's window outline, separate shell outline or disabled outline setting.
- Cast two shadows in `@kanso_shadow`, `0 3px 7px` and `0 8px 18px`.
  GTK3 reserves space for both on the transparent popup decoration.
  GTK4 draws them on `popover.menu > contents`. Keep the shadow outside
  the input region and leave the parent in place when a submenu opens.
- Keep attached panels flush with their parent. Dropdowns, tooltips,
  dialogs and interactive popovers retain their own treatments. See the
  [toolkit limits](custom_arch_wayland_system_plan.md#acrylic-context-menus-popups--tracked-tradeoffs)
  for Kvantum and app-drawn menus.

#### Command menu spacing

**Snug (C)** is the application menu standard. At the default text size,
20 px of content plus 3 px of padding above and below gives a 26 px row.
Use 8 px horizontal padding, no row margins and 4 px frame padding.
Settings keeps the row corners 4 px inside the shell radius (6 px by
default, clamped at zero). Separators use a 1 px line and 3 px vertical
and 6 px horizontal margins. Allow larger content to grow.

Use **quiet bare marks** for check and radio items inside floating command
menus across GTK3 and GTK4: leave unchecked rows free of boxes or borders
(`transparent` fill, edge and mark), and show only a bare checkmark, dash
or bullet in `@kanso_accent_text` (`@kanso_fg_disabled` when disabled) on
active rows. Reserve **B · Extruded** indicators for dialogs, forms and
settings.

**Quick bar (F)** puts Cut, Copy, Paste, Rename and Move to Trash in one
row of five equal columns above C rows. Reserve this for Thunar's file
and folder selections. Give each command at least 30 × 30 px, a
translated accessible name and a tooltip with its active shortcut when
available. Keep disabled commands in place. Keep permanent deletion
separate and explicitly labeled.

**Default (A)** stays on the taskbar. Use a 6 px frame, 26 px minimum
content height, 40 px minimum width, 4 px vertical and 10 px horizontal
padding, 1 px vertical margins and 8 px row corners for a 36 px row.
Separators use a 1 px line and 4 px vertical and 8 px horizontal margins.
The labels, icons and checkmark columns determine menu width.

| Surface | Production rule |
| --- | --- |
| Application menus and submenus | Use C in the [GTK3 overlay](../configs/skel/.config/kanso/gtk-3.0.css) and [GTK4 menu popovers](../configs/skel/.config/kanso/gtk-4.0.css). |
| Thunar | Use [F on file and folder selections](../packages/thunar/selection-quick-bar.patch). Keep C on backgrounds, in Trash, in file choosers, on tabs and sidebars, and in submenus. |
| Taskbar, app icons, workspaces, keyboard layouts, clock, sound, Now Playing, overflow and tray commands | Use the Default (A) block in [sfwbar.config](../configs/skel/.config/sfwbar/sfwbar.config) for every menu and submenu rendered by sfwbar. [Settings](../apps/kanso-settings/crates/kanso-settings-core/src/taskbar.rs) embeds that block when writing any bar layout. Keep the workspace canvas and interactive panels separate. |
| Launcher and Power | Existing [launcher rules](../apps/kanso-launcher/crates/kanso-launcher-ui/src/style.rs) have 44 px rows. |
| Window title bar | The [window menu](../apps/kanso-window-menu/SPEC.md) is a separate shell panel anchored by Wayfire window geometry. It uses compact choice buttons with 2 px spacing. |
| Settings section jumps and device commands | Shared [`.ku-actions`](../apps/kanso-ui/src/components.css) uses 34 px rows. |
| Choosing a value | Use the shared dropdown below. Its list joins the trigger and marks the current choice. |

Reuse the rule for the destination when adding commands. A new widget
inherits the taskbar rules. Run `python3 scripts/lint.py --only ui` to
check A, C and F across the toolkit styles, sfwbar and Studio, and verify menu
constructors and selector overrides against the exception registry.
Test changes to the taskbar block on all edges in Settings and check
attached and floating menus in Dark and Light.

Studio's **Production → Menus** (`menu-reference`) shows A, C and F
alongside Settings actions and a dropdown. **Experiments → Menu variants**
(`menus`) compares these references with proposals B, D and E.
**App + Shell** uses illustrative actions at A spacing for the shell.

#### Choosing a control

- Use `menu` for fixed choices and `Dropdown` for live lists. Entries and
  dropdowns have 10 px corners. A raised trigger and its open list form one
  surface with square joining edges, rounded outer corners and no divider.
  Keep the trigger visible. Open above when space below runs out and the
  list fits above. Point the arrow up while open.
- Keep `.ku-current` on the saved option until activation. Escape preserves
  it. A backend refresh must never issue a command. Show an out-of-list
  current value without making it selectable.
- Use native menus for commands (which Wayfire blurs independently) and
  in-window popovers for interactive content (sharing the parent surface). Do
  not add custom focusable popup layers for interactive blur.
  Anchor a context menu at the invocation point and offer a keyboard path.
  Use the [shared menu surface](#floating-command-menus) for commands,
  including `.ku-actions`. Keep the lighter shadow on other floating controls.
- Present a modal with `dialog::present` above a dimmed, insensitive parent.
  Use an 18 px floating card with an acrylic fill by default. Opaque mode
  changes only the fill. Keep focus inside. For destructive actions focus
  Cancel and make it the default. Escape or Cancel restores the opener.
  Release the dim layer even when the parent hides.

For file selection, use the [desktop FileChooser portal](../packages/thunar/SPEC.md#routing-and-lifecycle)
so Kanso can show Thunar and honor user routing preferences. GTK3 apps
use [kanso_ui::file_picker](../apps/kanso-ui/src/file_picker.rs). Pass the
parent, initial location and filters. Let the backend supply previews.
Test selection, cancellation and save conflicts through the broker.

The interactive Wayfire session defaults `GTK_USE_PORTAL` to `1` for
desktop children and D-Bus and systemd activation. Respect an explicit
value such as `0` for an incompatible app. Keep this out of greeter
defaults and unset it for the broker and GTK file chooser backends.
Applications with private file dialogs still control their own UI.

For Thunar's native C dialogs, `kanso-desktop-config` ships the shared
component styles under `/usr/share/kanso/ui/`. The package adapts the
window and keyboard focus selectors to GTK3's `dialog` node. Apply
`dialog.css` or `dialog-dark.css` to the relevant widget contexts only.
The close-tabs confirmation uses the shared card, shade, action roles
and extruded checkbox.

### User file safety

Apply these rules to user files managed by Kanso apps, Thunar and the
FileChooser portal. They cover keyboard shortcuts, menus, background jobs
and equivalent command-line actions.

- Move removed and explicitly replaced items to Trash so the user can
  restore them. If Trash is unavailable or fails, leave the item in place
  and explain what happened. Offer to move only the supported items in a
  mixed selection. Show both counts before acting. Cancel leaves all items
  untouched.
- For a name conflict, show the proposed numbered name and focus **Save as
  New** as the default. Enter keeps both files. If the name becomes occupied,
  choose the next available number. If there is no safe option, focus
  **Cancel**. **Replace** applies only to the confirmed item. Merging folders
  preserves unrelated children.
- Undo of a copy or creation moves the new item to Trash, including later
  edits. Cancellations must preserve the user's ability to retry.
- Reserve permanent removal for explicit commands such as Shift+Delete,
  Delete inside Trash and Empty Trash. Explain the loss, style the
  destructive action, and focus **Cancel** as the default. A Trash failure
  must never turn into permanent removal.

Keep routine in-place document saves and cleanup of owned temporary files,
locks, caches and generated metadata separate. Apps that write directly
without using Kanso file operations remain responsible for their own saves.

### Keyboard and pointer

Use `foundation::bind_window` to keep the focus gesture alive on each
interactive window. Reveal cues on Tab, Shift+Tab, arrows, Home, End and Page
Up/Down. Leave editing and shortcut capture in control of their keys. Typing,
modifiers, activation and key releases preserve the cue state. Clear the
cue on pointer press without stealing activation or a drag. Preserve the
input method across window switches and modal dialogs.

| Focus target | Keyboard cue |
| --- | --- |
| Row, selectable label or disclosure | Short leading mark beside the row or heading, including when expanded |
| Entry, number field, editor or scrollable page | Leading gutter mark clear of the caret and selected text |
| Button or focused date | Short centered mark under the content |
| Checkbox or radio | Halo around the indicator |
| Dropdown, slider or switch | Glow on the arrow, thumb or track respectively |
| Scrollbar or split pane | Light the thumb or divider when the corresponding control holds keyboard focus |

Keep keyboard cues independent of selection. Avoid extra frames. Tab follows
reading order, with one stop per list. Skip disabled, filtered or collapsed
items. Arrows move between neighbors or adjust the focused control. Preserve
native editing keys and mirror horizontal navigation and leading marks in
right-to-left layouts. In a sidebar, Enter or the inward arrow enters the
page. Restore the last usable control on return. In lists that support
separate focus, Ctrl+Up/Down moves the cursor without selecting. Escape dismisses the
innermost interaction first, clearing a search before leaving the field
and returning to the sidebar only after inner interactions finish.

Use a pointing hand for enabled actions, steppers, switches and indicators.
Clear it on exit or loss of sensitivity. Keep a text cursor in editable text.
An outside press ends an ordinary field edit and clears text selection.
Keep the active field when the user clicks a modal's dimmed parent.
Use an open hand over a draggable grip, the default arrow over the track
and a closed hand only while dragging. Presses in unused padding leave the
cursor unchanged. Pointer movement alone never turns on keyboard glow.

### Scrolling

In Thunar and Archives, fade breadcrumb content toward an edge only
when more folders are hidden on that side. Leave the track and arrow
controls clear. Wheel scrolling reveals the path without changing folders.

Use a **4 px thumb inside a transparent 14 px target** on either axis
everywhere — across every native app, shell panel and both GTK3 and GTK4
overlays. Do not introduce compact or per-app scrollbar dimension overrides.
Keep the track clear and thickness static on hover, drag and focus.
Use `transition: none`.
In native `kanso-ui` views use `style_scroll`, or `attach_scrollbars` when
the host supplies its own styling. Both reserve space for visible bars
and provide `grab` and `grabbing` cursors. Keep pane resize handles and
content outside the target. A thumb press preserves the grab offset.
Only empty-track presses center the thumb. Continue dragging beyond the
track until release and clear the drag if the grab is lost or the widget
unmaps. Light the thumb with `@ku_control_focus` only for keyboard focus
on its scrollable container.

Both Kanso Kvantum themes reserve the same target and let Qt handle
pointer gestures and cursors. Keep GTK overlay preferences local to
Kanso controls so independent applications retain their own behavior.

### Feedback and motion

Use the shared tooltip fill, shell outline and top bevel. The generated
geometry layer supplies the radius. Standalone prompts use `.ku-prompt` and
`.ku-prompt-body` for one window fill. Use `.ku-detail` for metadata,
`.ku-notice` (or neutral grayscale banners) for ordinary information, success
and warning messages, and `.ku-alert` (`@kanso_urgent`) for errors and
destructive warnings. Include an icon and explanatory text without adding extra
chromatic status colors.

- Use a short 120 ms ease-out for ordinary fill changes. Do not shift or
  resize on hover. Keep immediate press travel, the switch thumb’s 140 ms color transition
  and static scrollbars specific to their controls. Respect GTK's animation
  preference. Show the resulting state immediately when motion is disabled.
- Use `.ku-progress` with an 8 px recessed trough and accent fill for known
  progress. For unknown duration, retain a readable busy label without
  relying on movement. Reserve space for changing action labels. Keep work
  scoped to its action and discard stale results when the context changes.
- For long operations with a taskbar button, use [taskbar activity](../apps/kanso-taskbar/SPEC.md).
  Replace the whole icon with a rotating arc for unknown work or a ring
  for a measured fraction. Keep the center clear. Freeze rotation when
  animations are disabled. Restore the normal icon on confirmation, cancellation
  or after a brief result symbol. Keep detailed status and errors in the window.
- Explain errors inline. Pair status colors with icons and words. Keep
  short confirmations unobtrusive. If Undo expires, a card disappears or
  a control becomes disabled, move focus to a usable related action.
  Keep persistent recovery available where the operation allows it.
- Preserve selection across sorting or reflow. Expose sort state and item
  descriptions to assistive technology. Make removal explicit. Offer a
  keyboard action for drag and drop, indicate valid and rejected targets
  and leave the data unchanged on cancellation or a drop outside.

### Application startup feedback

Keep launch feedback local to the launch surface. Leave the native cursor,
focus and input available. Do not add a spinner beside the pointer. In
Thunar, use the file glare and status text, including when opening AppImages.
Reserve notifications for failures.

## Studio index

Run `kanso-studio --page ID --mode dark` and repeat in Light. Each page has
one scope, shown in the sidebar and the page header.

- **Production** documents approved controls and rules for their stated uses.
  Reuse the implementation linked in this guide. A sample represents a
  pattern and can stand in for several apps or widgets.
- **Examples** combine those controls into realistic tasks. Sample content,
  timing and app-specific arrangements stay local.
- **Experiments** compare proposals with approved references. Starting a
  page with a variant selected does not approve it for another app.

Keep this table in sidebar order. `python3 scripts/lint.py --only ui` checks
the page IDs, scopes and order against Studio's CLI and sidebar catalog.
Before moving a treatment into Production, record the approved uses here,
update the shared implementation and reference, and test the affected
consumers in both themes. Keep alternatives in Experiments.

| Page ID | Scope | What to inspect |
| --- | --- | --- |
| `foundations` | Production | [Semantic colors](#color-and-materials) and [spacing](#layout-and-typography) |
| `materials` | Production | [Acrylic, elevated, recessed and attached surfaces](#color-and-materials) |
| `type` | Production | [Type roles](#layout-and-typography) and [category hierarchy](#category-navigation) |
| `buttons` | Production | [Action roles and states](#actions-and-choices) |
| `inputs` | Production | [Validation](#fields-and-values), search and [dropdowns](#menus-and-dialogs) |
| `menu-reference` | Production | [Taskbar A, GTK Snug C and Thunar Quick bar F](#command-menu-spacing), Settings actions and dropdowns |
| `selection` | Production | [Subtle dome indicators and flat lists](#actions-and-choices), switches and focus |
| `progress` | Production | [Determinate bar and motion fallback](#feedback-and-motion). Pulse timing is illustrative. |
| `navigation` | Production | Flat active tabs, persistent view choice and [subtle dome sliding segmented control](#actions-and-choices) |
| `scrolling` | Production | [Minimal thumb, hit area and drag](#scrolling) |
| `floating` | Production | [Popup placement](#menus-and-dialogs) and an elevation comparison. See [Menus](#floating-command-menus) for production styling. |
| `dialogs` | Production | [Floating modal, safe default and focus restoration](#menus-and-dialogs) |
| `sound` | Examples | [Quiet hierarchy](#layout-and-typography), current device, mute and disclosure |
| `examples` | Examples | [Retained dependent values](#fields-and-values) |
| `layouts` | Examples | [Staged and immediate actions](#actions-and-choices) |
| `specialized` | Examples | [Editors, steppers, swatches and capture](#fields-and-values), inline calendar |
| `content` | Examples | [Sort, loading, empty results and tag removal](#feedback-and-motion) |
| `windows` | Examples | [History](#actions-and-choices), split panes, drop targets and inactive chrome |
| `feedback` | Examples | [Alerts, busy actions, notifications and Undo](#feedback-and-motion) |
| `overlays` | Examples | [Nested dismissal and focus recovery](#keyboard-and-pointer) |
| `compare` | Experiments | Quiet and B are the defaults. Framed density and indicators A and C stay here. |
| `gradients` | Experiments | Roomy and earlier feathered selections are local comparisons. |
| `toggles` | Experiments | Shared `kanso_ui::Toggle` (F · Keycap in well) is the default; earlier variants A–E stay here. |
| `switches` | Experiments | Shared accent thumb (D, default) compared with the previous filled track (A), pilot light (B) and rail (C). |
| `selectors` | Experiments | Shared Subtle dome checkbox and radio default (`C`) compared with flatter satin (`A`–`B`) and deeper keycap references (`D`–`E`). |
| `sliders` | Experiments | Shared `ku-scale` (A · Current: 10 × 18 accented keycap on 6 px intruded well) compared with the 8 px well reference (B). |
| `segments` | Experiments | Shared `kanso_ui::Segmented` (C · Subtle dome: 10 px / 7 px recessed trough and gentle gloss face) is the default; flatter satin (A–B) and glossier keycap references (D–F) stay here. |
| `menus` | Experiments | Compare B, D and E with [A, C and F](#command-menu-spacing) using inline menus and native popups. |
| `storage` | Experiments | Explore three sample drives with a resizable folder tree and linked file treemap. |
| `lab` | Experiments | Process-local CSS. Invalid edits keep the previous provider active. |

## Repeat a review

Run `python3 -m unittest scripts.tests.test_design_system` from the repository
root to compare the index with the gallery, check theme roles and verify
scrollbar geometry in the GTK overlays. Run graphical tests in an
[isolated session](session-reliability.md#exercise-changes-in-isolation).

Use `kanso-studio --page sound --mode dark` and repeat in Light. Other page
IDs are listed by `--help`. To edit the shared component stylesheet directly
from the repository, launch the following command and save edits in your editor.

```sh
kanso-studio --page compare --css apps/kanso-ui/src/components.css
```

The watched sheet is an override. Rebuild to check a deletion from the
embedded stylesheet. Run the [Studio checks](../apps/kanso-studio/SPEC.md)
and compare resting, hover, pressed, disabled, selected and focused controls.
Repeat with a narrow window, long labels, 150% text, higher display scaling,
and bright, dark and busy wallpapers. Check keyboard navigation and verify
that inactive selections remain legible. Capture only the app under test.

## Visual regression tests

Run `make test-ui-visuals` on Kanso OS with Cage, GTK3, the adw-gtk3 themes,
Google Sans and the Kanso icon themes installed. The [runner](../scripts/test-ui-visuals.sh)
uses private headless sessions. It checks live reloads and renders a shared
Sound layout at 10 and 15 pt in Dark and Light. The [fixture](../apps/kanso-ui/tests/visuals.rs)
includes an expanded disclosure, dropdown, progress bar, feedback banners
and action roles. It compares pixels against [reviewed PNGs](../apps/kanso-ui/tests/golden/)
and verifies that hiding only the keyboard focus mark fails each comparison.
A mismatch writes the actual image and a difference mask under
`build/ui-visuals/`. Inspect both. For an approved visual change, copy just
the affected reviewed images into the golden directory and rerun. Keep
compositor blur, wallpapers and app-specific interactions in separate
Wayfire and application checks.

Run `make test-ui-apps` for [native app interactions](../scripts/test-ui-apps.py).
It builds the UI test binaries and runs them under private Cage sessions
with the same four theme and text combinations. Studio runs its own preview
matrix once. Each test checks the isolated runtime before accessing the
profile or starting GTK. The runner reports an app with no graphical tests.

## Production checks

Open Settings → Sound. Check the flat active-device highlight and the level
meter, then open Output options and Input options. Use Jump to for the mixer,
routing, hardware and Advanced. Open Reset saved audio state and cancel it.
Compare the same controls in Light. Changes in Settings act on real devices.

For shared library changes, test and rebuild all native GTK apps. Run
`scripts/stage-ui-app.sh APP OUTPUT.tar.gz` for each one, refresh its source
checksum and bump its package release. Verify each package with the dependency
gate. Studio stays optional and off the default ISO.

Check **Appearance → Jump to → App overrides** and **Workspaces →
Jump to → Taskbar and shortcuts** at 10 pt and 15 pt. Verify the input fields
and long key combinations fit at the minimum window width. In **Input**, use
the arrow keys in the acceleration group. In **Language & Region**, a custom
shortcut must leave the featured presets clear.

Open **Volume** with two outputs. The checkmark identifies the live device.
Move the keyboard cursor to another device and cancel with Escape, then reopen
and confirm with Enter. Compare the output, mute and levels with **Sound**.
Check the empty state and scroll a long app list with the master row pinned.

Open **Launcher → Categories**. Check muted group labels, long category
names and counts. Check that the default grid still fits six small columns
and that both scrollbars remain clear of the seam and bevel.
