# Kanso Studio

An optional GTK3 reference app for the design system. Show real, reusable
kanso-ui controls, compositions with synthetic data, and the difference between
dense and quiet controls. The app starts on Sound. All controls are local
examples. Never change audio, desktop settings, user files, or other processes.
No production app migration or global theme installation belongs in this phase.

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
4. Edit CSS in the lab or save a watched file. A bad rule shows an error
   and retains the last valid preview. Reset the experiment without restarting.
5. Exercise the gallery at 1280 × 720 and inspect scrolling at large text
   sizes. No page needs a running audio server. Studio stays off the ISO list.

## Test commands

Run `cargo test --workspace` headlessly and `cargo test --workspace -- --include-ignored`
in a GTK session to include the offscreen interaction test. For a live experiment
use `kanso-studio --page lab --css /path/to/experiment.css`. The app watches
the shared CSS inputs and that file, including atomic replacements. Click the
text percentage to return to the original font size.

## Selection gradient study

Open `kanso-studio --page gradients`. A1–A3 vary the leading corners and
edge softness. B1–B3 move the peak from icon to label and vary the vertical
falloff. Select a sample and adjust Fade length. The sample list must change
without losing its current selection or keyboard focus. The sidebar and Sound
use the chosen fill only while their preview switch is on. Verify all six
in both modes and check that wider windows leave the fade near the content.
The switch starts off. B3 Mist is the initial choice. Both are session-local.

Mist uses a feathered semicircle centered on the leading icon. The Fade length
control changes only the trailing fade. Check that the icon and text stay
in place and that the cap meets the body smoothly at 1× and 2×. Selected
Mist rows use 36% peak opacity and semibold text in Light, 30% and medium in
Dark. Hover adds four percentage points to the selected fill.
