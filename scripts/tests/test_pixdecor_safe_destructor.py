#!/usr/bin/env python3
"""Tests for pixdecor safe simple_decorator_t destructor patch."""

from __future__ import annotations

import hashlib
from pathlib import Path
import unittest

REPO_ROOT = Path(__file__).resolve().parents[2]
PIXDECOR_PKGBUILD = REPO_ROOT / "packages" / "pixdecor" / "PKGBUILD"
SAFE_DESTRUCTOR_PATCH = (
    REPO_ROOT / "packages" / "pixdecor" / "safe-decorator-destructor.patch"
)


class TestPixdecorSafeDestructor(unittest.TestCase):
    def test_pkgbuild_registers_and_applies_safe_destructor_patch(self) -> None:
        pkgbuild = PIXDECOR_PKGBUILD.read_text(encoding="utf-8")
        digest = hashlib.sha256(SAFE_DESTRUCTOR_PATCH.read_bytes()).hexdigest()

        self.assertIn("'safe-decorator-destructor.patch'", pkgbuild)
        self.assertIn(
            'patch -Np1 -i "${srcdir}/safe-decorator-destructor.patch"', pkgbuild
        )
        self.assertIn(f"'{digest}'", pkgbuild)

    def test_destructor_uses_weak_transformed_node_not_raw_view(self) -> None:
        patch_text = SAFE_DESTRUCTOR_PATCH.read_text(encoding="utf-8")

        self.assertIn(
            "+    std::weak_ptr<wf::scene::transform_manager_node_t> transformed_node;",
            patch_text,
        )
        self.assertIn("+        this->transformed_node = tmgr;", patch_text)
        self.assertIn("+    if (auto tmgr = transformed_node.lock())", patch_text)
        self.assertIn(
            "-    if (view && view->get_transformed_node() &&", patch_text
        )
        self.assertNotIn("+        view->get_transformed_node()", patch_text)


if __name__ == "__main__":
    unittest.main()
