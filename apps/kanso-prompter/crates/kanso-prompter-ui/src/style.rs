use kanso_prompter_core::paths::KansoPrompterPaths;
use kanso_ui::foundation::LiveStyle;

const STATIC_PROMPTER_CSS: &str = r#"
levelbar.kanso-prompter-strength trough {
    min-height: 5px;
    border-radius: 99px;
    background-color: @kanso_border;
    border: none;
    padding: 0;
}

levelbar.kanso-prompter-strength block.filled {
    border-radius: 99px;
    background-color: @kanso_accent;
    border: none;
}

levelbar.kanso-prompter-strength block.filled.low {
    background-color: @kanso_urgent;
}
"#;

pub fn install_css(paths: &KansoPrompterPaths) -> LiveStyle {
    LiveStyle::install(paths.kanso_dir(), STATIC_PROMPTER_CSS)
}
