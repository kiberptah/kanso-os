# Kanso design system · first reference

**Use depth for surfaces, space for grouping and color for state.** Kanso's
glass, bevels and attached panels give a window its shape. Inside the window,
people should be able to find the current choice, the next action and keyboard
focus without reading every label.

[Kanso Studio](../apps/kanso-studio/SPEC.md) shows the approved controls
with example data. All [Settings pages](../apps/kanso-settings/SPEC.md) and the
[Volume flyout](../apps/kanso-volume/SPEC.md) use the library with live data. The [launcher](../apps/kanso-launcher/SPEC.md)
shares its category typography with both apps.
The [Studio review and decision list](design-system/studio-review.md)
records the approved choices and open questions for other surfaces.

## Try it in three minutes

1. Open **Examples → Sound**. Change devices, mute the slider and expand
   Advanced. Use this hierarchy and Quiet spacing for settings.
2. In **Controls → Selection**, toggle All alerts and choose a playback
   option. Check how B · Extruded responds to a press. Move through the flat
   device list with Ctrl+Down to separate focus from selection.
3. In **Surfaces → Dialogs**, open Rename with Translucent acrylic on and
   off. Both dialogs float. In **Surfaces → Floating surfaces**, inspect the
   light shadow on Details and the actions menu.
4. Switch to **Light**, increase text to 150% and navigate with Tab, Escape and
   the arrow keys (Right/Enter enters a page from the sidebar; Escape returns).
   Click the percentage to restore system size.
5. In **Experiments → Compare**, compare Quiet on the left with Framed on the
   right and expand Compare indicator styles for A, B and C. **Gradients**
   keeps the Roomy reference local to that page. **CSS lab** lets you try
   overrides for the current process.

## Phase 1 audit

The [original comparison](design-system/studio-compare.png) shows the
earlier gallery, with Framed first. Studio now leads with Quiet.

The baseline captures use Kanso Settings 0.1.0-172, Kanso desktop config
0.1.0-188, Google Sans 10, stock profiles, 1280 × 720 at 1× and a dummy
audio output. They were taken in an isolated headless Cage session on a black
background. Use them for spacing, text and control comparisons. Check actual
blur, noise, contrast over wallpaper and window edges in Wayfire.

| Scene | Dark | Light | What to inspect |
| --- | --- | --- | --- |
| Settings · Appearance | [Baseline](design-system/appearance.png) | [Baseline](design-system/appearance-light.png) | Card outlines, repeated instructions and small value fields |
| Settings · Sound | [Baseline](design-system/sound.png) | [Baseline](design-system/sound-light.png) | Selected border, Default badge, subtitles and button density |
| Studio · Sound | [Proposal](design-system/studio-sound.png) | [Proposal](design-system/studio-sound-light.png) | The same hierarchy with three simulated devices and advanced options collapsed |

Studio's Sound scene explores the everyday task of picking an output and
setting a level. The production page also handles routing, profiles, channels,
diagnostics and testing. Use **Jump to** in Settings to reach those sections.

| Area | Finding at baseline | First experiment |
| --- | --- | --- |
| [Settings navigation, cards and actions](../apps/kanso-settings/crates/kanso-settings-ui/src/style.rs) | The sidebar uses a selection fill. Active buttons add a border and a heavier label. A small icon button has a 24 px content minimum plus padding and border. | Use the same quiet selection treatment for comparable choices. Measure the complete clickable allocation. |
| [Sound](../apps/kanso-settings/crates/kanso-settings-ui/src/pages/sound.rs) and [routing](../apps/kanso-settings/crates/kanso-settings-ui/src/pages/sound_routing.rs) | Device names, metadata, badges, tooltips and help text compete within a row. | Keep device and current value visible. Show distinguishing metadata for duplicate names. Move channel details into a disclosure. |
| [Volume](../apps/kanso-volume/crates/kanso-volume-ui/src/style.rs) | The active output can combine fill, accent edge, highlighted icon and checkmark. Several controls suppress outlines. | Try one fill, a stable row height and a separate keyboard indicator. Preserve an explicit check when it conveys a distinct default. |
| [Notifications](../apps/kanso-notifications/crates/kanso-notifications-ui/src/style.rs) | Clear, archive, back and destructive actions have their own compact styling and outline resets. | Check keyboard access and adopt common icon targets before changing the layout. |
| [Shared type](../configs/skel/.config/kanso/typography.css) | Multiple caption and micro weights make close visual hierarchies easy to create. | Start with the roles below. Keep existing aliases for compatibility. |
| [GTK3](../configs/skel/.config/kanso/gtk-3.0.css), [GTK4](../configs/skel/.config/kanso/gtk-4.0.css) and [Qt](../configs/kvantum/) | Overlays share surface styles. Thunar has special selection roles. Kvantum has independent colors, geometry and SVG artwork. | Check Thunar, a standard GTK dialog and a Qt menu separately before changing global selectors. Preserve inactive and multi-selection states. |

