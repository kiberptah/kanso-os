//! Route only complete, configured tokens. Parsing a query never starts a
//! command, walks the home directory or contacts a translation service.
use crate::answers;
use crate::model::{ItemKind, LaunchAction, LauncherItem, LauncherSection};
use crate::sources::{find_files, LocalSources, Usage};
use kanso_search_config::{language_name, web_url, Language, WebEngine};
pub use kanso_search_config::{SearchConfig, FILE_NAME};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct SearchEngine {
    pub config: SearchConfig,
    pub sources: LocalSources,
    pub usage: Usage,
    pub windows: Vec<LauncherItem>,
}

#[derive(Default)]
pub struct Results {
    pub sections: Vec<LauncherSection>,
    pub hint: Option<String>,
    pub pending: Option<Lookup>,
    pub browser: Option<LauncherItem>,
    pub ordinary: bool,
}

pub enum Lookup {
    Files(String),
    Time(String),
    Path(PathBuf),
    Translate {
        endpoint: String,
        text: String,
        target: String,
    },
}

impl Results {
    fn hint(message: impl Into<String>) -> Self {
        Self {
            hint: Some(message.into()),
            ..Self::default()
        }
    }
    fn section(name: &str, items: Vec<LauncherItem>) -> Self {
        Self {
            sections: vec![LauncherSection {
                title: name.into(),
                icon_name: None,
                items,
            }],
            ..Self::default()
        }
    }
    fn pending(work: Lookup, msg: &str) -> Self {
        Self {
            pending: Some(work),
            ..Self::hint(msg)
        }
    }
    fn answer(value: Option<String>) -> Self {
        match value {
            Some(text) => Self::section(
                "Calculator",
                vec![copy(
                    ItemKind::CalculatorResult,
                    &text,
                    "Copy answer",
                    "accessories-calculator-symbolic",
                )],
            ),
            None => Self::hint("Enter an expression or conversion, such as 15% of 340."),
        }
    }
}

fn copy(kind: ItemKind, text: &str, subtitle: &str, icon: &str) -> LauncherItem {
    LauncherItem::result(
        subtitle,
        kind,
        text,
        subtitle,
        icon,
        LaunchAction::CopyText { text: text.into() },
    )
}
fn browser_item(title: &str, text: &str, url: &str) -> LauncherItem {
    let url = url.replace(
        "{query}",
        &utf8_percent_encode(text, NON_ALPHANUMERIC).to_string(),
    );
    LauncherItem::result(
        "browser",
        ItemKind::Web,
        title,
        text,
        "web-browser-symbolic",
        LaunchAction::OpenUrl { url },
    )
}

fn web(engine: &WebEngine, text: &str) -> Results {
    if text.is_empty() {
        return Results::hint(format!("Enter a search for {}.", engine.name));
    }
    Results::section(
        "Web",
        vec![browser_item(
            &format!("Search {}", engine.name),
            text,
            &engine.url,
        )],
    )
}

fn assistant(engine: &WebEngine, text: &str) -> Results {
    let name = &engine.name;
    if text.is_empty() {
        return Results::hint(format!("Enter a prompt for {name}."));
    }
    let title = format!("Ask {name}");
    let item = if engine.direct() {
        browser_item(&title, text, &engine.url)
    } else {
        LauncherItem::result(
            "assistant",
            ItemKind::Web,
            &title,
            "Enter replaces your clipboard with the prompt. Paste it with Ctrl+V in the browser.",
            "web-browser-symbolic",
            LaunchAction::CopyAndOpen {
                text: text.into(),
                url: engine.url.clone(),
            },
        )
    };
    Results::section("AI assistant", vec![item])
}

fn translate(cfg: &SearchConfig, language: &Language, text: &str) -> Results {
    let code = &language.code;
    let name = language_name(code).unwrap_or(code);
    if text.is_empty() {
        return Results::hint(format!("Enter text to translate into {name}."));
    }
    let url = cfg.translation_url.replace("{lang}", code);
    let browser = browser_item(&format!("Translate into {name}"), text, &url);
    if cfg.inline_url.is_empty() {
        Results::section("Translation", vec![browser])
    } else {
        Results {
            browser: Some(browser),
            ..Results::pending(
                Lookup::Translate {
                    endpoint: cfg.inline_url.clone(),
                    text: text.into(),
                    target: code.clone(),
                },
                "Translating…",
            )
        }
    }
}

fn matches(aliases: &[String], token: &str) -> bool {
    aliases.iter().any(|a| a.to_lowercase() == token)
}

