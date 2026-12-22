# Kanso UI

This independent GTK3 library implements the [global UI rules](../../docs/design-system.md).
It owns the shared stylesheet, controls, typography fallback, layout helpers,
keyboard and pointer behavior and live GTK setup. Settings owns persistent
appearance choices and generated files. The library never writes them.
The [Studio gallery](../kanso-studio/SPEC.md) owns experiments and local sample data.

## Use in a native app

Add `kanso-ui = { path = "../../../kanso-ui" }` to the UI crate under
`apps/<app>/crates/<app>-ui`. Leave the headless core and CLI independent of GTK.
After GTK initialization, a single-window application can use the following
pattern in the code that owns its main loop.

```rust
let window = gtk::Window::new(gtk::WindowType::Toplevel);
let _style = kanso_ui::foundation::initialize(&window, "");
window.add(&kanso_ui::button("Save", kanso_ui::Action::Primary));
window.show_all();
gtk::main();
```

Keep the returned handle until the last window closes. In a GTK application
activation callback, retain it in application state. Dropping it removes the
screen provider and cancels its watches. For multiple windows or explicit
configuration roots, keep one `LiveStyle::install(kanso_dir, app_css)` per
screen and call `foundation::bind_window` for each interactive window.
Repeated binds preserve the current focus cue and reuse the existing handlers.
Use `with_frame` and `update_frame` for anchor-specific styling. Keep these
callbacks cheap and avoid capturing the owning window or daemon.

The loader reads installed and user colors, type, attached surfaces and floating menus, shared
components, local rules, generated geometry and frame adjustments in that
order. It watches the user theme directory and its `gtk-3.0` sibling. When
a profile is missing it watches the nearest available parent until the user
directories appear. It handles atomic saves and directory replacements and
retains the previous provider on CSS parse failure. The runtime defaults
come from the system skeleton. Both mode palettes and structural CSS are
also compiled from those same files for a missing installation. New palette
roles belong in both modes and the Settings generator.

Use the shared helpers for actions, latched toolbar toggles (`Toggle`),
segmented selectors (`Segmented`), entries, dropdowns, indicators, ranges,
choices, prompts, scrolling and settings groups. Wire
task-specific labels, selection, navigation and recovery in the app. Every
scrolled container uses the shared 4 px thumb inside a 14 px target.
`style_scroll` and `attach_scrollbars` reserve space without changing axis
policies. Verify drags on both axes and interrupted gestures with
`tests/scrollbar.rs` as part of `make test-ui-visuals`. Document a
justified local control in the [exception registry](../../docs/design-system/exceptions.toml).

## Command menus

Use [the shared menu rules](../../docs/design-system.md#floating-command-menus)
for floating commands. `context_menu()` returns a native GTK menu with room
for checkmarks only when needed. `actions_menu()` adds the Settings density.
`append_command()` connects a label to a callback and makes the item visible.
`icon_menu_button()` attaches the menu to a labeled, keyboard-accessible trigger.
Use `menu()` or `Dropdown` for selecting a value.

## File selection

Use `file_picker::open` or `file_picker::save` with the parent window.
Call `file_picker::enable_portal()` at process startup before GTK and
worker threads if the app also supports direct launches outside the session.
Configure filters and multiple selection before `file_picker::present`.
Its callback receives accepted local paths. Closing the parent cancels
the request. For synchronous document workflows use `run_one`.
Use `select_file` for preselection, including the missing-file fallback.

Run `scripts/tests/test-native-pickers.py [directory-with-binaries]`
to verify Thunar on private Wayfire, including Cancel,
multiple images, default save names and safe handling of existing files.

## Verification and packaging

This library exposes no executable or CLI flags. Run these checks from the
repository root.

```sh
cargo test --locked --manifest-path apps/kanso-ui/Cargo.toml
python3 scripts/lint.py --strict
make test-ui-visuals
make test-ui-apps
```

The first command works without a display. The isolated graphical tests
verify live palette, icon and font changes, invalid input recovery, frame
precedence and provider cleanup. Repeated renders must match the four
reviewed references. See [visual review](../../docs/design-system.md#visual-regression-tests)
for the update procedure. Put app interaction tests in the UI crate, mark
them `#[ignore = "requires an isolated GTK display"]` and call
`kanso_ui::foundation::assert_isolated_session()` before GTK initialization
or reading configuration. The app runner discovers these tests and gives
each one a separate process. Test all consuming apps when the library changes.
Stage each with `scripts/stage-ui-app.sh APP OUTPUT.tar.gz` and refresh the
package release and source checksum. No gallery installation is required.
