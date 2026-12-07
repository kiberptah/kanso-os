use std::collections::{BTreeMap, BTreeSet};

fn ends_with_continuation(line: &str) -> bool {
    line.trim_end().ends_with('\\')
}

fn strip_trailing_continuation(line: &str) -> &str {
    line.trim_end()
        .strip_suffix('\\')
        .unwrap_or(line.trim_end())
        .trim()
}

/// Reads `key` inside `[section]` from INI text, trimming whitespace around `=` and
/// folding backslash-continued lines cleanly into a single space-separated value.
pub fn get_key(text: &str, section: &str, key: &str) -> Option<String> {
    get_key_with_multiline_flag(text, section, key).map(|(val, _)| val)
}

/// Like [`get_key`], also returning whether the matched key spanned multiple
/// backslash-continued lines in the source text.
pub fn get_key_with_multiline_flag(text: &str, section: &str, key: &str) -> Option<(String, bool)> {
    let mut current_section = "";
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let raw = lines[i];
        let trimmed = raw.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
            current_section = trimmed[1..trimmed.len() - 1].trim();
            i += 1;
            continue;
        }
        if current_section != section
            || trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with(';')
        {
            i += 1;
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == key {
                if !ends_with_continuation(raw) {
                    return Some((v.trim().to_string(), false));
                }
                let mut parts: Vec<String> = Vec::new();
                let first = strip_trailing_continuation(v);
                if !first.is_empty() {
                    parts.push(first.to_string());
                }
                let mut continued = true;
                i += 1;
                while continued && i < lines.len() {
                    let cont_raw = lines[i];
                    let cont_trim = cont_raw.trim();
                    if cont_trim.starts_with('[')
                        && cont_trim.ends_with(']')
                        && cont_trim.len() >= 2
                    {
                        break;
                    }
                    continued = ends_with_continuation(cont_raw);
                    let piece = strip_trailing_continuation(cont_raw);
                    if !piece.is_empty() {
                        parts.push(piece.to_string());
                    }
                    i += 1;
                }
                return Some((parts.join(" "), true));
            }
            if ends_with_continuation(raw) {
                i += 1;
                while i < lines.len() {
                    let cont_raw = lines[i];
                    let cont_trim = cont_raw.trim();
                    if cont_trim.starts_with('[')
                        && cont_trim.ends_with(']')
                        && cont_trim.len() >= 2
                    {
                        break;
                    }
                    let cont = ends_with_continuation(cont_raw);
                    i += 1;
                    if !cont {
                        break;
                    }
                }
                continue;
            }
        }
        i += 1;
    }
    None
}

/// Lists all `(key, value)` entries inside `[section]`, folding backslash-continued lines.
pub fn list_section_entries(text: &str, section: &str) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    let mut current_section = "";
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let raw = lines[i];
        let trimmed = raw.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
            current_section = trimmed[1..trimmed.len() - 1].trim();
            i += 1;
            continue;
        }
        if current_section != section
            || trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with(';')
        {
            i += 1;
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim().to_string();
            if !ends_with_continuation(raw) {
                entries.push((key, v.trim().to_string()));
                i += 1;
                continue;
            }
            let mut parts: Vec<String> = Vec::new();
            let first = strip_trailing_continuation(v);
            if !first.is_empty() {
                parts.push(first.to_string());
            }
            let mut continued = true;
            i += 1;
            while continued && i < lines.len() {
                let cont_raw = lines[i];
                let cont_trim = cont_raw.trim();
                if cont_trim.starts_with('[') && cont_trim.ends_with(']') && cont_trim.len() >= 2 {
                    break;
                }
                continued = ends_with_continuation(cont_raw);
                let piece = strip_trailing_continuation(cont_raw);
                if !piece.is_empty() {
                    parts.push(piece.to_string());
                }
                i += 1;
            }
            entries.push((key, parts.join(" ")));
            continue;
        }
        i += 1;
    }

    entries
}

