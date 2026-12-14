use kanso_appimage_core::paths::KansoAppImagePaths;
use kanso_ui::foundation::LiveStyle;

pub fn install_css(paths: &KansoAppImagePaths) -> LiveStyle {
    LiveStyle::install(paths.kanso_dir(), "")
}
