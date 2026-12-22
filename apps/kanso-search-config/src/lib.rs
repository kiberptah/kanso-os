//! Shared by the headless launcher and the Settings editor.
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs, io::ErrorKind, path::Path};
use url::Url;

pub const FILE_NAME: &str = "launcher-search.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearchConfig {
    pub settings: bool,
    pub windows: bool,
    pub actions: bool,
    pub places: bool,
    pub recent: bool,
    pub history: bool,
    pub math: bool,
    pub colors: bool,
    pub paths: bool,
    pub urls: bool,
    pub web_fallback: bool,
    pub files: Vec<String>,
    pub translate: Vec<String>,
    pub command: Vec<String>,
    pub time: Vec<String>,
    pub calculator: Vec<String>,
    pub ai: Vec<String>,
    /// Explicit provider shortcut, independent of the order in the picker.
    pub default_assistant: Option<String>,
    pub assistants: Vec<WebEngine>,
    pub engines: Vec<WebEngine>,
    pub languages: Vec<Language>,
    pub translation_url: String,
    pub inline_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebEngine {
    pub name: String,
    pub aliases: Vec<String>,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Language {
    pub code: String,
    pub aliases: Vec<String>,
    #[serde(default)]
    pub shortcuts: Vec<String>,
}

// ISO 639-1, 639-2/T, English name, then optional aliases (including
// bibliographic codes). Snapshot of iso-codes 639-2 plus common variants.
// A region alone is never automatically interpreted as a language.
const LANGUAGES: &str = include_str!("languages.txt");
pub fn language_name(code: &str) -> Option<&'static str> {
    // The Settings picker looks up every title on each filter change.
    static NAMES: std::sync::LazyLock<HashMap<String, &'static str>> =
        std::sync::LazyLock::new(|| {
            LANGUAGES
                .lines()
                .filter_map(|line| {
                    let mut fields = line.split_whitespace();
                    let tag = fields.next()?;
                    let name = fields.nth(usize::from(tag.len() == 2))?;
                    Some((tag.to_ascii_lowercase(), name))
                })
                .collect()
        });
    NAMES.get(&code.to_ascii_lowercase()).copied()
}

pub fn default_languages() -> Vec<Language> {
    LANGUAGES
        .lines()
        .map(|line| {
            let mut seen = std::collections::HashSet::new();
            let aliases: Vec<_> = line
                .split_whitespace()
                .filter(|a| seen.insert(a.to_lowercase()))
                .map(String::from)
                .collect();
            Language {
                code: aliases[0].clone(),
                aliases,
                shortcuts: vec![],
            }
        })
        .collect()
}

impl WebEngine {
    pub fn direct(&self) -> bool {
        self.url.contains("{query}")
    }
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            settings: true,
            windows: true,
            actions: true,
            places: true,
            recent: true,
            history: true,
            math: true,
            colors: true,
            paths: true,
            urls: true,
            web_fallback: false,
            files: vec!["f".into()],
            translate: vec!["tr".into(), "translate".into()],
            command: vec![">".into()],
            time: vec!["time".into()],
            calculator: vec!["=".into()],
            ai: vec!["!ai".into()],
            default_assistant: None,
            assistants: [
                ("ChatGPT", "!chatgpt !gpt", "https://chatgpt.com/?q={query}"),
                ("Grok", "!grok", "https://grok.com/?q={query}"),
                ("Gemini", "!gemini !gem", "https://gemini.google.com/app"),
                ("Claude", "!claude", "https://claude.ai/new?q={query}"),
                ("Kimi", "!kimi", "https://www.kimi.com/"),
                ("Qwen", "!qwen !quan", "https://chat.qwen.ai/"),
                ("DeepSeek", "!deepseek !ds", "https://chat.deepseek.com/"),
                (
                    "Perplexity",
                    "!perplexity !p",
                    "https://www.perplexity.ai/search?q={query}",
                ),
            ]
            .into_iter()
            .map(|(name, aliases, url)| WebEngine {
                name: name.into(),
                aliases: aliases.split_whitespace().map(String::from).collect(),
                url: url.into(),
            })
            .collect(),
            engines: [
                ("Google", "!g", "https://www.google.com/search?q={query}"),
                (
                    "YouTube",
                    "!yt",
                    "https://www.youtube.com/results?search_query={query}",
                ),
                (
                    "Wikipedia",
                    "!w",
                    "https://en.wikipedia.org/wiki/Special:Search?search={query}",
                ),
                (
                    "ArchWiki",
                    "!arch",
                    "https://wiki.archlinux.org/index.php?search={query}",
                ),
                ("GitHub", "!gh", "https://github.com/search?q={query}"),
            ]
            .into_iter()
            .map(|(name, alias, url)| WebEngine {
                name: name.into(),
                aliases: vec![alias.into()],
                url: url.into(),
            })
            .collect(),
            languages: default_languages(),
            translation_url:
                "https://translate.google.com/?sl=auto&tl={lang}&text={query}&op=translate".into(),
            inline_url: String::new(),
        }
    }
}

