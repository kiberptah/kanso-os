"""Regression cases for new apps, shared controls and package source archives."""
import hashlib
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import ui_policy  # noqa: E402


class NativeUiPolicy(unittest.TestCase):
    def test_direct_file_pickers(self):
        for code in ("gtk::FileChooserDialog::with_buttons(args);", "FileChooserNative::builder()",
                     "use gtk::FileChooserWidget as Custom;", "gtk_file_chooser_dialog_new(args);",
                     "gtk::FileChooserButton::new(args);"):
            self.assertTrue(ui_policy.direct_file_picker(ui_policy.production(code)), code)
        for code in ('// FileChooserDialog', 'let s = "FileChooserNative";',
                     'ui::file_picker::open(parent, title, "_Open");',
                     '#[test] fn probe() { gtk::FileChooserDialog::new(args); }'):
            self.assertFalse(ui_policy.direct_file_picker(ui_policy.production(code)), code)

    def test_command_menu_ownership(self):
        self.assertEqual(list(ui_policy.custom_controls("let popup = gtk::Menu::new();")),
                         ["Menu.popup"])
        self.assertEqual(list(ui_policy.custom_controls(
            'let popup = kanso_ui::styled(gtk::Menu::new(), "ku-actions");'
        )), ["Menu.popup"])
        self.assertEqual(list(ui_policy.custom_controls("""
            let commands = kanso_ui::context_menu();
            let more = ui::actions_menu();
            let button = ui::icon_menu_button(icon, name, &more);
            let item = gtk::MenuItem::with_label(label);
            let model = gio::Menu::new();
            let sample = "gtk::Menu::new()";
            // gtk::Popover::new(Some(&anchor));
        """)), [])
        for expression, kind in [
            ("gtk::Menu::builder().build()", "Menu"),
            ("Menu::from_model(&model)", "Menu"),
            ("Commands::default()", "Menu"),
            ("gtk::builders::MenuBuilder::new().build()", "Menu"),
            ("gtk::ffi::gtk_menu_new()", "Menu"),
            ("Panel::new(Some(&button))", "Popover"),
            ("glib::Object::builder::<gtk::Popover>().build()", "Popover"),
            ("gtk::PopoverMenu::new()", "PopoverMenu"),
        ]:
            with self.subTest(expression=expression):
                code = f"use gtk::Menu as Commands; type Panel = gtk::Popover; let popup = {expression};"
                self.assertEqual(list(ui_policy.custom_controls(code)), [kind + ".popup"])
        self.assertEqual(list(ui_policy.custom_controls("""
impl Picker {
    fn open() { let menu = gtk::Window::new(gtk::WindowType::Popup); }
}
        """)), ["PopupWindow.Picker"])
        self.assertCountEqual(list(ui_policy.style_rules(
            'menu.mine, menuitem.mine:hover, popover.mine, .menu-icon { padding: 2px; }'
        )), [("override", "menu.mine"), ("override", "menuitem.mine:hover"),
             ("override", "popover.mine")])

    def test_scoped_nodes_and_comma_lists_are_checked_individually(self):
        rules = ui_policy.style_rules("""
            .app scrollbar.horizontal slider, .app > scrollbar.vertical { margin: 0; }
            .other, button, .pane > button.local:hover image { padding: 1px; }
            entry.local, .ku-entry { color: #123; }
            .button, #button, .my-button, .button-icon { padding: 2px; }
        """)
        self.assertCountEqual(rules, [
            ("override", ".app scrollbar.horizontal slider"), ("override", ".app > scrollbar.vertical"),
            ("override", "button"), ("override", ".pane > button.local:hover image"),
            ("override", "entry.local"), ("override", ".ku-entry"),
            ("literal", "entry.local"), ("literal", ".ku-entry"),
        ])

    def test_styled_controls_share_the_raw_control_list(self):
        for widget in ("SearchEntry", "SpinButton", "ComboBoxText", "ScrolledWindow"):
            with self.subTest(widget=widget):
                source = f'ui::styled(gtk::{widget}::new(a, b), "custom", );'
                self.assertEqual(list(ui_policy.custom_controls(source)), ["custom"])
                self.assertEqual(list(ui_policy.custom_controls(source.replace("custom", "ku-shared"))), [])
        self.assertEqual(list(ui_policy.custom_controls("""
            let dialog = gtk::Dialog::with_buttons(title, parent, flags, buttons);
            dialog.add_button(label, id);
            dialog.add_buttons(buttons);
            dialog.add_action_widget(&ui::button("OK", Action::Primary), id);
        """)), ["Dialog::with_buttons", "add_button", "add_buttons"])

    def test_ignore_only_test_items_and_preserve_embedded_css(self):
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp)
            (src / "main.rs").write_text('''
                #[cfg(test)] use gtk::Button;
                #[cfg(test)] mod smoke { #[test] fn verify() { Button::new(); } }
                #[test]
                #[ignore = "requires an isolated GTK display"]
                fn check() {
                    if true { let x = r##"button.unused { color: #fff; } }"##; }
                    /* } */ let button = Button::new();
                }
                let before = Entry::new();
                #[cfg(test)] pub(crate) fn fixture() -> [Button; 1] {
                    let css = CssProvider::new();
                    [Button::new()]
                }
                let css = r##"/* "# */ button.local { color: #123abc; }"##;
                let frame = format!(r###".panel scrollbar.vertical {{ padding: {pad}px; }}"###);
                // #[test] fn example() { Button::new(); }
                let after = Button::new();
            ''')
            self.assertCountEqual(ui_policy.exceptions_in(src), [
                "main.rs control Entry.before", "main.rs control Button.after",
                "main.rs override button.local", "main.rs literal button.local",
                "main.rs override .panel scrollbar.vertical",
            ])

    def test_unregistered_controls_and_style_overrides(self):
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp)
            (src / "main.rs").write_text('''
                let custom = gtk::Button::with_label("Custom");
                let local = ui::styled(Button::new(), "own-action");
                let shared = ui::action_button(Button::new(), Action::Primary);
                let scale = Scale::with_range(orientation, min, max, step);
                ui::style_range(&scale, title);
                let css = r#".custom { color: #123abc; }"#;
                let other = "entry.ku-entry { padding: 3px; }";
            ''')
            (src / "style.css").write_text("""
                /* .ku-button { color: #abcdef; } */
                button { background: rgb(1, 2, 3); }
                .ku-scale { min-height: 24px; }
                .details { background: @kanso_bg; }
            """)
            self.assertCountEqual(ui_policy.exceptions_in(src), [
                "main.rs control Button.custom", "main.rs control own-action",
                "main.rs literal .custom", "main.rs override entry.ku-entry",
                "style.css override button", "style.css literal button", "style.css override .ku-scale",
            ])

    def test_duplicated_face_detected_under_another_name(self):
        faces = {}
        original = "button.ku-primary { color: @kanso_fg; border: 0; padding: 3px; margin: 0; }"
        copy = ".my-local { margin: 0; padding: 3px; color: @kanso_fg; border: 0; }"
        self.assertEqual(list(ui_policy.duplicated_faces(original, "kanso-ui", faces)), [])
        self.assertEqual(list(ui_policy.duplicated_faces(copy, "app", faces)), ["duplicates kanso-ui in .my-local"])

    def test_new_app_must_opt_into_the_foundation_and_justify_exceptions(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            crate = root / "apps/kanso-test/crates/kanso-test-ui"
            src = crate / "src"
            src.mkdir(parents=True)
            manifest = crate / "Cargo.toml"
            manifest.write_text('[dependencies]\ngtk = "0.18"\n')
            registry = root / "docs/design-system/exceptions.toml"
            registry.parent.mkdir(parents=True)
            registry.write_text("")
            errors = list(ui_policy.violations(root))
            for expected in ["depend directly", "shared window focus", "shared live theme"]:
                self.assertTrue(any(expected in error for error in errors))
            manifest.write_text(manifest.read_text() + 'kanso-ui = { path = "../../../kanso-ui" }\n')
            main = src / "main.rs"
            init = 'let style = kanso_ui::foundation::initialize(&window, "");\n'
            main.write_text(init + "let edit = Entry::new();")
            self.assertIn("control Entry.edit", next(ui_policy.violations(root)))
            registry.write_text('[kanso-test]\nallow = ["main.rs control Entry.edit"]\n')
            self.assertIn("explain", next(ui_policy.violations(root)))
            registry.write_text(registry.read_text() + 'reason = "Editor inside the canvas"\n')
            self.assertEqual(list(ui_policy.violations(root)), [])
            main.write_text(init)
            self.assertIn("stale", next(ui_policy.violations(root)))
            panel = "let search = gtk::Popover::new(Some(&anchor));"
            main.write_text(init + panel)
            registry.write_text("")
            self.assertIn("kanso_ui::context_menu()", next(ui_policy.violations(root)))
            registry.write_text('[kanso-test]\nreason = "Search field"\n'
                                'allow = ["main.rs control Popover.search"]\n')
            self.assertEqual(list(ui_policy.violations(root)), [])
            main.write_text(init + panel + panel)
            self.assertIn("Popover.search #2", next(ui_policy.violations(root)))
            main.write_text(init)
            self.assertIn("stale", next(ui_policy.violations(root)))
            for entry in ("", "allow = []"):
                registry.write_text('[kanso-test]\nreason = "No remaining controls"\n' + entry)
                self.assertIn("empty exception", next(ui_policy.violations(root)))
            registry.write_text(
                '[kanso-test]\nreason = "Canvas action"\n'
                'allow = ["local.css override button.draw", "local.css override button.draw"]\n'
            )
            (src / "local.css").write_text('button.draw, button.draw:focus { padding: 1px; }')
            errors = list(ui_policy.violations(root))
            self.assertTrue(any("duplicate" in error for error in errors))
            self.assertTrue(any("button.draw:focus" in error for error in errors))
            (src / "local.css").unlink()
            registry.write_text("")
            self.assertEqual(list(ui_policy.violations(root)), [])

    def test_staging_recognizes_compact_and_inherited_ipc_dependencies(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            script = root / "scripts/stage-ui-app.sh"
            script.parent.mkdir()
            shutil.copyfile(ROOT / "scripts" / script.name, script)
            app = root / "apps/kanso-test"
            manifest = app / "crates/kanso-test-ui/Cargo.toml"
            manifest.parent.mkdir(parents=True)
            for name in ("Cargo.toml", "Cargo.lock", "SPEC.md"):
                (app / name).touch()
            for name in ("kanso-ui", "kanso-ipc", "kanso-wayfire-ipc"):
                lib = root / "apps" / name
                (lib / "src").mkdir(parents=True)
                (lib / "Cargo.toml").touch()
            (root / "configs").symlink_to(ROOT / "configs")
            output = root / "sources.tar.gz"
            for dependency, include in [
                ('kanso-ipc={ path = "../../../kanso-ipc" }', True),
                ("  kanso-ipc.workspace = true", True),
                ('kanso-ipc-other = "1"', False),
                ('kanso-wayfire-ipc={ path = "../../../kanso-wayfire-ipc" }', False),
            ]:
                with self.subTest(dependency=dependency):
                    manifest.write_text(f"[dependencies]\n{dependency}\n")
                    subprocess.run(["bash", script, "kanso-test", output], check=True)
                    with tarfile.open(output) as archive:
                        self.assertEqual("apps/kanso-ipc/Cargo.toml" in archive.getnames(), include)
                        self.assertEqual("apps/kanso-wayfire-ipc/Cargo.toml" in archive.getnames(),
                                         dependency.startswith("kanso-wayfire-ipc="))

    def test_all_ui_packages_embed_the_shared_sources_and_canonical_styles(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "app.tar.gz"
            for manifest in sorted((ROOT / "apps").glob("*/crates/*-ui/Cargo.toml")):
                app = manifest.parents[2].name
                with self.subTest(app=app):
                    subprocess.run(["bash", ROOT / "scripts/stage-ui-app.sh", app, output], check=True)
                    digest = hashlib.sha256(output.read_bytes()).hexdigest()
                    package = (ROOT / "packages" / app / "PKGBUILD").read_text()
                    self.assertIn(f"sha256sums=('{digest}')", package)
                    with tarfile.open(output) as archive:
                        names = set(archive.getnames())
                    self.assertIn(str(manifest.relative_to(ROOT)), names)
                    self.assertIn("apps/kanso-ui/Cargo.toml", names)
                    self.assertIn("apps/kanso-ui/src/foundation.rs", names)
                    self.assertEqual("configs/skel/.config/sfwbar/sfwbar.config" in names,
                                     app == "kanso-settings")
                    self.assertNotIn("apps/kanso-ui/tests", names)
                    if app != "kanso-studio":
                        self.assertFalse(any(path.startswith("apps/kanso-studio/") for path in names))
                    for layer in ("tokens-dark", "tokens-light", "extruded", "geometry", "typography"):
                        self.assertIn(f"configs/skel/.config/kanso/{layer}.css", names)
