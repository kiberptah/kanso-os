"""Regression cases for new apps, shared controls and package source archives."""
import hashlib
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import ui_policy  # noqa: E402


class NativeUiPolicy(unittest.TestCase):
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
                    self.assertNotIn("apps/kanso-ui/tests", names)
                    if app != "kanso-studio":
                        self.assertFalse(any(path.startswith("apps/kanso-studio/") for path in names))
                    for layer in ("tokens-dark", "tokens-light", "extruded", "geometry", "typography"):
                        self.assertIn(f"configs/skel/.config/kanso/{layer}.css", names)
