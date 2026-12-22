"""Static checks for shared controls, per-application styling and reviewed exceptions."""

from __future__ import annotations

import re
import tomllib
from collections import Counter
from pathlib import Path

# Only interactive controls with a shared constructor or styling helper.
CONTROL = re.compile(
    r"\b(Button|MenuButton|CheckButton|RadioButton|ToggleButton|Switch|Entry|Scale|SearchEntry|"
    r"SpinButton|ProgressBar|ComboBoxText|ScrolledWindow)::(?:new|default|with_\w+|builder)\s*\("
)
STYLED_CLASSES = re.compile(r'[^;]*?\)\s*,\s*"([^"]+)"\s*,?\s*\)')
CONTROL_NODE = re.compile(
    r"(?<![.#\w-])(?:button|menu|menuitem|popover|entry|switch|scale|scrollbar|radiobutton|checkbutton|"
    r"progressbar|levelbar|combobox|spinbutton|scrolledwindow)(?![\w-])"
)
# Keep Rust strings intact when finding test item boundaries, including CSS
# with unmatched braces and raw strings containing a lower hash delimiter.
RUST_LITERAL = re.compile(
    r'(?P<comment>//[^\n]*|/\*.*?\*/)|b?r(?P<hashes>#*)"(?P<raw>.*?)"(?P=hashes)'
    r'|"(?P<string>(?:[^"\\]|\\.)*)"|\'(?:\\.|[^\\\'\n])\'', re.S
)
TEST_ITEM = re.compile(r"#\s*\[\s*(?:cfg\s*\(\s*test\s*\)|test)\s*\]")
DELIMITER = re.compile(r"[{}();\[\]]")
LITERAL = re.compile(r"(?<![\w-])(?:#(?:[\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})\b|(?:rgb|hsl)a?\(\s*[.\d])", re.I)
BLOCK = re.compile(r"([^{};]+)\{([^{}]*)\}")


def production(text: str) -> str:
    """Skip only test-gated items, preserving production code after their bodies."""
    masked = RUST_LITERAL.sub(lambda m: " " * len(m[0]), text)
    parts = []
    start = 0
    for attr in TEST_ITEM.finditer(masked):
        if attr.start() < start:
            continue
        depth = 0
        for token in DELIMITER.finditer(masked, attr.end()):
            depth += (token[0] in "{([") - (token[0] in "})]")
            if depth == 0 and token[0] in "};":
                parts.append(text[start:attr.start()])
                start = token.end()
                break
    parts.append(text[start:])
    return RUST_LITERAL.sub(lambda m: " " if m["comment"] else m[0], "\n".join(parts))


def direct_file_picker(text: str) -> bool:
    # Match imports too, including "as" aliases and fully qualified builders.
    code = RUST_LITERAL.sub(" ", text)
    return bool(re.search(
        r"\b(?:FileChooser(?:Native|Dialog|Widget|Button)(?:Builder)?|"
        r"gtk_file_chooser_(?:native|dialog|widget|button)_new\w*)\b", code
    ))


