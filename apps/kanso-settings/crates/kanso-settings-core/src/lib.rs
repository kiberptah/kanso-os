pub mod acrylic;
pub mod audio_routing;
pub mod bluetooth;
pub mod displays;
pub mod folder_icons;
pub mod fonts;
pub mod fs_util;
pub mod history;
pub mod ini;
pub mod input;
pub mod instance;
pub mod language;
pub mod notifications;
pub mod paths;
pub mod sound;
pub mod storage;
pub(crate) mod systemd_user;
pub mod taskbar;
pub mod time;
pub mod tools;
pub mod tray_icons;
pub mod typography;
pub mod updates;
pub mod wallpaper;
pub mod wallpaper_palette;
pub mod workspaces;

fn wayfire_ipc_call(
    sock_path: &std::path::Path,
    method: &str,
    data: Option<serde_json::Value>,
) -> std::io::Result<serde_json::Value> {
    kanso_wayfire_ipc::call(
        sock_path,
        method,
        data.unwrap_or_else(|| serde_json::json!({})),
        std::time::Duration::from_millis(250),
    )
}
