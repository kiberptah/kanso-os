# Kanso Studio review and open decisions

Use the [global Kanso UI rules](../design-system.md) for current defaults.
The [gallery spec](../../apps/kanso-studio/SPEC.md) gives the steps for each
example. The original findings and screenshots below describe older builds.

## Open decisions

These choices affect more than one surface. The recommendations describe
what to try next. Move each approved outcome to the global rules and remove
its row here.

| Decision | Current behavior | Recommendation and trade-off |
| --- | --- | --- |
| Which date gets the solid accent? | The [inline picker](../../apps/kanso-studio/SPEC.md#specialized-inputs) fills the selection and outlines today. The [taskbar calendar](../../apps/kanso-calendar/SPEC.md) fills today and outlines the day being browsed. | Keep the distinction by purpose. A picker emphasizes the chosen value and the calendar emphasizes today. For a form with side effects, commit on day activation or Apply. A single treatment would make the two surfaces more alike but weaken one of those cues. |
| Should information, success and warning have their own theme colors? | [Studio alerts](../../apps/kanso-studio/crates/kanso-studio-ui/src/studio.css) use local colors. Only urgency has shared status tokens. | Keep ordinary messages neutral with explicit icons and text. Add paired foreground and subtle fill roles in both themes when another app needs these distinctions. This avoids adding untested colors to translucent surfaces. |
| Should all segmented controls use a sliding raised face? | [Tabs and segments](../../apps/kanso-studio/crates/kanso-studio-ui/src/tabs.rs) moves a face in a recessed track. The theme selector uses a simpler fill. | Keep the simple treatment as the fallback. Try the raised version for view switches with rapid input, right-to-left layouts and animations off before sharing it. |
| Should interactive popups get independent blur? | A GTK3 menu can blur independently. Studio's Details panel inside a menu is read-only. An in-window popover can host editable controls but shares its parent surface. | Keep native menus for commands and popovers for interactive content. A separate focusable surface would need Wayfire checks for outside clicks, Escape, keyboard return and assistive technology. |
| How transparent may dark glass become? | The user's opacity and wallpaper can leave muted text hard to read. A gallery backdrop cannot establish live contrast. | Preserve user control while measuring over bright and busy backgrounds in Wayfire. Prefer strengthening text or its local backing before imposing a global opacity floor. |
| Should compact shell lists adopt the standard scrollbar allocation? | [Calendar](../../apps/kanso-calendar/crates/kanso-calendar-ui/src/style.rs) and [Notifications](../../apps/kanso-notifications/crates/kanso-notifications-ui/src/style.rs) use narrow overlay styles. [Switcher](../../apps/kanso-switcher/crates/kanso-switcher-ui/src/vertical.rs) reserves room to center its thumb at a fixed panel width. | Use the shared target for new work. Test the existing panels individually before changing their layout. Preserve the switcher's larger grab area and check for overlap with row actions and loss of usable width. |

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
   the arrow keys. Right or Enter goes into a page and Escape returns.
   Click the percentage to restore system size.
5. In **Experiments → Compare**, compare Quiet on the left with Framed on the
   right and expand Compare indicator styles for A, B and C. **Gradients**
   keeps the Roomy reference local to that page. **CSS lab** lets you try
   overrides for the current process.

## Original baseline

The [original comparison](studio-compare.png) shows the
earlier gallery, with Framed first. Studio now leads with Quiet.

The baseline captures use Kanso Settings 0.1.0-172, Kanso desktop config
0.1.0-188, Google Sans 10, stock profiles, 1280 × 720 at 1× and a dummy
audio output. They were taken in an isolated headless Cage session on a black
background. Use them for spacing, text and control comparisons. Check actual
blur, noise, contrast over wallpaper and window edges in Wayfire.

| Scene | Dark | Light | What to inspect |
| --- | --- | --- | --- |
| Settings · Appearance | [Baseline](appearance.png) | [Baseline](appearance-light.png) | Card outlines, repeated instructions and small value fields |
| Settings · Sound | [Baseline](sound.png) | [Baseline](sound-light.png) | Selected border, Default badge, subtitles and button density |
| Studio · Sound | [Proposal](studio-sound.png) | [Proposal](studio-sound-light.png) | The same hierarchy with three simulated devices and advanced options collapsed |

Studio's Sound scene explores the everyday task of picking an output and
setting a level. The production page also handles routing, profiles, channels,
diagnostics and testing. Use **Jump to** in Settings to reach those sections.

| Area | Finding at baseline | First experiment |
| --- | --- | --- |
| [Settings navigation, cards and actions](../../apps/kanso-settings/crates/kanso-settings-ui/src/style.rs) | The sidebar uses a selection fill. Active buttons add a border and a heavier label. A small icon button has a 24 px content minimum plus padding and border. | Use the same quiet selection treatment for comparable choices. Measure the complete clickable allocation. |
| [Sound](../../apps/kanso-settings/crates/kanso-settings-ui/src/pages/sound.rs) and [routing](../../apps/kanso-settings/crates/kanso-settings-ui/src/pages/sound_routing.rs) | Device names, metadata, badges, tooltips and help text compete within a row. | Keep device and current value visible. Show distinguishing metadata for duplicate names. Move channel details into a disclosure. |
| [Volume](../../apps/kanso-volume/crates/kanso-volume-ui/src/style.rs) | The active output can combine fill, accent edge, highlighted icon and checkmark. Several controls suppress outlines. | Try one fill, a stable row height and a separate keyboard indicator. Preserve an explicit check when it conveys a distinct default. |
| [Notifications](../../apps/kanso-notifications/crates/kanso-notifications-ui/src/style.rs) | Clear, archive, back and destructive actions have their own compact styling and outline resets. | Check keyboard access and adopt common icon targets before changing the layout. |
| [Shared type](../../configs/skel/.config/kanso/typography.css) | Multiple caption and micro weights make close visual hierarchies easy to create. | Start with the [shared roles](../design-system.md#layout-and-typography). Keep existing aliases for compatibility. |
| [GTK3](../../configs/skel/.config/kanso/gtk-3.0.css), [GTK4](../../configs/skel/.config/kanso/gtk-4.0.css) and [Qt](../../configs/kvantum/) | Overlays share surface styles. Thunar has special selection roles. Kvantum has independent colors, geometry and SVG artwork. | Check Thunar, a standard GTK dialog and a Qt menu separately before changing global selectors. Preserve inactive and multi-selection states. |

## Page review

These findings describe the review of 0.1.0-83 and the fixes in 0.1.0-84,
before the Settings migration. The Scrolling entry also records the later
move to the shared Minimal scrollbar.

| Page | Finding and disposition |
| --- | --- |
| Sound | The active output and level are easy to scan. System sounds and Mono audio now use the same recessed switch as Selection. Keep Advanced collapsed initially. |
| Gradients | Earlier studies competes with the current reference when expanded. Keep the expander and give its heading the same type treatment as the other disclosures. The last mask is reused during color transitions. Menus near the bottom can now join above the control. |
| Compare | The alternatives change density, explanations and frame at once. They fit side by side with wrapped text. Compare one variable at a time before attributing a preference to spacing alone. |
| Colors and spacing | The spacing scale omitted the 28 px settings gap. The light bevel disappeared into its background. Added the gap, outlined the swatches and cleared token text selection on outside press. |
| Materials | Dim depended on the current shadow alpha and looked light in Light mode. It now supplies a fixed dark backdrop. The samples illustrate surfaces inside the app. Actual window blur needs a compositor check. |
| Typography | Added the missing group heading and medium action or value roles. Keep body text for essential descriptions and captions for secondary metadata. |
| Buttons | Pointer movement changed the state chart, which also had a different order from Actions. Column headings, a fixed example layer and genuine insensitive samples make the states comparable. Actions remains interactive. |
| Button layouts | Apply, Cancel and Reset demonstrate staged values, while device actions are immediate. Preserve that distinction. Dropdown edges and sensitivity feedback now follow the same rules as Inputs. |
| Inputs | Empty searches explain the result. Escape clears a query first. Name and Rename share validation, including a reason for the disabled action. The combo trigger exposes its field name. |
| Specialized inputs | Long forms now stack before the calendar forces horizontal scrolling. Tab completes Session and Notes before Schedule. Number fields reserve a focus gutter, steppers retain pointer feedback at value changes, and swatches expose selection. |
| Settings examples | Night light and notification switches now match Sound and Selection. Subordinate settings retain their values while unavailable. Check these dependencies when copying the row pattern. |
| Floating surfaces | A toolbar click could invoke the image context menu. The image now owns it. Menu alignment follows text direction. The Details card has a panel role, but the menu container still limits keyboard interaction and text selection. |
| Dialogs | Transient dialogs inherit the input method and restore it on close. A blank Rename explains the error. |
| Feedback and notifications | Replacing Undo, starting a busy task and removing cards could strand focus. Focus now follows an available action. Wrapped copy keeps three cards and Undo separate. The static blurred sample is reused until resize. |
| Content and organization | The detail header now holds Restore tags. A narrower tree and columns leave space for the table. Folder arrows update the selection and cancel a pending Reload. Sort state and file descriptions are exposed to accessibility tools. |
| Window-level elements | The split pane retains its keyboard cue after pointer use. Photo rows have names and descriptions. The segmented control keeps its raised face during a press. Preserve the separation between browsing and editing history. |
| Scrolling | The original three-way comparison has been retired. The playlists now vary list length and use the same Minimal control as the sidebar. |
| Tabs and segments | The pressed button no longer paints over the sliding segment. The gallery's Dark and Light selector still uses a simpler treatment. See the open decision about adopting a common segment style. |
| Progress | At 150% text, Restart moved 7 px between Pause and Resume. Both states now reserve equal space and the spinner description wraps. |
| Selection | Extruded is the default. The three independent studies live on Compare. The radio copy fits at larger text and every gallery switch now follows the same track and thumb rules. |
| Overlays | Attaching the volume popover on first use avoids an unrealized GDK window. Show again stays action-sized. The working volume control and Escape path are useful even alongside the richer notification scene. |
| CSS lab | Long experiments now scroll inside the editor. Watched saves are coalesced. Bad properties report source-relative lines and leave the last valid theme selected. |

## Evidence and limits

For 0.1.0-91, the GTK checks covered all 22 pages in both themes, including
keyboard traversal across sidebar groups. The packaged build ran in an
isolated Wayfire session with GLES2 and the desktop's Kawase blur settings.
Preferences, Rename and Delete floated above the dimmed photo in both themes.
The photo blurred behind the card with acrylic enabled. Switching it off
gave Rename an opaque background without changing its placement.

The original layout pass used GTK allocations with Google Sans 10 in Dark and Light.
Each page was checked at 850 × 720 with 100% text, then 1024 × 720 and
1280 × 720 with both 100% and 150% text. Additional states included expanded
controls, errors, empty results, the calendar, a different folder and a full
notification stack with Undo. All 220 initial views and 80 additional states
fit horizontally. Initial views also fit vertically at 1280 × 720 and 100%.
At large text sizes, vertical scrolling keeps the content readable.

| Baseline case | Previous horizontal overflow | After |
| --- | --- | --- |
| Dark, 1024 × 720, 100% | Content 17 px | 0 px |
| Dark, 850 × 720, 100% | Content 191 px, Specialized inputs 149 px, Gradients 57 px, Compare 19 px, Progress 1 px | 0 px |
| Light, 1024 × 720, 150% | Specialized inputs 201 px, Content 187 px, Compare 166 px, Selection 104 px, Progress 88 px, Gradients 39 px, Feedback 3 px | 0 px |

The independent review raised several issues that needed direct checks.

- The menu at the bottom of Gradients slid over the trigger in an isolated
  Wayland session. Waiting for an automatic flip signal would miss this case.
  Studio picks the edge before mapping when the other side has room.
- The calendar caption stayed at 144 px or 192 px across all twelve months
  in English, German and Russian at 100% and 150%. Longer translations and
  custom fonts remain worth checking. No extra width calculation was added.
- After a pointer press, arrow keys restored visible focus on the calendar
  and split pane. Regression checks cover both. The selected day now uses
  the button mark and soft glow in place of its double frame.
- A wider launch size would hide the narrow-window failures. Wrapping and
  reflow preserve full labels at the existing 1024 px default width.
- Repeated rasterization was observable in the drawing paths. The caches
  hold one result per drawing context. Frame-time gains were not measured.

The tests cover real GTK controls, offscreen rendering and isolated Wayland
pointer interactions. A final production review should include Wayfire blur
over bright and busy wallpapers, a screen reader, full right-to-left traversal
and mixed display scales. The current surface opacity can still make muted
text hard to distinguish from bright content behind a dark window. Choose
any minimum opacity after a live compositing check.
