"""Static checks for shared controls, per-application styling and reviewed exceptions."""

from __future__ import annotations

import re
import tomllib
from pathlib import Path

# Only interactive controls with a shared constructor or styling helper.
CONTROL = re.compile(
    r"\b(Button|CheckButton|RadioButton|ToggleButton|Switch|Entry|Scale|SearchEntry|"
    r"SpinButton|ProgressBar|ComboBoxText|ScrolledWindow)::(?:new|default|with_\w+|builder)\("
)
LITERAL = re.compile(r"(?<![\w-])(?:#(?:[\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})\b|(?:rgb|hsl)a?\(\s*[.\d])", re.I)
BLOCK = re.compile(r"([^{};]+)\{([^{}]*)\}")


def production(text: str) -> str:
    """Drop trailing Rust test modules, retaining test-gated imports in the main file."""
    return re.split(r"#\[cfg\(test\)\]\s*(?:pub(?:\(crate\))?\s+)?mod tests\b", text, maxsplit=1)[0]


def custom_controls(text: str):
    # styled() adds pointer feedback, but a custom face still needs review.
    for classes in re.findall(
        r'\bstyled\(\s*(?:gtk::)?(?:Button|RadioButton|Entry|ProgressBar|Switch|CheckButton|ToggleButton|Scale)'
        r'::\w+\([^;]*?\),\s*"([^"]+)"', text
    ):
        if "ku-" not in classes:
            yield classes
    for match in CONTROL.finditer(text):
        before = text[max(0, match.start() - 150):match.start()]
        if re.search(r"\b(?:styled|action_button)\(\s*(?:gtk::)?$", before):
            continue
        binding = re.search(r"let (?:mut )?(\w+)\s*=\s*(?:gtk::)?$", before)
        name = binding[1] if binding else ""
        if name:
            after = text[match.end():match.end() + 650]
            helper = r"\b(?:action_button|set_action|style_range|style_scroll|compact_scroll|attach_scrollbars)"
            if re.search(helper + r"\(\s*&?" + re.escape(name) + r"\b", after):
                continue
        yield f"{match[1]}.{name or 'anonymous'}"


def style_rules(text: str):
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    for block in BLOCK.finditer(text):
        selector = " ".join(block[1].split())
        if ".ku-" in selector or re.match(
            r"^(?:button|entry|switch|scale|scrollbar|radiobutton|checkbutton|progressbar|combobox)(?![.\w-])", selector
        ):
            yield "override", selector
        if LITERAL.search(block[2]) or re.search(r"\bfont-size\s*:\s*[.\d]+(?:pt|px)\b", block[2]):
            yield "literal", selector


def duplicated_faces(style: str, owner: str, faces: dict):
    """Match equivalent multi-property control rules across apps, ignoring resets."""
    for block in BLOCK.finditer(re.sub(r"/\*.*?\*/", "", style, flags=re.S)):
        properties = tuple(sorted(re.sub(r"\s+", "", prop) for prop in block[2].split(";") if prop.strip()))
        if len(properties) < 4 or "@kanso_" not in block[2]:
            continue
        first = faces.setdefault(properties, owner)
        if first != owner:
            yield f'duplicates {first} in {" ".join(block[1].split())}'


def exceptions_in(src: Path, faces=None):
    for path in sorted(src.rglob("*")):
        if path.suffix not in {".rs", ".css"}:
            continue
        rel = path.relative_to(src).as_posix()
        text = path.read_text(encoding="utf-8")
        if path.suffix == ".rs":
            text = production(text)
            for name in custom_controls(text):
                yield f"{rel} control {name}"
            if "compact_scroll(" in text:
                yield f"{rel} compact scrollbars"
            if "CssProvider::new(" in text:
                yield f"{rel} local CSS provider"
            # Inspect embedded CSS too, including escaped braces in format! strings.
            styles = re.findall(r'r#"(.*?)"#', text, flags=re.S)
            plain = re.sub(r'r#".*?"#', "", text, flags=re.S)
            styles.extend(re.findall(r'"([^"\n]*\{[^"\n]*:[^"\n]*\}[^"\n]*)"', plain))
        else:
            styles = [text]
        for style in styles:
            style = style.replace("{{", "{").replace("}}", "}").replace("\\n", "\n")
            if faces is not None and src.parent.name != "kanso-studio-ui":
                for duplicate in duplicated_faces(style, src.parent.name, faces):
                    yield f"{rel} {duplicate}"
            for kind, selector in style_rules(style):
                # Gallery-only comparison sheets may scope many states per
                # sample. List literal palettes individually even there.
                if kind == "override" and rel in {"studio.css", "studio-dark.css"} and src.parent.name == "kanso-studio-ui":
                    selector = "gallery comparisons"
                yield f"{rel} {kind} {selector}"


