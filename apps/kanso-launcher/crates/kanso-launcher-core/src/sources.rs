//! Local search is a pure query over the current application and place snapshots.
//! The only directory traversal is the explicit, cancellable file search.

mod catalog;
mod files;
mod usage;

use crate::model::{ItemKind, LauncherItem, LauncherSection};
use crate::paths::KansoLauncherPaths;
use crate::search::ranked_apps;
use kanso_search_config::SearchConfig;
use std::cmp::Reverse;
use std::sync::LazyLock;

pub use files::{find_files, local_path};
pub use usage::Usage;

#[derive(Default, Clone, Debug)]
pub struct LocalSources {
    places: Vec<LauncherItem>,
    recent: Vec<LauncherItem>,
}

static SETTINGS: LazyLock<Vec<LauncherItem>> = LazyLock::new(catalog::settings);
static ACTIONS: LazyLock<Vec<LauncherItem>> = LazyLock::new(catalog::actions);
const TITLE_PREFIX: i32 = 800;

pub(crate) fn configure_assistant() -> LauncherItem {
    let mut item = SETTINGS
        .iter()
        .find(|item| item.id == "settings:launcher#ai")
        .expect("AI assistants settings destination")
        .clone();
    item.title = "Choose an AI assistant".into();
    item.subtitle = Some("No default selected. Open Launcher Search to choose one.".into());
    item
}

impl LocalSources {
    /// Build off the UI thread. Disabled sources do not read user metadata.
    pub fn load(paths: &KansoLauncherPaths, cfg: &SearchConfig) -> Self {
        let mut result = Self::default();
        if cfg.places {
            result.places = files::places(paths);
        }
        if cfg.recent {
            result.recent = files::recent(paths);
        }
        result
    }

    pub fn search(
        &self,
        apps: &[LauncherItem],
        query: &str,
        cfg: &SearchConfig,
        usage: &Usage,
    ) -> Vec<LauncherSection> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return vec![];
        }
        let time = usage::now();
        let mut matches = ranked_apps(apps, &query, |id| {
            if cfg.history {
                usage.score(id, time)
            } else {
                0.0
            }
        });
        // Keep a clear app match free of incidental hits in descriptions and IDs.
        let app_prefix = matches
            .first()
            .is_some_and(|(_, app)| app.title.to_lowercase().starts_with(&query));
        if app_prefix {
            matches.retain(|(score, _)| *score >= 320);
        }
        let mut groups = Vec::new();
        let mut add = |title: &str, mut ranked: Vec<(i32, &LauncherItem)>, limit: usize| {
            if ranked.is_empty() {
                return;
            }
            // Preserve app usage order and XBEL recency for equally good matches.
            ranked.sort_by_key(|(score, _)| Reverse(*score));
            let score = ranked[0].0;
            let items = ranked
                .into_iter()
                .take(limit)
                .map(|(_, item)| item.clone())
                .collect();
            groups.push((
                score,
                LauncherSection {
                    title: title.into(),
                    icon_name: None,
                    items,
                },
            ));
        };
        add("Apps", matches, 5);
        let len = query.chars().count();
        if len >= 2 {
            let terms: Vec<_> = query.split_whitespace().collect();
            let rank = |item| {
                let score = local_score(item, &query, &terms)?;
                (!app_prefix || score >= TITLE_PREFIX).then_some((score, item))
            };
            if cfg.settings {
                add("Settings", SETTINGS.iter().filter_map(rank).collect(), 3);
            }
            if len >= 3 && (cfg.places || cfg.recent) {
                let places = self.places.iter().filter(|_| cfg.places);
                let recent = self.recent.iter().filter(|_| cfg.recent);
                add(
                    "Places & recent",
                    places.chain(recent).filter_map(rank).collect(),
                    3,
                );
            }
            if cfg.actions {
                add("Actions", ACTIONS.iter().filter_map(rank).collect(), 2);
            }
        }
        // A precise setting or filename should beat a weak fuzzy application hit.
        groups.sort_by_key(|(score, _)| Reverse(*score));
        groups.into_iter().map(|(_, section)| section).collect()
    }
}

