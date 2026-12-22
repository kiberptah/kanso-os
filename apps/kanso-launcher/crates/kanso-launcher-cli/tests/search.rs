//! Exercise the public CLI with a private home, no display, no session, and no
//! desktop entries or search preferences inherited from the build host.
use kanso_launcher_core::model::{LaunchAction, LauncherSection};
use serde_json::{json, Value};
use std::fs;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Output};

fn run(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kanso-launcher"))
        .env_clear()
        .env("HOME", home)
        .env("PATH", home.join("bin"))
        .current_dir(home)
        .arg("--home")
        .arg(home)
        .args(args)
        .output()
        .unwrap()
}

fn configure(home: &Path, config: Value) {
    let dir = home.join(".config/kanso");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("launcher-search.json"), config.to_string()).unwrap();
}

fn search(home: &Path, query: &str) -> Vec<LauncherSection> {
    let output = run(home, &["search", query, "--json"]);
    assert!(output.status.success(), "{query}: {output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn action(home: &Path, query: &str) -> LaunchAction {
    let mut sections = search(home, query);
    assert_eq!(sections.len(), 1, "{query}");
    assert_eq!(sections[0].items.len(), 1, "{query}");
    sections[0].items.remove(0).action
}

#[test]
fn app_results_are_capped_and_search_never_executes_them() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let apps = home.join(".local/share/applications");
    fs::create_dir_all(&apps).unwrap();
    for i in 1..=8 {
        fs::write(
            apps.join(format!("fixture-{i}.desktop")),
            format!("[Desktop Entry]\nType=Application\nName=Fixture {i}\nExec=/usr/bin/touch activated\n"),
        ).unwrap();
    }
    let results = search(home, "fixture");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].title, "Apps");
    assert_eq!(results[0].items.len(), 5);
    assert_eq!(results[0].items[0].title, "Fixture 1");
    assert!(matches!(
        action(home, "> /usr/bin/touch 'activated command'"),
        LaunchAction::ExecCommand { argv, .. } if argv == ["/usr/bin/touch", "activated command"]
    ));
    assert!(!home.join("activated").exists());
    assert!(!home.join("activated command").exists());
    assert!(!home.join(".local/state").exists());
}

#[test]
fn deep_file_search_requires_a_configured_alias() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let path = home.join("Documents/archive/Moonstone report.txt");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "").unwrap();
    assert!(search(home, "moonstone").is_empty());
    let expected = LaunchAction::OpenPath { path };
    assert_eq!(action(home, "f moonstone"), expected);
    configure(home, json!({ "files": ["find", "ищи"] }));
    assert!(search(home, "f moonstone").is_empty());
    assert!(search(home, "finder moonstone").is_empty());
    for query in ["find moonstone", "ИЩИ moonstone"] {
        assert_eq!(action(home, query), expected);
    }
}

#[test]
fn default_japanese_aliases_resolve_to_the_language_code() {
    let dir = tempfile::tempdir().unwrap();
    for target in ["ja", "JP", "jpn", "Japanese", "日本語"] {
        assert_eq!(
            action(dir.path(), &format!("tr {target} good morning")),
            LaunchAction::OpenUrl {
                url: "https://translate.google.com/?sl=auto&tl=ja&text=good%20morning&op=translate"
                    .into()
            }
        );
    }
}