def violations(root: Path):
    registry = root / "docs/design-system/exceptions.toml"
    try:
        records = tomllib.loads(registry.read_text(encoding="utf-8"))
    except (OSError, ValueError) as err:
        yield f"{registry}: {err}"
        return
    platform = records.pop("platform", {})
    if not isinstance(platform, dict) or not all(isinstance(v, str) and v.strip() for v in platform.values()):
        yield f"{registry.name}: each platform exception needs a description"
    apps = root / "apps"
    library = (apps / "kanso-ui").resolve()
    faces = {}
    for css in (library / "src").glob("*.css"):
        # A local copy of a shared component is also duplication.
        list(duplicated_faces(css.read_text(encoding="utf-8"), "kanso-ui", faces))
    for manifest in sorted(apps.glob("*/crates/*/Cargo.toml")):
        try:
            dependencies = tomllib.loads(manifest.read_text(encoding="utf-8")).get("dependencies", {})
        except (OSError, ValueError) as err:
            yield f"{manifest}: {err}"
            continue
        if "gtk" not in dependencies and not manifest.parent.name.endswith("-ui"):
            continue
        app = manifest.parents[2].name
        dep = dependencies.get("kanso-ui")
        path = dep.get("path") if isinstance(dep, dict) else None
        if not isinstance(path, str) or (manifest.parent / path).resolve() != library:
            yield f"{manifest.relative_to(root)}: depend directly on apps/kanso-ui"
        src = manifest.parent / "src"
        code = "\n".join(production(p.read_text(encoding="utf-8")) for p in src.rglob("*.rs"))
        if not re.search(r"\bfoundation::(?:initialize|bind_window)\(", code):
            yield f"{app}: initialize shared window focus"
        if app == "kanso-settings" and "Theme::load(" not in code:
            yield f"{app}: load canonical layers before applying the GTK wrapper exception"
        if app == "kanso-studio" and "kanso_ui::stylesheet(" not in code:
            yield f"{app}: embed the shared stylesheet in preview mode"
        if not re.search(r"LiveStyle::(?:install|with_frame)\(|foundation::initialize\(", code):
            if app not in {"kanso-settings", "kanso-studio"}:
                yield f"{app}: use the shared live theme loader"
        if re.search(r"const FALLBACK_(?:TYPOGRAPHY|EXTRUDED|TOKENS)\b", code):
            yield f"{app}: use the canonical fallbacks in kanso-ui"
        record = records.pop(app, {})
        if not isinstance(record, dict) or set(record) - {"reason", "allow"}:
            yield f"{app}: expected a table with reason and optional allow list in {registry.name}"
            continue
        if record and (not isinstance(record.get("reason"), str) or not record["reason"].strip()):
            yield f"{app}: explain the design exception"
        entries = record.get("allow", [])
        if not isinstance(entries, list) or not all(isinstance(item, str) for item in entries):
            yield f"{app}: allow must be an array of specific exceptions"
            continue
        allowed = set(entries)
        actual = set(exceptions_in(src, faces))
        for item in sorted(actual - allowed):
            yield f"{app}: use shared controls or document this exception in {registry.name}: {item}"
        for item in sorted(allowed - actual):
            yield f"{app}: remove stale exception: {item}"
    for app in records:
        yield f"{registry.name}: unknown app {app}"
