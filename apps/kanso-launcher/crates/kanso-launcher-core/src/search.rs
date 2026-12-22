use crate::model::LauncherItem;

/// Ranks and filters launcher items against a user query.
/// Matches against title, keywords, desktop ID, and subtitle with multi-term support
/// plus fuzzy ordered-character fallback on titles.
pub fn search_items(items: &[LauncherItem], raw_query: &str) -> Vec<LauncherItem> {
    let trimmed = raw_query.trim();
    if trimmed.is_empty() {
        return items.to_vec();
    }

    ranked_apps(items, &trimmed.to_lowercase(), |_| 0.0)
        .into_iter()
        .map(|(_, item)| item.clone())
        .collect()
}

/// Usage only breaks ties so a popular app cannot displace a better title match.
pub(crate) fn ranked_apps<'a>(
    items: &'a [LauncherItem],
    query: &str,
    usage: impl Fn(&str) -> f64,
) -> Vec<(i32, &'a LauncherItem)> {
    let terms: Vec<_> = query.split_whitespace().collect();
    let mut scored: Vec<_> = items
        .iter()
        .filter_map(|item| {
            score_item(item, query, &terms).map(|score| (score, usage(&item.id), item))
        })
        .collect();

    scored.sort_by(|(sa, ua, a), (sb, ub, b)| {
        sb.cmp(sa)
            .then_with(|| ub.total_cmp(ua))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });

    scored
        .into_iter()
        .map(|(score, _, item)| (score, item))
        .collect()
}

fn score_item(item: &LauncherItem, full_query: &str, terms: &[&str]) -> Option<i32> {
    let title = item.title.to_lowercase();
    let subtitle = item.subtitle.as_deref().unwrap_or("").to_lowercase();
    let id = item
        .id
        .strip_suffix(".desktop")
        .unwrap_or(&item.id)
        .to_lowercase();
    let keywords: Vec<String> = item.keywords.iter().map(|k| k.to_lowercase()).collect();

    // Full-query exact / prefix bonuses
    let mut bonus = 0;
    if title == full_query {
        bonus += 1000;
    } else if title.starts_with(full_query) {
        bonus += 700;
    } else if has_word_prefix(&title, full_query) {
        bonus += 550;
    }

    // Every whitespace-separated term must match at least one searchable field.
    let mut total = bonus;
    for &term in terms {
        let term_score = score_term(term, &title, &subtitle, &id, &keywords)?;
        total += term_score;
    }

    Some(total)
}

fn score_term(
    term: &str,
    title: &str,
    subtitle: &str,
    id: &str,
    keywords: &[String],
) -> Option<i32> {
    if title == term {
        return Some(500);
    }
    if title.starts_with(term) {
        return Some(400);
    }
    if has_word_prefix(title, term) {
        return Some(320);
    }
    if let Some(pos) = title.find(term) {
        return Some(260 - (pos.min(80) as i32));
    }
    if keywords.iter().any(|k| k == term) {
        return Some(220);
    }
    if keywords.iter().any(|k| k.starts_with(term)) {
        return Some(190);
    }
    if keywords.iter().any(|k| k.contains(term)) {
        return Some(165);
    }
    if id.contains(term) {
        return Some(150);
    }
    if subtitle.contains(term) {
        return Some(120);
    }
    fuzzy_subsequence_score(title, term)
}

fn has_word_prefix(haystack: &str, needle: &str) -> bool {
    haystack
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| !word.is_empty() && word.starts_with(needle))
}

fn fuzzy_subsequence_score(haystack: &str, needle: &str) -> Option<i32> {
    let mut needle_chars = needle.chars();
    let first_nc = needle_chars.next()?;
    let rest_needle: Vec<char> = needle_chars.collect();
    if rest_needle.is_empty() {
        return None;
    }

    // Require the first character to start at a word boundary (start of title or after
    // whitespace/punctuation) so abbreviations like "ffx" or "kset" match cleanly
    // without noisy mid-word false positives.
    let hay: Vec<(usize, char)> = haystack.char_indices().collect();
    let mut start_i = None;
    for (i, &(_, ch)) in hay.iter().enumerate() {
        let is_boundary = i == 0 || !hay[i - 1].1.is_alphanumeric();
        if is_boundary && ch == first_nc {
            start_i = Some(i);
            break;
        }
    }
    let start_i = start_i?;

    let first_byte = hay[start_i].0;
    let mut prev_i = start_i;
    let mut consecutive = 0i32;

    for nc in rest_needle {
        let mut found_i = None;
        for (i, &(_, ch)) in hay.iter().enumerate().skip(prev_i + 1) {
            if ch == nc {
                found_i = Some(i);
                break;
            }
        }
        let next_i = found_i?;
        if next_i == prev_i + 1 {
            consecutive += 1;
        }
        prev_i = next_i;
    }

    let last_byte = hay[prev_i].0 + hay[prev_i].1.len_utf8();
    let span = last_byte.saturating_sub(first_byte);
    let compactness = (40 - (span as i32 - needle.len() as i32).clamp(0, 40)).max(0);
    Some(60 + consecutive * 10 + compactness)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ItemKind, LaunchAction};

    fn make_item(id: &str, title: &str, subtitle: Option<&str>, keywords: &[&str]) -> LauncherItem {
        LauncherItem {
            id: id.to_string(),
            kind: ItemKind::Application,
            title: title.to_string(),
            subtitle: subtitle.map(str::to_string),
            icon: None,
            categories: Vec::new(),
            keywords: keywords.iter().map(|s| s.to_string()).collect(),
            desktop_path: None,
            appimage_id: None,
            flatpak_id: None,
            added_epoch_secs: 0,
            modified_epoch_secs: 0,
            action: LaunchAction::ExecCommand {
                argv: vec!["true".to_string()],
                working_dir: None,
                display: Default::default(),
            },
        }
    }

    #[test]
    fn ranks_title_prefix_above_keyword_and_subtitle_matches() {
        let items = vec![
            make_item(
                "org.example.net.desktop",
                "Advanced Network Configuration",
                Some("Manage network settings"),
                &["wifi", "vpn"],
            ),
            make_item(
                "firefox.desktop",
                "Firefox",
                Some("Fast and private web browser"),
                &["internet", "www", "web"],
            ),
            make_item(
                "foot.desktop",
                "Foot",
                Some("A wayland native terminal emulator"),
                &["shell", "console"],
            ),
            make_item(
                "kanso-settings.desktop",
                "Kanso Settings",
                Some("Configure Kanso OS appearance and fonts"),
                &["preferences", "theme"],
            ),
        ];

        let fire = search_items(&items, "fire");
        assert_eq!(fire.len(), 1);
        assert_eq!(fire[0].title, "Firefox");

        // Keyword match
        let shell = search_items(&items, "shell");
        assert_eq!(shell.len(), 1);
        assert_eq!(shell[0].title, "Foot");

        // Multi-term match
        let net_cfg = search_items(&items, "net conf");
        assert_eq!(net_cfg.len(), 1);
        assert_eq!(net_cfg[0].title, "Advanced Network Configuration");

        // Fuzzy subsequence match on title
        let ffx = search_items(&items, "ffx");
        assert_eq!(ffx.len(), 1);
        assert_eq!(ffx[0].title, "Firefox");

        // Empty query returns all items
        assert_eq!(search_items(&items, "   ").len(), 4);
    }
}