#[test]
fn browser_actions_encode_text_and_leave_the_inline_endpoint_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    // If a headless lookup sends the text, the connection stays queued here.
    let endpoint = TcpListener::bind("127.0.0.1:0").unwrap();
    endpoint.set_nonblocking(true).unwrap();
    configure(
        home,
        json!({
            "engines": [{
                "name": "Library", "aliases": ["!lib", "!books"],
                "url": "https://library.invalid/?q={query}"
            }],
            "translate": ["tx", "say"],
            "languages": [{
                "code": "pt-BR", "aliases": ["br", "português"], "shortcuts": ["!br", "ptbr"]
            }],
            "translation_url": "https://words.invalid/{lang}?text={query}",
            "inline_url": format!("http://{}/translate", endpoint.local_addr().unwrap())
        }),
    );
    assert!(run(home, &["check"]).status.success());
    for prefix in ["!lib", "!books"] {
        assert_eq!(
            action(home, &format!("{prefix} 猫 &+#")),
            LaunchAction::OpenUrl {
                url: "https://library.invalid/?q=%E7%8C%AB%20%26%2B%23".into()
            }
        );
    }
    for prefix in ["tx BR", "say Português", "!br", "ptbr"] {
        assert_eq!(
            action(home, &format!("{prefix} hello & goodbye")),
            LaunchAction::OpenUrl {
                url: "https://words.invalid/pt-BR?text=hello%20%26%20goodbye".into()
            }
        );
    }
    for query in ["tx ja hi", "tr br hi", "say br", "!g hi", "unmatched text"] {
        assert!(search(home, query).is_empty(), "{query}");
    }
    assert_eq!(endpoint.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn disabled_auto_math_still_allows_a_named_calculator() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    configure(home, json!({"math": false, "calculator": ["calc"]}));
    assert!(search(home, "15% of 340").is_empty());
    assert!(search(home, "=15% of 340").is_empty());
    assert_eq!(
        action(home, "calc 15% of 340"),
        LaunchAction::CopyText { text: "51".into() }
    );
}

#[test]
fn check_and_search_reject_conflicting_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    configure(home, json!({"files": ["tx"], "translate": ["TX"]}));
    for args in [&["check"][..], &["search", "tx hi", "--json"]] {
        let output = run(home, args);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr)
            .to_lowercase()
            .contains("tx"));
    }
}

#[test]
fn assistant_links_clipboard_and_legacy_shortcuts() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    for (alias, base) in [
        ("!GPT", "https://chatgpt.com/?q="),
        ("!grok", "https://grok.com/?q="),
        ("!claude", "https://claude.ai/new?q="),
        ("!p", "https://www.perplexity.ai/search?q="),
    ] {
        assert_eq!(
            action(home, &format!("{alias} 猫 &+#")),
            LaunchAction::OpenUrl {
                url: format!("{base}%E7%8C%AB%20%26%2B%23"),
            }
        );
    }
    for (alias, url) in [
        ("!gem", "https://gemini.google.com/app"),
        ("!ds", "https://chat.deepseek.com/"),
        ("!qwen", "https://chat.qwen.ai/"),
        ("!kimi", "https://www.kimi.com/"),
    ] {
        assert_eq!(
            action(home, &format!("{alias} 猫 &+#")),
            LaunchAction::CopyAndOpen {
                url: url.into(),
                text: "猫 &+#".into()
            }
        );
    }
    for q in ["!ai", "!AI private question"] {
        assert!(matches!(action(home,q), LaunchAction::ExecCommand {argv,..}
            if argv == ["kanso-settings", "--page", "launcher#ai"]));
    }
    configure(
        home,
        json!({"engines":[{"name":"Prior","aliases":["!ai","!p"],"url":"https://prior.invalid/{query}"}]}),
    );
    for alias in ["!ai", "!P"] {
        assert_eq!(
            action(home, &format!("{alias} old")),
            LaunchAction::OpenUrl {
                url: "https://prior.invalid/old".into()
            }
        );
    }
    configure(
        home,
        json!({"ai":["ask"],"default_assistant":"!mine","assistants":[
            {"name":"Off","aliases":[],"url":"https://example.org"},
            {"name":"Local","aliases":["!mine"],"url":"http://localhost:8080/?prompt={query}"}
        ]}),
    );
    assert_eq!(
        action(home, "ask hello"),
        LaunchAction::OpenUrl {
            url: "http://localhost:8080/?prompt=hello".into()
        }
    );
    assert!(search(home, "!ai hello").is_empty());
}