impl SearchConfig {
    pub fn selected_assistant(&self) -> Option<&WebEngine> {
        let key = self.default_assistant.as_ref()?;
        self.assistants.iter().find(|a| a.aliases.contains(key))
    }

    pub fn set_assistant(&mut self, index: usize, replacement: Option<WebEngine>) {
        let selected = self
            .default_assistant
            .as_ref()
            .is_some_and(|key| self.assistants[index].aliases.contains(key));
        if selected {
            self.default_assistant = replacement
                .as_ref()
                .and_then(|a| a.aliases.first().cloned());
        }
        if let Some(provider) = replacement {
            self.assistants[index] = provider;
        } else {
            self.assistants.remove(index);
        }
    }

    pub fn load(dir: &Path) -> Result<Self, String> {
        let bytes = match fs::read(dir.join(FILE_NAME)) {
            Ok(data) => data,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("Cannot read search preferences. {e}")),
        };
        let data: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|e| format!("Invalid search preferences. {e}"))?;
        let legacy = data.get("assistants").is_none() && data.get("ai").is_none();
        let mut config: Self =
            serde_json::from_value(data).map_err(|e| format!("Invalid search preferences. {e}"))?;
        if legacy {
            // Existing user-defined shortcuts always win over new built-ins.
            let used: std::collections::HashSet<_> = config.triggers()?.into_keys().collect();
            let free = |alias: &String| !used.contains(&alias.to_lowercase());
            config.ai.retain(free);
            for assistant in &mut config.assistants {
                assistant.aliases.retain(free);
            }
        }
        config.validate()?;
        Ok(config)
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        self.validate()?;
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(&mut file, self).map_err(|e| e.to_string())?;
        file.persist(dir.join(FILE_NAME))
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn triggers(&self) -> Result<HashMap<String, &str>, String> {
        let mut triggers = HashMap::new();
        for (name, aliases) in [
            ("File search", &self.files),
            ("Translate", &self.translate),
            ("Command", &self.command),
            ("Time", &self.time),
            ("Calculator", &self.calculator),
        ] {
            register(&mut triggers, name, aliases)?;
        }
        for engine in &self.engines {
            if engine.name.trim().is_empty() {
                return Err("Give each search engine a name.".into());
            }
            register(&mut triggers, &engine.name, &engine.aliases)?;
            validate_template(&engine.url, false).map_err(|e| format!("{} — {e}", engine.name))?;
        }
        let mut targets = HashMap::new();
        let mut codes = std::collections::HashSet::new();
        for language in &self.languages {
            if !valid_tag(&language.code) || !codes.insert(language.code.to_lowercase()) {
                return Err(format!(
                    "Use a unique language tag such as ja or pt-BR. Check “{}”.",
                    language.code
                ));
            }
            register(&mut targets, &language.code, &language.aliases)?;
            register(&mut triggers, &language.code, &language.shortcuts)?;
        }
        Ok(triggers)
    }

    pub fn validate(&self) -> Result<(), String> {
        let mut triggers = self.triggers()?;
        register(&mut triggers, "Default assistant", &self.ai)?;
        for assistant in &self.assistants {
            if assistant.name.trim().is_empty() {
                return Err("Give each assistant a name.".into());
            }
            register(&mut triggers, &assistant.name, &assistant.aliases)?;
            let url = &assistant.url;
            let Some(parsed) = parse_url(url) else {
                return Err("Enter a valid assistant address without credentials.".into());
            };
            let local = matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
            let authority = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://").filter(|_| local))
                .and_then(|s| s.split(['/', '?', '#']).next());
            if authority.is_none_or(|a| a.is_empty() || a.contains(['{', '}']))
                || url.replacen("{query}", "", 1).contains(['{', '}'])
            {
                return Err(
                    "Use HTTPS or local HTTP with a fixed host and at most one {query}.".into(),
                );
            }
        }
        validate_template(&self.translation_url, true)?;
        if !self.inline_url.is_empty() {
            let valid = parse_url(&self.inline_url).is_some_and(|u| {
                u.scheme() == "https"
                    || matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
            });
            if !valid {
                return Err("Use HTTPS for inline translation, or HTTP on localhost.".into());
            }
        }
        Ok(())
    }
}

fn register<'a>(
    names: &mut HashMap<String, &'a str>,
    name: &'a str,
    aliases: &[String],
) -> Result<(), String> {
    for alias in aliases {
        if alias.is_empty()
            || alias.contains(|c: char| c.is_whitespace() || c.is_control() || c == ',')
        {
            return Err(format!("Use one word or symbol per shortcut for {name}."));
        }
        if let Some(other) = names.insert(alias.to_lowercase(), name) {
            return Err(format!(
                "“{alias}” is assigned twice ({other} and {name}). Choose another shortcut."
            ));
        }
    }
    Ok(())
}