impl SearchEngine {
    pub fn search(&self, apps: &[LauncherItem], home: &Path, raw: &str) -> Results {
        let cfg = &self.config;
        let q = raw.trim();
        if q.is_empty() {
            return Results::default();
        }
        if q.len() > 8192 || q.contains('\0') {
            return Results::hint("Shorten the search text.");
        }
        // A bare letter (especially “f”) still searches apps. A trailing
        // space explicitly enters its scope even when the payload is empty.
        let (key, tail) = raw
            .trim_start()
            .split_once(char::is_whitespace)
            .unwrap_or((q, ""));
        let key = key.to_lowercase();
        let text = tail.trim();
        if raw.trim_start().contains(char::is_whitespace) || key.starts_with('!') {
            if matches(&cfg.files, &key) {
                if text.is_empty() {
                    return Results::hint("Type part of a file or folder name.");
                }
                return Results::pending(Lookup::Files(text.into()), "Searching files…");
            }
            if matches(&cfg.translate, &key) {
                let (target, source) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
                let target = target.to_lowercase();
                if let Some(language) = cfg.languages.iter().find(|l| matches(&l.aliases, &target))
                {
                    return translate(cfg, language, source.trim());
                }
                let example = cfg
                    .languages
                    .iter()
                    .find(|l| l.code == "ja" && !l.aliases.is_empty())
                    .or_else(|| cfg.languages.iter().find(|l| !l.aliases.is_empty()));
                return match example {
                    Some(lang) => Results::hint(format!(
                        "Choose a target language and enter text. Try “{key} {} hello”.",
                        lang.aliases[0]
                    )),
                    None => Results::hint("Add a language alias in Launcher Search."),
                };
            }
            if let Some(lang) = cfg.languages.iter().find(|l| matches(&l.shortcuts, &key)) {
                return translate(cfg, lang, text);
            }
            if let Some(engine) = cfg.engines.iter().find(|e| matches(&e.aliases, &key)) {
                return web(engine, text);
            }
            if matches(&cfg.ai, &key) {
                return match cfg.selected_assistant() {
                    Some(provider) => assistant(provider, text),
                    None => {
                        Results::section("Settings", vec![crate::sources::configure_assistant()])
                    }
                };
            }
            if let Some(provider) = cfg.assistants.iter().find(|a| matches(&a.aliases, &key)) {
                return assistant(provider, text);
            }
            if matches(&cfg.calculator, &key) {
                return Results::answer(answers::calculate(text));
            }
            if matches(&cfg.time, &key) {
                // “time zone” and “time sync” are also Settings destinations.
                if !text.is_empty() && cfg.settings {
                    let sections: Vec<_> = self
                        .sources
                        .search(&[], q, cfg, &self.usage)
                        .into_iter()
                        .filter(|s| {
                            s.items.iter().any(|i| {
                                i.kind == ItemKind::Setting
                                    && i.keywords.iter().any(|k| k.eq_ignore_ascii_case(q))
                            })
                        })
                        .collect();
                    if !sections.is_empty() {
                        return Results {
                            sections,
                            ..Results::default()
                        };
                    }
                }
                return if text.is_empty() {
                    Results::hint("Type a city, such as Tokyo.")
                } else {
                    Results::pending(Lookup::Time(text.into()), "Looking up local time…")
                };
            }
            if matches(&cfg.command, &key) {
                let Some(argv) = shlex::split(text).filter(|args| {
                    args.first()
                        .is_some_and(|a| !a.is_empty() && !a.starts_with('-'))
                }) else {
                    return Results::hint(
                        "Enter a program and its arguments. Check the quotation marks.",
                    );
                };
                return Results::section(
                    "Command",
                    vec![LauncherItem::result(
                        "command",
                        ItemKind::Command,
                        "Run command",
                        text,
                        "utilities-terminal-symbolic",
                        LaunchAction::ExecCommand {
                            argv,
                            working_dir: Some(home.to_string_lossy().into_owned()),
                            display: Default::default(),
                        },
                    )],
                );
            }
        }
        self.implicit(apps, home, q)
    }

