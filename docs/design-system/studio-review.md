# Kanso Studio design review

Reviewed all 22 pages of 0.1.0-83 and the fixes in 0.1.0-84. Use the
[gallery spec](../../apps/kanso-studio/SPEC.md) to reproduce an interaction
and the [design system](../design-system.md) for shared conventions.

**Sound is the strongest starting point for a native settings page.** The
current device, mute control and level sit together. The device list has
one persistent selection and a separate keyboard cue. The Advanced section
keeps secondary adjustments out of the main path. Keep that hierarchy.

The largest remaining source of confusion is that Studio puts proposed
alternatives, approved behavior and historical experiments in the same list.
A developer copying an example can easily pick the wrong version of a
control, especially when the shared crate supplies only part of its styling.

## Decisions before reuse

These are recommendations. The alternatives remain available in Studio.

| Priority | Choice | Recommendation and trade-off |
| --- | --- | --- |
| 1 | Default density and selection | Use Quiet from Compare for everyday settings. Use a frame only around a distinct task or a dense group whose boundary matters. Keep flat selection, with Roomy confined to Gradients. Preserve explicit checks for a saved default when it can differ from focus. |
| 1 | Checkbox and radio face | Pick **B · Extruded**. Its lip and short press travel match raised actions and the switch thumb. A has less depth and C reads as a socket. Check the mixed state and the 1 px lip in both themes before promoting B. |
| 1 | Shared controls | Graduate keyboard cues, the recessed switch, grooved slider and chosen indicators together. Test a small consumer with only the shared layers. Pilot Sound in Settings, then Volume. Keep page traversal and sample data local to Studio. |
| 1 | Interactive floating content | Keep native menus for commands and the interactive volume popover for controls. Details currently uses a read-only panel in a menu to get a separate blur surface. Prototype a focusable popup on Wayfire if interactive content also needs independent blur. Verify outside clicks, Escape, focus return and assistive technology before adopting it. |
| 2 | Dialog ownership | Prefer attached sheets for brief changes tied to the current item, such as Rename or Delete. Use a transient window for longer Preferences flows. Preserve Cancel as the default for destructive actions in either form. |
| 2 | Elevation and status color | Start with the lighter shadow on ordinary surfaces. Reserve strong elevation for imagery that obscures the edge. Promote information, success and warning colors to theme roles when a second app adopts them. Keep icon and text cues as well as color. |
| 2 | Calendar commitment | Keep immediate selection in this inline, reversible example. For a form where browsing could submit a change, separate the browsed month from the value committed by choosing a day or applying the form. |
| 2 | Gallery organization | Group the sidebar into Foundations, Controls, Surfaces, Examples and Studies. Keep Sound as the starting scene and preserve every CLI page ID. Label the role of each study, give repeated icons a distinct meaning, and retain Overlays as the interactive keyboard example. Keep the shell stable while evaluating segmented controls and scrollbar variants. |

## Page review

The changes below are in Studio and its local GTK library. They leave the
desktop theme, Settings and Volume unchanged.

| Page | Finding and disposition |
| --- | --- |
| Sound | The active output and level are easy to scan. System sounds and Mono audio now use the same recessed switch as Selection. Keep Advanced collapsed initially. |
| Gradients | Earlier studies competes with the current reference when expanded. Keep the expander and give its heading the same type treatment as the other disclosures. The last mask is reused during color transitions. Menus near the bottom can now join above the control. |
| Compare | The alternatives change density, explanations and frame at once. They fit side by side with wrapped text. Compare one variable at a time before attributing a preference to spacing alone. |
| Foundations | The spacing scale omitted the 28 px settings gap. The light bevel disappeared into its background. Added the gap, outlined the swatches and cleared token text selection on outside press. |
| Materials | Dim depended on the current shadow alpha and looked light in Light mode. It now supplies a fixed dark backdrop. The samples illustrate surfaces inside the app. Actual window blur needs a compositor check. |
| Typography | Added the missing group heading and medium action or value roles. Keep body text for essential descriptions and captions for secondary metadata. |
| Buttons | Pointer movement changed the state chart, which also had a different order from Actions. Column headings, a fixed example layer and genuine insensitive samples make the states comparable. Actions remains interactive. |
| Button layouts | Apply, Cancel and Reset demonstrate staged values, while device actions are immediate. Preserve that distinction. Dropdown edges and sensitivity feedback now follow the same rules as Inputs. |
| Inputs | Empty searches explain the result. Escape clears a query first. Name and Rename share validation, including a reason for the disabled action. The combo trigger exposes its field name. |
| Specialized inputs | Long forms now stack before the calendar forces horizontal scrolling. Tab completes Session and Notes before Schedule. Number fields reserve a focus gutter, steppers retain pointer feedback at value changes, and swatches expose selection. |
| Settings examples | Night light and notification switches now match Sound and Selection. Subordinate settings retain their values while unavailable. Check these dependencies when copying the row pattern. |
| Floating surfaces | A toolbar click could invoke the image context menu. The image now owns it. Menu alignment follows text direction. The Details card has a panel role, but the menu container still limits keyboard interaction and text selection. |
| Dialogs | Transient dialogs inherit the input method and restore it on close. A press on an attached sheet's backdrop preserves the active field. A blank Rename explains the error. |
| Feedback and notifications | Replacing Undo, starting a busy task and removing cards could strand focus. Focus now follows an available action. Wrapped copy keeps three cards and Undo separate. The static blurred sample is reused until resize. |
| Content and organization | The detail header now holds Restore tags. A narrower tree and columns leave space for the table. Folder arrows update the selection and cancel a pending Reload. Sort state and file descriptions are exposed to accessibility tools. |
| Window-level elements | The split pane retains its keyboard cue after pointer use. Photo rows have names and descriptions. The segmented control keeps its raised face during a press. Preserve the separation between browsing and editing history. |
| Scrolling | The three samples demonstrate different scrollbar behavior. Keep the visible thumb cue for keyboard users. Check discoverability before applying a minimal scrollbar to the long sidebar. |
| Navigation | The pressed button no longer paints over the sliding segment. The gallery's Dark and Light selector still uses a simpler treatment. Choose a shared segmented control after testing rapid switching and reduced motion. |
| Progress | At 150% text, Restart moved 7 px between Pause and Resume. Both states now reserve equal space and the spinner description wraps. |
| Selection | The three indicator variants remain independent studies. The radio copy fits at larger text and every gallery switch now follows the same track and thumb rules. |
| Overlays | Attaching the volume popover on first use avoids an unrealized GDK window. Show again stays action-sized. The working volume control and Escape path are useful even alongside the richer notification scene. |
| CSS lab | Long experiments now scroll inside the editor. Watched saves are coalesced. Bad properties report source-relative lines and leave the last valid theme selected. |

## Evidence and limits

The layout pass used GTK allocations with Google Sans 10 in Dark and Light.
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
