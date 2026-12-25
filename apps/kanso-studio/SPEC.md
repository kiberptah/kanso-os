# Kanso Studio

The [global Kanso UI rules](../../docs/design-system.md) define the defaults
across the desktop. This spec describes how to reproduce and test them in the
gallery. Sample data, timing studies and comparison controls stay local.

An optional GTK3 reference app for the design system. Show real, reusable
kanso-ui controls, compositions with synthetic data, and the difference between
dense and quiet controls. The app starts on Sound. All controls are local
examples. Never change audio, desktop settings, user files, or other processes.
The independent [GTK3 library](../kanso-ui/SPEC.md) serves all native apps. The
gallery keeps all synthetic state, comparison variants and experiments in
`kanso-studio-ui`. Installing the gallery remains optional.

## CLI

- `kanso-studio` opens the gallery. Use `--help` for the page names.
- `--page <id>` starts on a specific sample. `--mode dark|light` overrides
  the initial mode read from theme-state.
- `--css <path>` watches an extra local stylesheet for experiments.
- `--check` and `--dry-run` verify both theme inputs without initializing
  GTK. Syntax and rendering checks require a graphical session.

## Acceptance

1. Run workspace formatting, Clippy and tests. Both headless modes succeed
   with DISPLAY and WAYLAND_DISPLAY unset on Kanso. Report missing theme
   data and invalid CLI arguments with a nonzero exit.
2. Select devices, mute and adjust the example slider. Verify the selection
   and level stay in sync, and reveal additional controls on demand.
3. Switch Dark/Light, change text size, compare interaction states and tab
   through the controls. Both the selected row and keyboard focus are legible.
4. Edit CSS in the lab or save a watched file. A bad property reports the
   editor or file line, counting from one. The active theme and preview
   remain in sync with the last valid rules. Fix the rule without restarting.
5. Exercise the gallery at 1280 × 720 and inspect scrolling at large text
   sizes. No page needs a running audio server. Studio stays off the ISO list.

## Shared controls

The library owns the Quiet setting rows, device summary, disclosure,
navigation rows and sidebar fade. It also supplies button roles, segmented
selectors, entries, live dropdowns, recessed switches, grooved scales, B
extruded checkboxes and radios, the floating modal and keyboard focus behavior. Scope these
styles to shared classes. Keep gradients and the other indicator variants
available for comparison in Studio.

After a library change, test and stage every native GTK3 application.
A live dropdown must allow silent option and value updates. A floating
modal must restore its opener and release the dim layer when the parent
hides. Compare Sound in the gallery with `kanso-settings --page sound`
in both themes. Only Settings connects to the audio server.

## Test commands