    fn implicit(&self, apps: &[LauncherItem], home: &Path, q: &str) -> Results {
        let cfg = &self.config;
        if matches(&cfg.calculator, "=") {
            if let Some(expr) = q.strip_prefix('=') {
                return Results::answer(answers::calculate(expr.trim()));
            }
        }
        if cfg.math {
            if let Some(answer) = answers::calculate(q) {
                return Results::answer(Some(answer));
            }
        }
        if cfg.colors {
            if let Some(values) = answers::color(q) {
                return Results::section(
                    "Color",
                    values
                        .into_iter()
                        .zip(["Copy hex", "Copy RGB", "Copy HSL"])
                        .map(|(value, label)| {
                            copy(ItemKind::Color, &value, label, "color-select-symbolic")
                        })
                        .collect(),
                );
            }
        }
        if cfg.urls && web_url(q) {
            return Results::section(
                "Web",
                vec![LauncherItem::result(
                    "browser",
                    ItemKind::Web,
                    "Open in browser",
                    q,
                    "web-browser-symbolic",
                    LaunchAction::OpenUrl { url: q.to_owned() },
                )],
            );
        }
        if cfg.paths && (q == "~" || q.starts_with("~/") || q.starts_with('/')) {
            let path = if q == "~" {
                home.to_path_buf()
            } else if let Some(rel) = q.strip_prefix("~/") {
                home.join(rel.trim_start_matches('/'))
            } else {
                PathBuf::from(q)
            };
            return Results::pending(Lookup::Path(path), "Checking path…");
        }
        if q.starts_with('!') {
            let key = q.to_lowercase();
            let examples = cfg
                .engines
                .iter()
                .chain(&cfg.assistants)
                .filter_map(|e| {
                    e.aliases
                        .iter()
                        .find(|a| a.to_lowercase().starts_with(&key))
                        .map(|a| format!("{a}  {}", e.name))
                })
                .take(6)
                .collect::<Vec<_>>();
            return Results::hint(if examples.is_empty() {
                "Configure shortcuts in Launcher Search.".into()
            } else {
                examples.join("\n")
            });
        }
        self.local(apps, q)
    }

    fn local(&self, apps: &[LauncherItem], q: &str) -> Results {
        let cfg = &self.config;
        let mut sections = self.sources.search(apps, q, cfg, &self.usage);
        if cfg.windows && q.chars().count() >= 3 {
            let terms = q.to_lowercase();
            let items: Vec<_> = self
                .windows
                .iter()
                .filter(|w| {
                    let title = w.title.to_lowercase();
                    // A browser's title often ends in its name. Suppress
                    // repeated app-name hits when the app already leads.
                    if sections
                        .first()
                        .and_then(|s| s.items.first())
                        .is_some_and(|app| {
                            app.kind == ItemKind::Application
                                && app.title.to_lowercase().starts_with(&terms)
                                && title.ends_with(&app.title.to_lowercase())
                                && !title.starts_with(&terms)
                        })
                    {
                        return false;
                    }
                    terms.split_whitespace().all(|t| {
                        title
                            .split(|c: char| !c.is_alphanumeric())
                            .any(|part| part.starts_with(t))
                    })
                })
                .take(3)
                .cloned()
                .collect();
            if !items.is_empty() {
                sections.push(LauncherSection {
                    title: "Open windows".into(),
                    icon_name: None,
                    items,
                });
            }
        }
        if sections.is_empty() && cfg.web_fallback {
            if let Some(engine) = cfg.engines.iter().find(|e| !e.aliases.is_empty()) {
                return web(engine, q);
            }
        }
        Results {
            sections,
            ordinary: true,
            ..Results::default()
        }
    }
}

impl Lookup {
    /// Called off the GTK thread. Inline HTTP is separately opt-in, even
    /// when a saved profile is used by a headless command.
    pub fn complete(self, home: &Path, cancel: impl Fn() -> bool, inline: bool) -> Results {
        match self {
            Self::Files(query) => {
                let files = find_files(home, &query, cancel);
                if files.is_empty() {
                    Results::hint("No matching files in your home folder.")
                } else {
                    Results::section("Files", files)
                }
            }
            Self::Time(city) => match answers::city_time(&city) {
                Some(value) => Results::section(
                    "World clock",
                    vec![copy(
                        ItemKind::Time,
                        &value,
                        "Copy time",
                        "preferences-system-time-symbolic",
                    )],
                ),
                None => Results::hint("No time zone found for that city."),
            },
            Self::Path(path) => {
                let Ok(meta) = path.metadata() else {
                    return Results::hint("This path is unavailable.");
                };
                let dir = meta.is_dir();
                let title = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned();
                let subtitle = path.to_string_lossy().into_owned();
                Results::section(
                    "Path",
                    vec![LauncherItem::result(
                        "path",
                        if dir { ItemKind::Place } else { ItemKind::File },
                        title,
                        subtitle,
                        if dir { "folder" } else { "text-x-generic" },
                        LaunchAction::OpenPath { path },
                    )],
                )
            }
            Self::Translate {
                endpoint,
                text,
                target,
            } => {
                if inline && !cancel() {
                    if let Some(answer) = inline_translation(&endpoint, &target, &text) {
                        return Results::section(
                            "Translation",
                            vec![copy(
                                ItemKind::Translation,
                                &answer,
                                "Copy translation",
                                "preferences-desktop-locale-symbolic",
                            )],
                        );
                    }
                }
                Results::hint("Inline translation unavailable. Open in the browser to continue.")
            }
        }
    }
}