## Reference rules

### Materials and layout

| Surface | Use | Treatment |
| --- | --- | --- |
| Window | Outermost glass | One Acrylic background and top bevel. Wayfire owns blur. |
| Dialog | Preferences, Rename and Delete | Always float above a dimmed parent. Start with translucent acrylic and a light shadow. Keep text and controls opaque. |
| Floating surface | Menus and popups | Use a light shadow even over imagery. Strong elevation is available for comparison. |
| Elevated | Sidebar or a group that needs separation | Soft fill and a top highlight; sidebar tint fades seamlessly from the window background under the header into full strength by the first menu row. Try open spacing first. |
| Extruded | Flyout attached to an edge | Shared extruded surface, matching parent fill, square seam and bevel opposite the seam. |
| Recessed | Text entry, search field or well | Subdued inner fill with a discernible edge, visually lower than raised controls. |
| Raised | Buttons and dropdown triggers/menus | Top-lit surface catching light along the upper edge with a shallow shadow; open dropdown lists expand directly from the visible button edge as one continuous fill with rounded outer corners and no dividing line. |
| Interactive | Choice or list row | Reveal the target with a flat fill on hover. Keep the hit area stable between states. |

Use logical pixels. Start with **4 / 8 / 12 / 16 / 24 / 28 / 32**. Use 3 px above
setting descriptions, 6 px above grouped sliders, 8 px below section headings,
12 px between an icon and label or between sibling settings, 16–20 inside a group,
28 px between settings sections (24 px baseline) and approximately 32 at the page
edge. Prefer a single alignment line to repeated dividers. Studio uses 9 px control
corners and a 14 px elevated panel. Shell and window radii continue to come
from Settings. Do not edit generated geometry by hand.

### Text

| Purpose | Existing role | Guidance |
| --- | --- | --- |
| Page title | `.kanso-page-title` | One per page, 1.65 rem |
| Category name | `.kanso-subtitle` | 1.2 rem bold (700) for primary destinations and named app categories |
| Category group | `.kanso-body-medium.ku-muted` | 1 rem medium (500) in the muted foreground for labels that organize the list |
| Section | `.kanso-subtitle` / `.kanso-heading` | One per meaningful group (settings pages use `.kanso-subtitle`) |
| Setting / device name | `.kanso-body-lg` | Primary row titles and device labels in settings pages |
| Body | `.kanso-body` | General values, controls and essential help, 1 rem (use `.kanso-body-medium` for percentages and primary/secondary button labels) |
| Supporting | `.kanso-body.ku-muted` | Same size, less emphasis. Use only if it adds information. |
| Caption | `.kanso-caption` | Occasional metadata, 0.9 rem |

Keep action text at body size. Use the user's font and system scaling.
Reserve micro text for exceptional compact indicators. Technical identifiers
can use the shared monospace role. Keep errors and important consequences
visible without depending on a tooltip.

### Category navigation

Make destinations easy to spot as people scan a list. In Settings, emphasize
**Sound** under the quieter **Hardware & desktop** heading. In the launcher,
emphasize categories such as **Accessories**. Use the quieter style for
**All apps**, **Pinned** and the A–Z dividers. Keep individual apps, devices
and files at their usual text sizes.