def custom_popups(text: str):
    """Review the popup widget itself, even inside styled(..., "ku-...")."""
    code = RUST_LITERAL.sub(" ", text)
    types = ("Menu", "Popover", "PopoverMenu")
    names = {kind + suffix: kind for kind in types for suffix in ("", "Builder")}
    aliases = re.findall(r"\b(\w+)\s+as\s+(\w+)\b", code)
    aliases.extend((source, alias) for alias, source in re.findall(
        r"\btype\s+(\w+)\s*=\s*(?:gtk::)?(\w+)\s*;", code
    ))
    for source, alias in aliases:
        if source in names:
            names[alias] = names[source]
    for match in re.finditer(
        r"(?<!gio::)\b(?P<type>\w+)\s*::\s*(?:new|default|builder|from_model|new_from_model)\s*\("
        r"|\bObject::(?:new|builder)::<(?:gtk::)?(?P<object>\w+)>\s*\("
        r"|\bgtk_(?P<ffi>menu|popover|popover_menu)_new\w*\s*\(", code
    ):
        kind = names.get(match["type"] or match["object"])
        if match["ffi"]:
            kind = match["ffi"].title().replace("_", "")
        if kind:
            before = code[max(0, match.start() - 150):match.start()]
            binding = re.search(r"\blet (?:mut )?(\w+)\s*=\s*[^;{}]*$", before)
            yield f"{kind}.{binding[1] if binding else 'anonymous'}"

    # Hand-built popup windows also need review. Identify each picker by its
    # enclosing type or free function, even when two use the same local name.
    for match in re.finditer(r"\bWindowType\s*::\s*Popup\b", code):
        owners = re.findall(r"^(?:pub(?:\(\w+\))?\s+)?(?:impl|fn)\s+(\w+)", code[:match.start()], re.M)
        yield f"PopupWindow.{owners[-1] if owners else 'anonymous'}"


def custom_controls(text: str):
    # A second popup in the same file cannot reuse an approved local binding.
    for name, count in Counter(custom_popups(text)).items():
        yield name
        for index in range(2, count + 1):
            yield f"{name} #{index}"
    for response in re.finditer(r"(\bDialog::with_buttons|(?<=\.)add_buttons?)\s*\(", text):
        yield response[1]
    for match in CONTROL.finditer(text):
        before = text[max(0, match.start() - 150):match.start()]
        if re.search(r"\baction_button\(\s*(?:gtk::)?$", before):
            continue
        if re.search(r"\bstyled\(\s*(?:gtk::)?$", before):
            # styled() adds pointer feedback, but a custom face still needs review.
            classes = STYLED_CLASSES.match(text, match.end())
            if classes:
                if not any(cls.startswith("ku-") for cls in classes[1].split()):
                    yield classes[1]
                continue
        binding = re.search(r"let (?:mut )?(\w+)\s*=\s*(?:gtk::)?$", before)
        name = binding[1] if binding else ""
        if name:
            after = text[match.end():match.end() + 650]
            helper = r"\b(?:action_button|set_action|style_range|style_scroll|attach_scrollbars)"
            if re.search(helper + r"\(\s*&?" + re.escape(name) + r"\b", after):
                continue
        yield f"{match[1]}.{name or 'anonymous'}"


def style_rules(text: str):
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    for block in BLOCK.finditer(text):
        literal = LITERAL.search(block[2]) or re.search(r"\bfont-size\s*:\s*[.\d]+(?:pt|px)\b", block[2])
        for raw in block[1].split(","):
            selector = " ".join(raw.split())
            if ".ku-" in selector or CONTROL_NODE.search(selector):
                yield "override", selector
            if literal:
                yield "literal", selector


def embedded_styles(text: str):
    for token in RUST_LITERAL.finditer(text):
        style = token["raw"] or token["string"] or ""
        if "{" not in style:
            continue
        if "{{" in style:
            # Preserve CSS braces while removing Rust format! arguments.
            style = re.sub(r"(?<!\{)\{\w*(?::[^{}]*)?\}", "value", style)
            style = style.replace("{{", "{").replace("}}", "}")
        style = style.replace("\\n", "\n")
        # Ignore log strings such as "scale {}: {}".
        if re.search(r"\{[^{}]*[\w-]\s*:", style):
            yield style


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
            if "CssProvider::new(" in text:
                yield f"{rel} local CSS provider"
            styles = embedded_styles(text)
        else:
            styles = [text]
        for style in styles:
            if faces is not None and src.parent.name != "kanso-studio-ui":
                for duplicate in duplicated_faces(style, src.parent.name, faces):
                    yield f"{rel} {duplicate}"
            for kind, selector in style_rules(style):
                # Gallery-only comparison sheets may scope many states per
                # sample. List literal palettes individually even there.
                if kind == "override" and rel in {"studio.css", "studio-dark.css"} and src.parent.name == "kanso-studio-ui":
                    selector = "gallery comparisons"
                yield f"{rel} {kind} {selector}"