/// Updates `key = value` (or `key=value` when `spaced == false`) entries across multiple
/// `[section]` blocks while preserving existing comments, blank lines, ordering, and
/// cleanly replacing backslash-continued entries without leaving orphan lines behind.
///
/// Missing keys are inserted at the end of their section; missing sections are appended
/// cleanly at the end of the file.
pub fn update_sections(
    text: &str,
    updates: &BTreeMap<String, BTreeMap<String, String>>,
    spaced: bool,
) -> String {
    let sep = if spaced { " = " } else { "=" };
    let mut out: Vec<String> = Vec::new();
    let mut current_section = String::new();
    let mut seen_sections: BTreeSet<String> = BTreeSet::new();
    let mut seen_keys: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut skip_continuations = false;

    let flush_missing =
        |sec: &str, out: &mut Vec<String>, seen_keys: &mut BTreeMap<String, BTreeSet<String>>| {
            if let Some(kv_map) = updates.get(sec) {
                let seen = seen_keys.entry(sec.to_string()).or_default();
                // Insert before trailing blank lines of the section so formatting stays tidy.
                let mut trailing_blanks = 0usize;
                while out.last().is_some_and(|l| l.trim().is_empty()) {
                    out.pop();
                    trailing_blanks += 1;
                }
                for (k, v) in kv_map {
                    if !seen.contains(k) {
                        out.push(format!("{k}{sep}{v}"));
                        seen.insert(k.clone());
                    }
                }
                for _ in 0..trailing_blanks {
                    out.push(String::new());
                }
            }
        };

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
            skip_continuations = false;
            if !current_section.is_empty() {
                flush_missing(&current_section, &mut out, &mut seen_keys);
            }
            current_section = trimmed[1..trimmed.len() - 1].trim().to_string();
            seen_sections.insert(current_section.clone());
            out.push(line.to_string());
            continue;
        }

        if skip_continuations {
            if !ends_with_continuation(line) {
                skip_continuations = false;
            }
            continue;
        }

        if let Some(kv_map) = updates.get(&current_section) {
            if !trimmed.is_empty() && !trimmed.starts_with('#') && !trimmed.starts_with(';') {
                if let Some((raw_k, _)) = line.split_once('=') {
                    let key = raw_k.trim();
                    if let Some(new_val) = kv_map.get(key) {
                        out.push(format!("{key}{sep}{new_val}"));
                        seen_keys
                            .entry(current_section.clone())
                            .or_default()
                            .insert(key.to_string());
                        if ends_with_continuation(line) {
                            skip_continuations = true;
                        }
                        continue;
                    }
                }
            }
        }

        out.push(line.to_string());
    }

    if !current_section.is_empty() {
        flush_missing(&current_section, &mut out, &mut seen_keys);
    }

    // Append any sections that did not exist in the file at all.
    for (sec, kv_map) in updates {
        if !seen_sections.contains(sec) && !kv_map.is_empty() {
            if !out.is_empty() && !out.last().is_some_and(|l| l.trim().is_empty()) {
                out.push(String::new());
            }
            out.push(format!("[{sec}]"));
            for (k, v) in kv_map {
                out.push(format!("{k}{sep}{v}"));
            }
        }
    }

    let mut result = out.join("\n");
    if !result.ends_with('\n') {
        result.push('\n');
    }
    result
}

/// Removes `key` from `[section]` while preserving all other lines and formatting.
pub fn remove_key(text: &str, section: &str, key: &str) -> String {
    remove_keys_matching(text, section, |k| k == key)
}