/// Match names and curated phrases only. Never search paths, Power verbs or
/// generic subtitles such as "Settings" as if they were part of a title.
fn local_score(item: &LauncherItem, query: &str, terms: &[&str]) -> Option<i32> {
    let title = item.title.to_lowercase();
    if title == query {
        return Some(980);
    }
    if item.keywords.iter().any(|k| k == query) {
        return Some(910);
    }
    if item.kind == ItemKind::PowerAction {
        return None;
    }
    if title.starts_with(query) {
        return Some(TITLE_PREFIX);
    }
    if item.keywords.iter().any(|k| k.starts_with(query)) {
        return Some(700);
    }
    let word_starts = |text: &str| {
        terms.iter().all(|term| {
            text.split(|c: char| !c.is_alphanumeric())
                .any(|word| word.starts_with(term))
        })
    };
    if word_starts(&title) {
        return Some(640);
    }
    item.keywords
        .iter()
        .any(|alias| word_starts(alias))
        .then_some(560)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LaunchAction;

    fn app(name: &str) -> LauncherItem {
        LauncherItem::result(
            format!("{name}.desktop"),
            ItemKind::Application,
            name,
            "volume",
            "app",
            LaunchAction::CopyText {
                text: String::new(),
            },
        )
    }

    #[test]
    fn usage_only_breaks_ties_and_can_be_disabled() {
        let apps: Vec<_> = ["Fire", "Fire A", "Fire B", "Fire C", "Fire D", "Fire E"]
            .into_iter()
            .map(app)
            .collect();
        let home = tempfile::tempdir().unwrap();
        let mut usage = Usage::default();
        usage.record(
            &KansoLauncherPaths::new(Some(home.path().to_owned())),
            "Fire E.desktop",
        );
        let sources = LocalSources::default();
        let mut cfg = SearchConfig::default();
        let results = sources.search(&apps, "fi", &cfg, &usage);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].items.len(), 5);
        assert_eq!(results[0].items[0].title, "Fire E");
        assert_eq!(
            sources.search(&apps, "fire", &cfg, &usage)[0].items[0].title,
            "Fire"
        );
        cfg.history = false;
        assert_eq!(
            sources.search(&apps, "fi", &cfg, &usage)[0].items[0].title,
            "Fire"
        );
    }

    #[test]
    fn settings_outrank_incidental_app_matches_and_require_real_words() {
        let sources = LocalSources::default();
        let mut cfg = SearchConfig::default();
        let usage = Usage::default();
        for (text, page) in [
            ("refresh rate", "displays#display"),
            ("Hz", "displays#display"),
            ("mouse accel", "input#mouse"),
            ("dark mode", "appearance#theme"),
            ("blur", "appearance#acrylic"),
            ("language", "language#display"),
            ("volume", "sound#output"),
            ("mic", "sound#input"),
            ("launcher shortcuts", "launcher#shortcuts"),
            ("keyboard layout", "language#keyboard"),
        ] {
            let results = sources.search(&[app("Player")], text, &cfg, &usage);
            let LaunchAction::ExecCommand { argv, .. } = &results[0].items[0].action else {
                panic!("{text}")
            };
            assert_eq!(argv, &["kanso-settings", "--page", page], "{text}");
        }
        assert!(sources.search(&[], "m", &cfg, &usage).is_empty());
        assert!(sources.search(&[], "mcrphn", &cfg, &usage).is_empty());
        cfg.settings = false;
        assert!(sources.search(&[], "volume", &cfg, &usage).is_empty());
    }

    #[test]
    fn power_requires_exact_match_and_respects_actions_toggle() {
        let sources = LocalSources::default();
        let mut cfg = SearchConfig::default();
        let usage = Usage::default();
        assert!(sources.search(&[], "shut", &cfg, &usage).is_empty());
        let hits = sources.search(&[], "SHUT DOWN", &cfg, &usage);
        assert_eq!(
            hits[0].items[0].action,
            LaunchAction::SessionPower {
                verb: "shutdown".into()
            }
        );
        cfg.actions = false;
        assert!(sources.search(&[], "shutdown", &cfg, &usage).is_empty());
    }
}