Run `cargo test --workspace` headlessly. Run the two GTK tests
(`gallery_interactions` and `sidebar_and_resizing_scrollbars`) separately
with `--ignored` so GTK initializes on one thread per process. Start the entire
display test under `scripts/run-isolated-session.py` as described in the
[session guide](../../docs/session-reliability.md#exercise-changes-in-isolation).
For a live experiment
use `kanso-studio --page lab --css /path/to/experiment.css`. The app watches
the shared CSS inputs and that file, including atomic replacements. Click the
text percentage to return to the original font size.

## Gallery layout

The initial size is up to 1024 × 740, with room for a titlebar and panel on
short displays. At 1280 × 720 with system text at Google Sans 10, each
page fits with optional sections in their initial state. At 850 × 720
with normal text and 1024 × 720 with 150% text, pages can scroll vertically.
Check that no page requires horizontal scrolling. Long sidebar labels wrap.
Specialized inputs stacks its columns when needed and keeps existing edits.
At 90% and 150%, the corresponding zoom button becomes unavailable.
If it held focus, focus moves to the percentage button.

On Buttons the state chart is a fixed reference. Moving or pressing the
pointer over a sample must leave it unchanged. Use Actions for live input.

## Category typography

Open Production → Typography (`--page type`). Compare **Sound** and
**Hardware & desktop** with the corresponding labels in Settings. Use the
shared category roles for both samples. Category names use 1.2 rem bold
and group headings use 1 rem medium in the muted foreground. Check the
same weights in Light and Dark. Zoom to 150% and verify that long names
wrap and that all three columns stay within the page.

## Sidebar

Studio opens at Examples → Sound. The pages follow the
[Studio index](../../docs/design-system.md#studio-index) in order under
Production, Examples and Experiments. Check that the scope above the title
matches the selected group on direct launch and after every page change.
Use the arrow keys across section boundaries. Headings are never selectable or Tab stops.
The page IDs for Colors and spacing and Tabs and segments remain
`foundations` and `navigation`. Check direct launch with `--page`.

In both themes, check that the sidebar starts flush with the window background
under the title bar. Its tint should build through the brand area and reach
full strength by the first menu row. Scroll the menu and verify the fade
stays fixed and the vertical separation below the header stays uniform.

## Button layouts

Compare Apply and Cancel in Dark and Light. Both catch light along the
top edge. Apply has a stronger fill and slightly heavier label. Check
that its face brightens clearly on hover in Dark, even with a near-white
accent, then darkens on press. Cancel should show a smaller change in
tint and a much shallower shadow in both themes. Its top edge stays
visible through the press. Disabled buttons stay flat. Keyboard focus
adds the short mark without hiding the gradient.

Open Button layouts with `--page layouts`. The mock scale starts at 125%
with a pending 150% choice. Apply it, restore the default and cancel to
recover 150%. Connect the headphones, forget them and undo the action.
Try Discard, Cancel and Save in the dialog. Each result offers Reopen
dialog and returns keyboard focus to Save when reopened. These examples
do not modify display settings, Bluetooth devices or files.

## Keyboard navigation

Use Up and Down in the sidebar to select a page. Stop at the first and
last items. Right or Enter goes into the page at any window size. Escape
returns to the selected sidebar row. Right immediately after returning
restores the previous control if it is still available. Left also returns
from the leading edge of a page when the control does not use it for editing.
Horizontal directions mirror in a right-to-left layout.

Tab and Shift+Tab cycle through the sidebar, header, current page and
theme controls in opposite directions. Each list contributes one stop.
Finish each column in reading order with Tab. Arrow keys move between
visual neighbors. Check that cycling leaves the page unchanged. Skip disabled controls,
filtered rows and collapsed sections. On Compare, cross between matching
rows without changing the other list's selection, then reverse direction.
On Overlays, check that Escape closes the volume popover first and that
focus follows Dismiss and Show again.

Keep native arrows for sliders, text editing and combo-box values. Use
Tab to leave those controls. Up and Down scroll the Typography page.

## Keyboard focus

Keyboard navigation shows a short mark beside the focused row or gradient
sample. Use Ctrl+Up/Down to move the mark independently of selection.
Tab to a slider and adjust it with the arrow keys. A soft, single-color glow
should follow the thumb to both ends without outlining the track. Verify
these cues with both flat and Roomy highlights on Gradients in both themes.

Click a row or drag the focused slider. The keyboard cue should disappear
on press while the control retains focus. Only Tab, Shift+Tab, arrows,
Home, End and Page Up/Down should reveal it again. Keep text editing
and shortcut recording free of new cues. Letters, digits, modifiers,
activation keys and key releases must not reveal a hidden cue or clear
an existing one. Alt+Tab away and back in each case and verify that the previous
focus visibility is preserved.

Tab through the gallery in Dark and Light at 100% and 150%. Checkboxes
and radio buttons on Selection show a halo around the indicator.
Selectable token names and disclosure headings use the same leading mark
as rows. Expand a section and keep the mark beside
its heading. Inputs, number fields, search, the CSS editor and scrollable pages place
the mark in their leading gutter, clear of the caret and selected text.

Check both switch positions for keyboard glow. Buttons,
including icons, theme and zoom controls, show a short centered mark
under the content. Compare with the Focused example on Buttons. Tab to
Profile and check that a soft glow fades out around the arrow. Space
flips it up, Escape flips it back down and the value stays in place.
Check the volume popover with Tab and Escape. Pointer presses
should clear these cues without disrupting control activation or editing.
No dashed or solid focus frames should appear.

## Selection gradient reference

Keep selectors flat throughout Studio, including the gallery sidebar,
tabs and floating menus. Open `kanso-studio --page gradients`. Only this
page previews D3 Roomy. At 1280 × 720 the four examples and the collapsed
Earlier studies heading should fit without scrolling.

Select a folder, a two-line audio output and a recent file. Open each
dropdown, hover another option and verify that the check stays on the
saved choice. Turn off Roomy highlights to compare the same controls
with flat fills. All selections should survive switching back, changing
themes and visiting other pages. The gallery sidebar and other pages
always keep their own flat highlights.

Adjust Fade length and Fullness, then reset both with the undo button.
Check the leading edge and vertical coverage of both one-line and two-line
rows at 1× and 2×. Expanding Earlier studies reveals the other fourteen
row styles and the Compact Roomy, Mist and Edge glow dropdowns. Select a
style to update the archive preview, then select a device to change the
icon on all fourteen samples. Its controls and selections are independent
of the Roomy examples above.

Hover an unselected row, hold the pointer button down, then release and
move away. The whole gradient, including the leading cap, should ease
between the theme's hover, pressed and selected colors in 120 ms. Pressing
an already selected row deepens the accent. Moving to a different row
must leave no residual fill. The shape samples always preview selection
and respond to hover and press. Test both highlight styles in both themes.
GTK's animation setting applies.

Mist uses a feathered semicircle centered on the leading icon. Fade length
changes only the trailing fade. Check that the cap meets the body smoothly
at 1× and 2× and the fade stays near the content on wide windows. Mist,
C1–C5 and D1–D4 use 36% peak opacity and semibold body text in Light, 30% and medium
in Dark. Hover adds four percentage points to the selected fill.

## Settings typography and density

Use Quiet for settings. On Experiments → Compare, the left sample should
match the unframed device list on Sound. The compact Framed alternative
on the right is for comparison. Change the volume and device on each side
and check that the other side keeps its values.

Compare Sound, Inputs and Settings examples (`--page examples`) in Dark and
Light at 1280 × 720 and 100% text size. The page content should fit without
scrolling with Advanced collapsed. Use subtitle for section headings, body-lg
for settings and device names, muted body for details and body-medium for
percentages. Keep 28px between sections, 8px below headings, 12px between
settings, 6px above grouped sliders and 3px above descriptions. Allow single
and two-line rows to grow beyond their 40px and 56px minimum heights.

Check that Name and Profile align. Adjust Volume limit, disable it and
re-enable it without losing the percentage. Filter devices and check flat
selection on both device lists. An unmatched search explains the empty list.
Escape clears the search and keeps focus there. Escape again returns to the
sidebar. On Settings examples, adjust Brightness,
change Power mode and disable Notification banners. The message preview
setting should become insensitive and retain its value when enabled again.

## Recessed entries and raised dropdowns

Check Name and Search devices stay recessed in both modes. Click either
field and keep the pointer over it. The border and inset should match the
resting face. Tab into each field to check the leading keyboard mark.
Clear Name to verify the error border still appears while editing.

Profile should catch light at the top and cast a shallow shadow. Hover lifts it, pressing
removes the shadow and disabling it leaves it flat. Open Profile with the first,
middle and last options selected. The list joins the same edge of the
button for each selection. When space below is limited, it opens above
if it fits there. Verify the joining edges are square and the trigger
stays visible in both positions. The arrow points up while open and down
after dismissal. Check for one continuous fill with rounded outer corners,
no dividing line and no underlying text. Move to another option. The check
stays on the saved value until activation.
Escape preserves it. Clear Name to show the error and disable Profile.
Restore a name and confirm the previous profile returns. Check the same
menu styling in Settings examples, Button layouts and Materials.


## Selection indicators

At 1280 × 720, open Production → Selection. Verify that Alerts and Playback
use B · Extruded, alongside Switches and above the flat Single selection list.
Down from Repeat alerts moves to the list even though Alerts has more rows.
For the three independent samples, open Experiments → Compare and expand
Compare indicator styles. Compare A · Illuminated, B · Extruded and C · Intruded.
Check the empty and selected states of both controls. In Dark, both shapes
should stand out on the window and over lighter wallpaper without bright
outlines. The disabled radio should stay subdued. Extruded catches
light above and casts a short shadow below its 1px lip. In Light, the lip
should blend into the lower border without a dark stripe. Hold a press on a
checkbox or radio button in B. Its face should move down 1px immediately,
replacing the lip and cast shadow with a tight inner shadow below the
glass. In Dark, check that the pressed checkbox has no bright spots at
the upper corners. The face and mark keep their shape. Release raises the
face without moving the label. Compare B’s
keyboard glow in both themes, especially Dark.
Selection changes only the check, dash or radio mark. Intruded has a light,
translucent center and no outline. The inner shadow is strongest at the
top left and fades toward the bottom right. Check that the radio stays
round and that pressing or focusing either control preserves the direction
of the shading without a bright rim, external lip or cast shadow.
Selected radio buttons in A and B show a flat, solid accent dot. C shows
a 10px ball with an upper-left highlight, a shaded underside and a short
contact shadow. It shrinks to 8px on press. Check the smooth circular edge
at 1× and 2× in both modes. Tab through the indicators to confirm the
focus glow preserves the depth.
Each column has independent controls. All alerts starts mixed. Click its
label to select all, then again to clear all. Toggle individual alerts to
restore the dash. Switch playback options with Up and Down, and verify
that the disabled choice is skipped. Tab should light the indicator
without changing the choice. The keyboard glow should fade outward without brightening the outline. Pointer presses clear the
keyboard cue.

## Pointer feedback

In both themes, hover over enabled buttons, dropdown triggers, switches,
number steppers, checkboxes and radios for a hand cursor. The hand clears
when an action becomes unavailable under a stationary pointer.
Sliders show an open hand only over the round
handle. The track keeps the default arrow. Press either to start dragging
with a closed hand, then release to restore the cursor at that position.
Press in the outer padding above and below the track. When GTK leaves
the handle in place, the cursor must stay an arrow.
Hover and dragging alone must leave the focus glow off. Check that the
cursor resets on exit, disabled controls stay unlit and editable text
keeps its text cursor. Open Profile and move from an option back to the
header. Both the label and arrow should show a pointing hand. Moving
outside the header should restore the normal cursor.

## Switch preview

On Selection, compare Play sounds, Repeat alerts and Unavailable in both
themes. The raised thumb should take the accent when on while the
recessed track stays neutral. Try a click, drag and Space. Check
that keyboard focus lights the track and skips the disabled switch.
These switches only change their own state in Studio.

## Slider grip

On Sound, compare the volume slider with System sounds in both themes.
The 24px raised handle has three vertical grooves. Drag it along the
recessed 8px track and check that it stays raised and centered while held.
Keyboard glow follows the handle. Check both endpoints, mute and
arrow keys, then compare Balance under Advanced and Brightness in
Settings examples.

## Progress

Open `--page progress` at 1280 × 720 in Dark and Light. Compare the
percentage and recessed track with the moving segment and rotating arc.
The solid segment crosses the track at constant speed in one second.
At each edge, three quarters slide out of view before it turns smoothly
and reappears. The rounded ends clip the segment without any fade.
Pause freezes all three. Resume continues from the same frame and Restart
starts a fresh cycle even while paused. With GTK animations disabled,
the preview waits for Resume. All operations are simulated.

## Navigation

Open `--page navigation` at 1280 × 720 in Dark and Light. Recent,
Starred and Downloads show six, three and four sample files respectively.
The active tab has a flat tint and underline. List, Tiles and Grid
rearrange the current collection into one, two or three columns. The
raised segment slides within its recessed track and moves immediately
when GTK animations are off. Switch collections and verify the chosen
view persists. Try rapid clicks and arrow keys. Keyboard focus should
be visible independently of selection. All file names are examples.

## Scrolling

At 1280 × 720, compare the Minimal scrollbar in playlists of 24, 16 and
12 tracks. Each playlist must use the shared `style_scroll` geometry without
a sample-specific width override. Its floating thumb stays 4px wide on hover,
drag and keyboard focus. Check that dragging either tip keeps the original grab point.
Pressing the empty track centers the thumb under the pointer, limited by
the scroll boundaries. Check the open and closed hand cursors. Tab between
playlists and use Up and Down to scroll only the focused one. The thumb
glows only for keyboard focus.

## Floating surfaces

Run `--page floating` in both themes at 1280 × 720. Strong elevation
starts off. Compare the default light shadow with the stronger one using the same acrylic
material. Hover over the three dots for a tooltip, open Details, and
right-click the illustration for the context menu. Open Add to album
and choose Travel. The status should change without writing any files.
Check Escape and keyboard access through the three-dot button. Inspect
backdrop blur on Wayfire, which supplies the popup blur effect.

Open Details and the actions menu before switching elevation, then reopen
each after switching on and back off. Check that the entire contents fit
without scroll arrows, including the album submenu. Inspect the rounded
corners over the sky for square patches of blurred shadow.

In either elevation mode, Details and the three-dot menu should open 4px
below their buttons. After opening the three-dot menu, right-click the
image and verify that the same menu still opens at the pointer.

## Dialogs

Run `--page dialogs` at 1280 × 720 in Dark and Light. Translucent acrylic
starts on. Preferences, Rename and Delete always open in floating modal
windows. Check the background blur on Wayfire and verify that the text and
controls remain opaque. Turn the switch off and reopen all three examples.
Only the fill should change to opaque. Verify the gallery dims, keyboard focus
stays inside the dialog and Escape or Cancel restores the opening button.
Open by keyboard and verify the focus cue follows into the dialog and back.
Click the shaded parent while Rename is open. The file name keeps focus.
Delete defaults to Cancel and only simulates deletion. Rename rejects blank
names with an inline explanation. Saved preferences and names persist only
within the running preview.

## Feedback and notifications

Open `--page feedback` in Dark and Light at 1280 × 720. Copy link gives
a six-second toast. Archive replaces it and changes the status badge.
Undo restores the photo, and Restore works even after the toast expires.
Press Notify repeatedly. Three distinct cards fit alongside Undo. Repeated
events move to the front. Dismiss removes one card and updates the count.
Favorite, Join and Save also confirm the action with a toast.
If Undo holds focus when the toast expires or is replaced, focus returns
to Restore. Removing a card moves focus to the next available card or Notify.

Compare the four labeled inline alerts: Information, Success and Warning stay
neutral grayscale with explicit icons and copy, while Error uses the shared
destructive color. Start Sync album and Export photo
together. Each button shows its own busy state for three seconds. With
GTK animations disabled, the busy text remains without rotation. All
actions stay in memory, including copying, saving and sending notifications.

## Content and organization

Open `--page content` at 1280 × 720 in Dark and Light. Expand Projects
and Field trips, switch folders, then sort by Name, Kind and Size. Repeat
a header to reverse the order. The selected file and its details stay
together. Collapse File details and reopen it. Clicking a tag label or its
padding leaves it intact. Only the × button removes the tag. Tab to each
removal button and use Space to remove all three tags.
Restore tags resets just that file. Blue hour.jpg has the same tags in
Coast and Favorites.

Open Inbox for the empty state. Browse Coast reopens both parent sections.
Reload shows static placeholders for 1.5 seconds, including with animations
off. Switching folders during loading cancels the pending refresh and
immediately enables Reload. Move through both branches with Up and Down
and check that entering a folder selects it. All files,
folders and tag changes exist only in the preview.

## Window-level elements

Open `--page windows` at 1280 × 720 in Dark and Light. Use the Pictures
and Trips breadcrumbs to browse folders. Click the Coast label, return
to Trips, then click the arrow on the Peaks row. Try the grouped
Back and Forward buttons. Choosing a different folder after going back
starts a new route. Each folder remembers its selected photo.

Drag the divider or Tab to it and press Left and Right. Both panes must
remain usable. Drag a photo onto the album cover and check the floating
thumbnail, accent outline and drop prompt. Leaving the target, dropping
outside or pressing Escape leaves the cover unchanged. Dragging the
current cover shows why it cannot be applied again.

Select a photo and use Set cover or press Enter. A check
marks the cover across folders. Undo and Redo change only the cover.
Switch between Active and Inactive to compare the frame, controls and
shadow without losing the selection or split position. Reset restores
the initial view. All images and edits stay inside this preview.

## Specialized inputs

Open `--page specialized` in Dark and Light at 1280 × 720. Type a seat
count or use the steppers and Up/Down within the 1–99 range. Reveal and
hide the sample password. Edit Notes on multiple lines, check the character
count, then use Select all to compare the selection and caret colors.

Pick a day and check the date above the calendar. Step hours past 23 or
minutes past 59 and verify each wraps to 00 independently. Pick a swatch
or type a six-digit RGB value. An invalid edit keeps the last valid preview.

Activate Record shortcut and try Ctrl+K. Record again and press Escape
or Tab to keep the previous combination. Backspace during recording clears
it. All values stay in this example. No shortcut is registered or saved.

Click into the text fields and type. Only keyboard navigation should
reveal focus marks. Click outside a selection in Notes or any entry to
clear it and the caret. Press or hold − or + in Seats, Hours and Minutes. Values should step
without flashing a caret or selection, even on the first frame. Clicking
the digits still starts editing. The current palette choice carries a
check inside the swatch.

Check the calendar at 1024 and 1280 pixels wide and with larger text.
The centered month and year sit between single month and double year
chevrons. All six weeks align with the localized weekday headings.
Each numeral sits in the center of a square button with 6px corners.
The selection uses the solid accent. Hover shows a lighter fill without
changing the date and clears on leave. Today has a thin outline when
another date is selected. Pick a muted day to enter the adjacent month.

Check hover and press on each arrow, including advancing from leap day
to the following year. Tab through the four arrows and the selected date.
Move by day or week with the arrow keys, by month with Page Up/Down,
and by year with Ctrl+Page Up/Down. Focus follows the selection across
month boundaries. Home returns to today.

## Toggle buttons experiment

Open `kanso-studio --page toggles` in Dark and Light at 1280 × 720, 850 × 720
and 150% text size. `F · Keycap in well` renders the approved shared
`kanso_ui::Toggle` (`.ku-toggle`), while `A`–`E` remain local comparisons
across active, inactive, icon-only, and text-only buttons. Switch the `A`–`F`
segmented selector in the pane header preview (defaulting to `F`) to inspect
each treatment beside the shared `All apps` icon-only segmented control and a
disabled checked toggle.

## Switches experiment

Open `kanso-studio --page switches` in Dark and Light at 1280 × 720, 850 × 720
and 150% text size. `D · Accent thumb` renders the shared `switch.ku-switch`
default. A shows the former filled track. Compare the On, Off and Disabled samples for B · Pilot light,
C · Rail and D · Accent thumb. The track should keep its Off depth in all
three. Only the dot, line or thumb should carry the accent when on.
Use the A–D selector in **In context** (initially D) and verify that switching
variants preserves toggle states and keyboard focus leaves the recess intact.

## Checkboxes & radios experiment

Open `kanso-studio --page selectors` in Dark and Light at 1280 × 720, 850 × 720
and 150% text size. `C · Subtle dome · Current` renders the shared checkbox and
radio default (borderless `@ku_segment_face` matching `kanso_ui::Segmented` with
1 px tactile press travel), compared against flatter satin (`A · Soft satin`,
`B · Satin sheen`) and deeper keycap references (`D · Soft keycap`,
`E · Legacy extruded`) across checked, mixed, unchecked, radio on/off and
disabled states. Switch the `A`–`E` selector in **In context** (initially `C`)
to inspect live checkboxes and radio buttons directly beside the shared
**Window state** segmented control and switch while preserving selection states.

## Sliders experiment

Open `kanso-studio --page sliders` in Dark and Light at 1280 × 720, 850 × 720
and 150% text size. `A · Current` renders the shared `ku-scale` default
(`10 × 18` top-lit accented keycap with centered `2 × 8` `@kanso_accent` line on
a `6 px` intruded well), while `B · 8 px well` remains a local reference using
the same handle on an `8 px` well. Switch the `A` / `B` segmented selector in
the **In context** preview panel (defaulting to `A`) to evaluate each treatment
across an interactive volume row with a live Mute toggle (`.ku-muted`), a
center-marked Balance slider, and an unavailable disabled slider.

## Segmented controls experiment

Open `kanso-studio --page segments` in Dark and Light at 1280 × 720, 850 × 720
and 150% text size. `C · Subtle dome · Current` renders the approved shared
`kanso_ui::Segmented` default (`10 px / 7 px` recessed trough, `3 px` padding,
top-lit `@ku_segment_face` with a gentle gloss gradient, soft bottom edge and
`@kanso_shadow` lift, sized to `36 px` standard and `30 px` compact), `A`–`B`
keep flatter satin references (`A · Soft satin`, `B · Satin sheen`), and `D`–`F`
step up through glossier keycap treatments (`D · Soft keycap`,
`E · Sculpted pillow`, `F · Legacy keycap`). Switch the `A`–`F` selector in the
**In context** panel. Its selected letter uses the system accent and contrasting
text via `.accented()`. Start on `C` and inspect each treatment directly beside
real `Cancel` (`Secondary`) and `Apply` (`Primary`) buttons, a compact two-way
switcher, a disabled segment and an icon-only header switcher.

## Production menus

Open Production → Menus (`--page menu-reference`) in both themes. Verify that
the taskbar sample uses Default (A). Open Snug (C) for GTK commands and
Quick bar (F) for a Thunar selection. The five icons appear only on F.
Both Open With submenus use C. Verify that the floating examples, submenus and **Jump to** share the [command menu surface](../../docs/design-system.md#floating-command-menus). Activate Pin to taskbar, toggle Show Hidden Files and
choose Wallpaper under **Jump to**. Only the preview should respond.
Change the taskbar edge dropdown and confirm it keeps the selected value.
Use **Compare variants** and **View default** to move between the two pages.
Check that the sidebar selection, keyboard focus and heading follow the link.

## Context menus experiment

Open `kanso-studio --page menus` in Dark and Light at 1280 × 720, 850 × 720
and 150% text size. Compare `A · Default` (36 px taskbar row pitch) side by side with tighter rhythms (`B · Balanced` 30 px, `C · Snug`
26 px, approved for GTK applications and initially selected, `D · Classic` 24 px matching previous `adw-gtk3` density),
full-bleed bands (`E · Edge-to-edge` 26 px) and a Thunar-focused top
quick-action strip (`F · Quick bar`). Toggle `vs Default` and `App + Shell`
to evaluate a compact file-manager menu next to an illustrative shell menu at A spacing, and
click **Open popup** or right-click the stage to test each variant as a real
Wayfire-blurred `GtkMenu` with a cascading `Open With` submenu.

## Storage experiment

Open `kanso-studio --page storage` in both themes. Switch among System SSD,
Media HDD and USB drive. Verify capacity and free space update and selection
returns to the drive root. Folders and File types group the same sample files.
Expand a branch with its arrow. Double-click a folder to zoom and use Parent
folder to return. Shares refer to the current subtree. The folder tree on the left and
treemap on the right share the full pane height. Drag the vertical divider
or focus it and use Left and Right. A narrow tree hides the Share column
to preserve names and sizes. Each rectangle represents a file. Hover
for its path and size, then click to reveal the row. Selecting a folder
highlights its descendants. No filesystem scan or cleanup action runs.