// The subset used for translation targets: language[-Script][-REGION].
fn valid_tag(tag: &str) -> bool {
    let mut parts = tag.split('-');
    let alpha = |word: &str| word.bytes().all(|b| b.is_ascii_alphabetic());
    if !parts
        .next()
        .is_some_and(|s| matches!(s.len(), 2 | 3) && alpha(s))
    {
        return false;
    }
    let mut region = parts.next();
    if region.is_some_and(|s| s.len() == 4 && alpha(s)) {
        region = parts.next();
    }
    region.is_none_or(|s| {
        (s.len() == 2 && alpha(s)) || (s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit()))
    }) && parts.next().is_none()
}

fn parse_url(raw: &str) -> Option<Url> {
    if raw.contains(|c: char| c.is_whitespace() || c.is_control() || c == '\\') {
        return None;
    }
    Url::parse(raw).ok().filter(|u| {
        matches!(u.scheme(), "https" | "http")
            && u.has_host()
            && u.username().is_empty()
            && u.password().is_none()
    })
}

pub fn web_url(raw: &str) -> bool {
    (raw.starts_with("https://") || raw.starts_with("http://")) && parse_url(raw).is_some()
}

fn validate_template(template: &str, translate: bool) -> Result<(), String> {
    let Some((authority, _)) = template
        .strip_prefix("https://")
        .and_then(|s| s.split_once(['/', '?', '#']))
    else {
        return Err("Use an HTTPS address with a search path or query.".into());
    };
    if authority.is_empty() || authority.contains(['{', '}']) || parse_url(template).is_none() {
        return Err("Enter a valid HTTPS address with a fixed host.".into());
    }
    if template.matches("{query}").count() != 1
        || template.matches("{lang}").count() != usize::from(translate)
        || template
            .replace("{query}", "")
            .replace("{lang}", "")
            .contains(['{', '}'])
    {
        return Err(if translate {
            "Include {lang} and {query} once each in the translation URL."
        } else {
            "Include {query} once in the search URL."
        }
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_two_namespaces() {
        let mut cfg = SearchConfig::default();
        cfg.validate().unwrap();
        assert_eq!(language_name("ja"), Some("Japanese"));
        assert_eq!(language_name("fil"), Some("Filipino"));
        assert_eq!(language_name("ZH-tw"), Some("Traditional-Chinese"));
        assert!(cfg
            .languages
            .iter()
            .all(|lang| language_name(&lang.code).is_some()));
        let jp = cfg.languages.iter_mut().find(|l| l.code == "ja").unwrap();
        for alias in ["jp", "ja", "jpn", "Japanese"] {
            assert!(jp.aliases.contains(&alias.to_owned()));
        }
        jp.shortcuts = vec!["jp".into(), "!ja".into()];
        cfg.validate().unwrap();
        cfg.engines[0].aliases.push("!JA".into());
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn editing_and_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = SearchConfig::load(dir.path()).unwrap();
        cfg.files.clear();
        cfg.languages[0].aliases.clear();
        cfg.save(dir.path()).unwrap();
        assert_eq!(cfg, SearchConfig::load(dir.path()).unwrap());
        cfg.languages[0].aliases.push("JapANese".into());
        assert!(cfg.save(dir.path()).is_err());
        assert!(SearchConfig::load(dir.path()).unwrap().languages[0]
            .aliases
            .is_empty());
        fs::write(dir.path().join(FILE_NAME), "broken").unwrap();
        assert!(SearchConfig::load(dir.path()).is_err());
    }

    #[test]
    fn assistant_templates() {
        let mut cfg = SearchConfig::default();
        for bad in [
            "http://example.org/",
            "https://{query}.example.org/",
            "https://host/?a={query}&b={query}",
            "https://host/{prompt}",
            "https://me:token@host/",
        ] {
            cfg.assistants[0].url = bad.into();
            assert!(cfg.validate().is_err(), "{bad}");
        }
        cfg.assistants[0].url = "http://127.0.0.1:8080/".into();
        cfg.validate().unwrap();
        cfg.ai.push("!Gpt".into());
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn validates_templates_and_tags() {
        for url in [
            "javascript:{query}",
            "https://{query}/foo",
            "https://x.com/",
            "https://x.com/?q={query}&l={lang}",
            "https://a@b.com/{query}",
            "https://a.com/{query}{other}",
        ] {
            assert!(validate_template(url, false).is_err(), "{url}");
        }
        for tag in ["zh-Hant-TW", "pt-BR", "ja", "jpn", "es-419"] {
            assert!(valid_tag(tag))
        }
        for tag in ["x", "Japanese", "ja-", "ja&x", "ja-JP-JP"] {
            assert!(!valid_tag(tag))
        }
    }
}
