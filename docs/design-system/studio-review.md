# Kanso Studio design review

Reviewed all 22 pages of 0.1.0-83 and the fixes in 0.1.0-84. Use the
[gallery spec](../../apps/kanso-studio/SPEC.md) to reproduce an interaction
and the [design system](../design-system.md) for shared conventions.

**Sound is the strongest starting point for a native settings page.** The
current device, mute control and level sit together. The device list has
one persistent selection and a separate keyboard cue. The Advanced section
keeps secondary adjustments out of the main path. Keep that hierarchy.

## Approved Studio defaults

Start with the regular examples when implementing a control.
Experiments keeps the alternative treatments available for comparison.

| Decision | Where to check | What to look for |
| --- | --- | --- |
| Quiet settings | Examples → Sound and Experiments → Compare | Use space and headings to group settings. The unframed device list matches Quiet on the left. Framed on the right shows the extra text and border. |
| B · Extruded | Controls → Selection | Press a checkbox or radio. The 1 px lip collapses without moving the label. Compare all three styles under Experiments → Compare → Compare indicator styles. |
| Flat selection | Controls → Selection and Experiments → Gradients | Flat fills distinguish selection from the keyboard mark. The Roomy switch affects the reference page alone. |
| Floating acrylic dialogs | Surfaces → Dialogs | Preferences, Rename and Delete stay modal and float above the parent. Translucent acrylic starts on. Switching it off changes only the fill. Cancel is the safe default for Delete. |
| Light shadows | Surfaces → Floating surfaces | Check Details and the actions menu over the photo. Strong elevation starts off and remains available to compare. |
| Grouped sidebar | Start on Sound and move down the sidebar | Examples comes first, followed by Foundations, Controls, Navigation, Surfaces and Experiments. All 22 page IDs still work. |
| Category typography | Foundations → Typography, Settings → Sound and Launcher → Categories | Use 1.2 rem bold for names and 1 rem muted medium for group headings. Keep type stable on selection and wrap long names. |

## Production use

Every Settings page uses the approved sidebar and Quiet layout. The shared
library supplies keyboard cues, switches, grooved scales, extruded indicators,
rows, dropdowns and floating confirmations. The gallery still owns the
experiments. Compare **Settings → Sound** with **Studio → Sound** and check
the mixer, routing and hardware through **Jump to** in Settings.

Volume uses the same slider, icon controls and typography. The flyout keeps
the output selector and master level pinned below the list of apps. Keyboard
focus moves independently of the current output until the user confirms.

## Open questions

| Priority | Choice | Recommendation and trade-off |
| --- | --- | --- |
| 1 | Interactive floating content | Keep native menus for commands and the interactive volume popover for controls. Details currently uses a read-only panel in a menu to get a separate blur surface. Prototype a focusable popup on Wayfire if interactive content also needs independent blur. Verify outside clicks, Escape, focus return and assistive technology before adopting it. |
| 2 | Status color | Promote information, success and warning colors to theme roles when a second app adopts them. Keep icon and text cues as well as color. |
| 2 | Calendar commitment | Keep immediate selection in this inline, reversible example. For a form where browsing could submit a change, separate the browsed month from the value committed by choosing a day or applying the form. |

## Page review

These findings describe the original Studio review, before the Settings migration.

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
| Scrolling | The three samples demonstrate different scrollbar behavior. Keep the visible thumb cue for keyboard users. Check discoverability before applying a minimal scrollbar to the long sidebar. |
| Tabs and segments | The pressed button no longer paints over the sliding segment. The gallery's Dark and Light selector still uses a simpler treatment. Choose a shared segmented control after testing rapid switching and reduced motion. |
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