/// Removes every key inside `[section]` for which `predicate(key)` returns `true`,
/// also consuming any backslash-continued lines belonging to removed keys.
pub fn remove_keys_matching<F>(text: &str, section: &str, predicate: F) -> String
where
    F: Fn(&str) -> bool,
{
    let mut out = Vec::new();
    let mut current_section = "";
    let mut skip_continuations = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
            skip_continuations = false;
            current_section = trimmed[1..trimmed.len() - 1].trim();
            out.push(line);
            continue;
        }
        if skip_continuations {
            if !ends_with_continuation(line) {
                skip_continuations = false;
            }
            continue;
        }
        if current_section == section
            && !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && !trimmed.starts_with(';')
        {
            if let Some((raw_k, _)) = line.split_once('=') {
                if predicate(raw_k.trim()) {
                    if ends_with_continuation(line) {
                        skip_continuations = true;
                    }
                    continue;
                }
            }
        }
        out.push(line);
    }
    let mut result = out.join("\n");
    if !result.ends_with('\n') {
        result.push('\n');
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_comments_and_inserts_missing_keys_and_sections() {
        let sample = "# Top comment\n[blur]\n# Blur comment\nmethod = kawase\nnoise_strength = 0.022\n\n[pixdecor]\nrounded_corner_radius = 10\n";
        let mut updates = BTreeMap::new();
        updates.insert(
            "blur".to_string(),
            BTreeMap::from([
                ("noise_strength".to_string(), "0.035".to_string()),
                ("vibrancy".to_string(), "0.30".to_string()),
            ]),
        );
        updates.insert(
            "window-rules".to_string(),
            BTreeMap::from([(
                "rule_media_opaque".to_string(),
                "on created if (app_id is \"mpv\") then set alpha 1.0".to_string(),
            )]),
        );

        let updated = update_sections(sample, &updates, true);
        assert!(updated.contains("# Top comment"));
        assert!(updated.contains("# Blur comment"));
        assert_eq!(
            get_key(&updated, "blur", "noise_strength").as_deref(),
            Some("0.035")
        );
        assert_eq!(
            get_key(&updated, "blur", "vibrancy").as_deref(),
            Some("0.30")
        );
        assert_eq!(
            get_key(&updated, "blur", "method").as_deref(),
            Some("kawase")
        );
        assert_eq!(
            get_key(&updated, "pixdecor", "rounded_corner_radius").as_deref(),
            Some("10")
        );
        assert!(updated.contains("[window-rules]"));
    }

    #[test]
    fn handles_multiline_backslash_continued_values_cleanly() {
        let sample = "\
[core]
plugins = \\
  alpha \\
  blur \\
  expo \\
  vswitch
vwidth = 2
vheight = 2
";
        let (val, is_multi) = get_key_with_multiline_flag(sample, "core", "plugins").unwrap();
        assert!(is_multi);
        assert_eq!(val, "alpha blur expo vswitch");
        assert_eq!(get_key(sample, "core", "vwidth").as_deref(), Some("2"));

        let updates = BTreeMap::from([(
            "core".to_string(),
            BTreeMap::from([(
                "plugins".to_string(),
                "\\\n  alpha \\\n  blur \\\n  expo \\\n  vswipe \\\n  vswitch".to_string(),
            )]),
        )]);
        let updated = update_sections(sample, &updates, true);
        let (val2, is_multi2) = get_key_with_multiline_flag(&updated, "core", "plugins").unwrap();
        assert!(is_multi2);
        assert_eq!(val2, "alpha blur expo vswipe vswitch");
        assert_eq!(get_key(&updated, "core", "vwidth").as_deref(), Some("2"));
        assert_eq!(get_key(&updated, "core", "vheight").as_deref(), Some("2"));
        // Must not duplicate any old continuation line
        assert_eq!(updated.matches("alpha").count(), 1);
    }

    #[test]
    fn lists_section_entries_and_removes_matching_keys() {
        let sample = "\
[workspace-names]
position = center
HDMI-A-2_workspace_1 = Main
HDMI-A-2_workspace_2 = Code
display_duration = 500
";
        let entries = list_section_entries(sample, "workspace-names");
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[1], ("HDMI-A-2_workspace_1".into(), "Main".into()));

        let cleaned =
            remove_keys_matching(sample, "workspace-names", |k| k.contains("_workspace_"));
        assert!(!cleaned.contains("_workspace_"));
        assert_eq!(
            get_key(&cleaned, "workspace-names", "position").as_deref(),
            Some("center")
        );
        assert_eq!(
            get_key(&cleaned, "workspace-names", "display_duration").as_deref(),
            Some("500")
        );
    }
}