Use [`kanso_ui::category`](../apps/kanso-studio/crates/kanso-ui/src/category.rs)
in native apps. Use `row` for a selectable destination, `heading` for a
category shown above its contents and `group` for an organizing label.
Headings stay out of keyboard navigation. Wrap long names and let the row
grow vertically, keeping icons and counts visible. Selection changes the
flat fill. Focus adds the leading mark. Neither changes the type.

Open **Studio → Foundations → Typography**. Compare **Category name** and
**Category group** with the live sidebar and **Launcher → Categories**.
Check both themes at 100% and 150% text size.

### Controls and interaction

- Use **B · Extruded** for checkboxes and radio buttons. A 1 px lip and
  matching press travel provide feedback without moving the label.
- Start at 36 px for actions and 36 × 36 for icon targets. Use 30 px compact
  actions for dense toolbars. Settings rows grow beyond 40 px (single-line) and
  56 px (two-line) minimum heights; compact choice lists start at 36 px plus
  3 px vertical padding. Let controls grow with text.
- Give the primary action a solid accent, paired foreground, top lighting and
  stronger hover/press contrast; reserve inset shading for presses. Use a
  neutral top-lit secondary action with shallower shadow, a transparent quiet
  action, or an icon with an accessible name. Reserve destructive styling for
  consequential operations. Keep disabled controls flat and out of keyboard
  navigation.
- Keep text entries and search boxes recessed, and raise dropdown triggers
  (`kanso_ui::menu`) above them so open menus carry the same lit surface and
  mark the committed selection (`.ku-current`) separately from hover while
  browsing.
- Use flat hover, pressed and selected fills. Studio keeps feathered alternatives
  on its **Gradients** reference page. Keep labels stable between
  states. A default, a selection and keyboard focus may describe different rows.
- Keep keyboard focus distinct from selection. Use a short leading mark
  beside rows, selectable labels and disclosures, or inside the gutter of
  fields, number inputs, editors and scrollable pages. Center the mark
  under button content, including the selected calendar day. Avoid frames.
  Light the part that moves or expresses state on other controls. Give
  checkboxes and radios an indicator halo, dropdowns an arrow glow, sliders
  a thumb glow and switches a track glow. The minimal scrollbar lights its
  thumb when the sample has keyboard focus.
- Clear keyboard cues on pointer press without disturbing activation.
  Preserve the input method across window switches and modal dialogs.
  Tab follows groups in reading order. Arrows navigate neighboring controls
  or edit a control's value. Escape dismisses the innermost interaction first.
- Use a short 120 ms fill transition. Avoid movement or resizing on hover.
- Use minimal static-thickness floating scrollbars globally across `kanso-ui`
  (`components.css`, `kanso_ui::style_scroll`, `kanso_ui::attach_scrollbars`)
  and system GTK3/GTK4 overlays (`gtk-3.0.css`, `gtk-4.0.css`): a `4px`-wide
  vertical thumb (`4px`-tall horizontal thumb) inside a transparent `14px` hit
  target with `transition: none`, never widening or painting an opaque track box
  on hover or drag. In `kanso-ui` apps, scrollbars use non-overlay layout, show
  open (`grab`) / closed (`grabbing`) hand cursors on thumb hover and drag, and
  preserve the initial grab offset on thumb presses while centering only on
  empty-track presses. Light the thumb with `@ku_control_focus` only when its
  scrollable container holds keyboard focus.

## Phase 2 implementation and ownership

| Decision | Owner |
| --- | --- |
| Material palette and user settings | [Settings core](../apps/kanso-settings/crates/kanso-settings-core/src/acrylic.rs) and the [shared CSS files](../configs/skel/.config/kanso/) |
| Native components, common sizes and states | [kanso-ui](../apps/kanso-studio/crates/kanso-ui/src/lib.rs), [components.css](../apps/kanso-studio/crates/kanso-ui/src/components.css) and [components-dark.css](../apps/kanso-studio/crates/kanso-ui/src/components-dark.css) |
| Sample data, scenes and demonstrations | [Studio pages](../apps/kanso-studio/crates/kanso-studio-ui/src/pages.rs) (`settings.rs`, `layouts.rs`, `gradients.rs`, `navigation.rs`, `focus.rs`) |
| Toolkit equivalents | GTK overlays and Kvantum themes, reviewed against the same examples |