// Send only to the explicitly configured endpoint. Ignore user curl config,
// prohibit redirects, bound the response and keep query text out of argv.
fn inline_translation(endpoint: &str, target: &str, text: &str) -> Option<String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("/usr/bin/curl")
        .args([
            "-q",
            "--silent",
            "--fail",
            "--max-time",
            "5",
            "--max-filesize",
            "65536",
            "--globoff",
            "--noproxy",
            "localhost,127.0.0.1,::1",
            "--proto",
            "=http,https",
            "--json",
            "@-",
            "--",
            endpoint,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let body = serde_json::json!({"source":"auto","target":target,"q":text,"format":"text"});
    let sent = child.stdin.take()?.write_all(body.to_string().as_bytes());
    let output = child.wait_with_output().ok()?;
    sent.ok()?;
    if !output.status.success() {
        return None;
    }
    let value = serde_json::from_slice::<serde_json::Value>(&output.stdout).ok()?;
    let answer = value["translatedText"].as_str()?.trim();
    (!answer.is_empty() && !answer.contains('\0') && answer.len() <= 16384)
        .then(|| answer.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn get(engine: &SearchEngine, q: &str) -> Results {
        engine.search(&[], Path::new("/home/example"), q)
    }
    fn first(engine: &SearchEngine, q: &str) -> LaunchAction {
        get(engine, q).sections.remove(0).items.remove(0).action
    }
    #[test]
    fn window_groups_are_limited_and_optional() {
        let mut e = SearchEngine {
            windows: (0..6)
                .map(|id| {
                    LauncherItem::result(
                        format!("window:{id}"),
                        ItemKind::Window,
                        format!("Moonstone {id}"),
                        "Editor",
                        "",
                        LaunchAction::FocusWindow { id },
                    )
                })
                .collect(),
            ..Default::default()
        };
        assert!(get(&e, "mo")
            .sections
            .iter()
            .all(|s| s.title != "Open windows"));
        let group = &get(&e, "moon").sections[0];
        assert_eq!(group.title, "Open windows");
        assert_eq!(group.items.len(), 3);
        e.config.windows = false;
        assert!(get(&e, "moon").sections.is_empty());
    }

    #[test]
    fn routes_only_complete_custom_tokens() {
        let mut e = SearchEngine::default();
        assert!(get(&e, "f").ordinary);
        assert!(matches!(get(&e, "f data").pending, Some(Lookup::Files(_))));
        e.config.files = vec!["find".into(), "искать".into()];
        e.config.translate = vec!["tx".into()];
        e.config
            .languages
            .iter_mut()
            .find(|l| l.code == "ja")
            .unwrap()
            .shortcuts = vec!["j".into(), "!jp".into()];
        e.config.validate().unwrap();
        for q in ["f data", "file", "finders", "tr ja hi", "firefox"] {
            assert!(get(&e, q).ordinary)
        }
        for q in ["find data", "ИСКАТЬ data"] {
            assert!(matches!(get(&e, q).pending, Some(Lookup::Files(_))))
        }
        let expected = first(&e, "tx ja yes");
        for q in [
            "tx JP yes",
            "tx Japanese yes",
            "tx JPN yes",
            "tx 日本語 yes",
            "tx ja-JP yes",
            "j yes",
            "!jp yes",
        ] {
            assert_eq!(first(&e, q), expected)
        }
        assert!(get(&e, "tx invalid hi").sections.is_empty());
    }
    #[test]
    fn safe_payloads_and_disabled_sources() {
        let mut e = SearchEngine::default();
        assert_eq!(
            first(&e, "!g 猫 &?+"),
            LaunchAction::OpenUrl {
                url: "https://www.google.com/search?q=%E7%8C%AB%20%26%3F%2B".into()
            }
        );
        assert!(
            matches!(first(&e,"!YT a b"),LaunchAction::OpenUrl{url} if url.contains("youtube.com/results?search_query=a%20b"))
        );
        assert!(
            matches!(first(&e,"> echo 'one two' ; something"),LaunchAction::ExecCommand{argv,..} if argv==["echo","one two",";","something"])
        );
        assert_eq!(
            first(&e, "128 * 1024"),
            LaunchAction::CopyText {
                text: "131072".into()
            }
        );
        e.config.math = false;
        assert!(get(&e, "123+1").ordinary);
        assert_eq!(
            first(&e, "=123+1"),
            LaunchAction::CopyText { text: "124".into() }
        );
        e.config.calculator.clear();
        assert!(get(&e, "=123+1").ordinary);
        e.config.inline_url = "http://localhost/translate".into();
        assert!(matches!(
            get(&e, "tr ja yes").pending,
            Some(Lookup::Translate { .. })
        ));
        assert!(get(&e, "tr ja").pending.is_none());
        assert!(get(&e, "ordinary").pending.is_none());
    }
}
