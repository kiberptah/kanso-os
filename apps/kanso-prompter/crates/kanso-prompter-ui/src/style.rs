use kanso_prompter_core::paths::KansoPrompterPaths;
use kanso_ui::foundation::LiveStyle;

pub fn install_css(paths: &KansoPrompterPaths) -> LiveStyle {
    LiveStyle::install(paths.kanso_dir(), "")
}