def studio_index_violations(source: str, guide: str):
    """The sidebar and --page catalog must match the guide, including scope."""
    catalog = source.partition("const SECTIONS:")[2].partition("fn pages()")[0]
    sections = re.findall(r'\(\s*"([^"]+)",\s*&\[([^\]]*)\]', catalog)
    if [name for name, _ in sections] != ["Production", "Examples", "Experiments"]:
        yield "kanso-studio: expected Production, Examples and Experiments in the sidebar"
        return
    page = r'\(\s*"([^"]+)",\s*"[^"]+",\s*"[^"]+",?\s*\)'
    pages = [(key, name) for name, group in sections for key in re.findall(page, group)]
    index = guide.partition("## Studio index")[2].partition("\n## ")[0]
    entries = re.findall(r"^\| `([\w-]+)` \| ([^|]+) \|", index, re.M)
    if not pages or len({key for key, _ in pages}) != len(pages):
        yield "kanso-studio: each page needs one unique ID"
    if pages != entries:
        yield "kanso-studio: match page IDs, scopes and order in SECTIONS and docs/design-system.md#studio-index"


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
        sources = []
        for path in src.rglob("*.rs"):
            text = production(path.read_text(encoding="utf-8"))
            if direct_file_picker(text):
                yield f"{path.relative_to(root)}: use kanso_ui::file_picker for desktop file selection"
            sources.append(text)
        code = "\n".join(sources)
        if not re.search(r"\bfoundation::(?:initialize|bind_window)\(", code):
            yield f"{app}: initialize shared window focus"
        if app == "kanso-settings" and "Theme::load(" not in code:
            yield f"{app}: load canonical layers before applying the GTK wrapper exception"
        if app == "kanso-studio":
            if "kanso_ui::stylesheet(" not in code:
                yield f"{app}: embed the shared stylesheet in preview mode"
            guide = root / "docs/design-system.md"
            if not guide.is_file():
                yield "kanso-studio: missing docs/design-system.md"
            else:
                yield from studio_index_violations(code, guide.read_text(encoding="utf-8"))
        if not re.search(r"LiveStyle::(?:install|with_frame)\(|foundation::initialize\(", code):
            if app not in {"kanso-settings", "kanso-studio"}:
                yield f"{app}: use the shared live theme loader"
        if re.search(r"const FALLBACK_(?:TYPOGRAPHY|EXTRUDED|TOKENS)\b", code):
            yield f"{app}: use the canonical fallbacks in kanso-ui"
        registered = app in records
        record = records.pop(app, {})
        if not isinstance(record, dict) or set(record) - {"reason", "allow"}:
            yield f"{app}: expected a table with reason and allow list in {registry.name}"
            continue
        if registered and (not isinstance(record.get("reason"), str) or not record["reason"].strip()):
            yield f"{app}: explain the design exception"
        entries = record.get("allow", [])
        if not isinstance(entries, list) or not all(isinstance(item, str) and item.strip() for item in entries):
            yield f"{app}: allow must be an array of specific exceptions"
            continue
        if registered and not entries:
            yield f"{app}: remove empty exception record or list the specific exceptions in allow"
        allowed = set(entries)
        if len(allowed) != len(entries):
            yield f"{app}: remove duplicate exceptions in {registry.name}"
        actual = set(exceptions_in(src, faces))
        for item in sorted(actual - allowed):
            helper = "shared controls"
            if re.search(r" control (?:Menu|Popover|PopoverMenu|PopupWindow)\.", item):
                helper = "kanso_ui::context_menu() for commands"
            yield f"{app}: use {helper} or document this exception in {registry.name}: {item}"
        for item in sorted(allowed - actual):
            yield f"{app}: remove stale exception: {item}"
    for app in records:
        yield f"{registry.name}: unknown app {app}"