The GTK3 library lives in the Studio workspace. Settings, Volume and the launcher
daemon depend on it by path. Studio, Settings and Volume load the component styles
after the theme and typography. The launcher uses the category labels and
maps `.ku-muted` to the same `@kanso_fg_muted` color in its own stylesheet.
The application owns navigation between pages, state and data.
Studio alone supplies the comparison variants and simulated data.

- Use [settings rows, summaries and disclosures](../apps/kanso-studio/crates/kanso-ui/src/settings.rs)
  for Quiet layouts. Name the control and connect its label to the active
  state. Keep keyboard focus distinct from selection.
- Use [shared focus handling](../apps/kanso-studio/crates/kanso-ui/src/focus.rs)
  on each window. Retain the pointer gesture for the life of the window.
  The [sidebar](../apps/kanso-studio/crates/kanso-ui/src/sidebar.rs) draws
  its fade and groups rows without adding selectable headers.
- Use the [live dropdown](../apps/kanso-studio/crates/kanso-ui/src/dropdown.rs)
  when choices or the selection can change outside the application. Updating
  the list from a server must never send another command.
- [Floating confirmations](../apps/kanso-studio/crates/kanso-ui/src/dialog.rs)
  use a transient window over an overlay. Use acrylic by default and put
  initial focus on Cancel for destructive actions.

The desktop's active palette lives behind `~/.config/kanso/tokens.css`.
Studio reads the corresponding mode files directly so it can preview either
mode without changing that import. It layers the selected user palette over
the installed defaults, loads typography, extrusions and geometry, then
applies shared components, gallery styles, an optional file and the CSS lab.
A CSS parse error keeps the previous provider active. Dark and Light preview
changes do not change the compositor, wallpaper or other applications.

## Repeat a review

Use `kanso-studio --page sound --mode dark` and repeat in Light. Other page
IDs are listed by `--help`. To edit the shared component stylesheet directly
from the repository, launch the following command and save edits in your editor.

```sh
kanso-studio --page compare --css apps/kanso-studio/crates/kanso-ui/src/components.css
```

The watched sheet is an override. Rebuild to check a deletion from the
embedded stylesheet. Run the [Studio checks](../apps/kanso-studio/SPEC.md)
and compare resting, hover, pressed, disabled, selected and focused controls.
Repeat with a narrow window, long labels, 150% text, higher display scaling,
and bright, dark and busy wallpapers. Check keyboard navigation and verify
that inactive selections remain legible. Capture only the app under test.

## Production checks

Open Settings → Sound. Check the flat active-device highlight and the level
meter, then open Output options and Input options. Use Jump to for the mixer,
routing, hardware and Advanced. Open Reset saved audio state and cancel it.
Compare the same controls in Light. Changes in Settings act on real devices.

For shared library changes, test and rebuild all four packages. Use
`scripts/stage-studio.sh`, `scripts/stage-settings.sh`, `scripts/stage-volume.sh`
and `scripts/stage-launcher.sh` with the respective source archive paths.
Update the checksums and package releases. The gallery stays optional and
off the default ISO.

Check **Appearance → Jump to → App overrides** and **Workspaces →
Jump to → Taskbar and shortcuts** at 10 pt and 15 pt. Verify the input fields
and long key combinations fit at the minimum window width. In **Input**, use
the arrow keys in the acceleration group. In **Language & Region**, a custom
shortcut must leave the featured presets clear.

Open **Volume** with two outputs. The checkmark identifies the live device.
Move the keyboard cursor to another device and cancel with Escape, then reopen
and confirm with Enter. Compare the output, mute and levels with **Sound**.
Check the empty state and scroll a long app list with the master row pinned.
