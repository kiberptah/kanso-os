use std::collections::{BTreeMap, BTreeSet};

/// Reads `key` inside `[section]` from INI text, trimming whitespace around `=`.
/// Supports multiline backslash-continued values minimally (returns raw single-line value).
pub fn get_key(text: &str, section: &str, key: &str) -> Option<String> {
    let mut current_section = "";
    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
            current_section = trimmed[1..trimmed.len() - 1].trim();
            continue;
        }
        if current_section != section
            || trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with(';')
        {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == key {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// Updates `key = value` (or `key=value` when `spaced == false`) entries across multiple
/// `[section]` blocks while preserving existing comments, blank lines, and ordering.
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
            if !current_section.is_empty() {
                flush_missing(&current_section, &mut out, &mut seen_keys);
            }
            current_section = trimmed[1..trimmed.len() - 1].trim().to_string();
            seen_sections.insert(current_section.clone());
            out.push(line.to_string());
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
    let mut out = Vec::new();
    let mut current_section = "";
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
            current_section = trimmed[1..trimmed.len() - 1].trim();
            out.push(line);
            continue;
        }
        if current_section == section
            && !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && !trimmed.starts_with(';')
        {
            if let Some((raw_k, _)) = line.split_once('=') {
                if raw_k.trim() == key {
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
}
