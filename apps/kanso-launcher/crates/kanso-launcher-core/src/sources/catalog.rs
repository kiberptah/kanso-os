//! The IDs here correspond to Settings page IDs and BuiltPage::with_anchor.
//! Aliases are searched as whole words, never passed to the command.

use crate::model::{ItemKind, LaunchAction, LauncherItem};
use crate::power::{default_power_actions, PowerActionKind};

fn command(args: &[&str]) -> LaunchAction {
    LaunchAction::ExecCommand {
        argv: args.iter().map(|s| s.to_string()).collect(),
        working_dir: None,
        display: Default::default(),
    }
}

pub(super) fn settings() -> Vec<LauncherItem> {
    // Destination, row label, additional search phrases.
    const LINKS: &[(&str, &str, &str)] = &[
        ("appearance", "Appearance", "personalization"),
        ("appearance#theme", "Theme & accent color", "dark mode|light mode|accent colour|dark theme|light theme"),
        ("appearance#wallpaper", "Wallpaper", "background|desktop picture"),
        ("appearance#wallpaper-presets", "Wallpaper presets", "gradient"),
        ("appearance#wallpaper-custom", "Custom wallpaper", "image fit|wallpaper scaling"),
        ("appearance#acrylic", "Acrylic & blur", "blur|transparency|glass|window opacity|vibrancy|tint|kawase"),
        ("appearance#borders", "Window borders", "rounded corners|radius|shadow"),
        ("appearance#outline", "Window outline", "border color"),
        ("appearance#shell-outline", "Shell outline", "taskbar outline"),
        ("appearance#bevel", "Top bevel", "highlight"),
        ("appearance#rules", "Always opaque apps", "opacity rules|blur exceptions"),
        ("fonts#typography", "Fonts", "typography|text size|monospace"),
        ("fonts#rendering", "Font rendering", "subpixel|hinting|font smoothing"),
        ("taskbar#layout", "Taskbar layout", "sfwbar|taskbar size|taskbar position|auto hide|overflow"),
        ("taskbar#window-list", "Taskbar window list", "group windows|window previews|workspace filter"),
        ("taskbar#modules", "Taskbar buttons", "modules|tray icons"),
        ("launcher", "Launcher search", "start menu|search|search bar"),
        ("launcher#sources", "Search sources", "recent files|search history|frequent apps"),
        ("launcher#shortcuts", "Search shortcuts", "launcher shortcuts|aliases|calculator|file search"),
        ("launcher#ai", "AI assistants", "default assistant|ai shortcuts|chatbots"),
        ("launcher#web", "Web search", "search engines|bangs|browser shortcuts"),
        ("launcher#translation", "Translation", "translate|language aliases"),
        ("workspaces#layout", "Workspaces", "virtual desktops|rows|columns"),
        ("workspaces#navigation", "Workspace switching", "navigation|wraparound"),
        ("workspaces#window-overview", "Window overview", "super tab"),
        ("workspaces#overview", "Workspace overview", "expo"),
        ("workspaces#gestures", "Swipe gestures", "touchpad swipe|vswipe"),
        ("workspaces#names", "Workspace names", "workspace indicator"),
        ("workspaces#shortcuts", "Workspace shortcuts", "workspace hotkeys"),
        ("notifications#toasts", "Notifications", "toasts|banners|alerts"),
        ("notifications#screenshots", "Screenshots", "screenshot toast|dismiss on paste"),
        ("notifications#dnd", "Do not disturb", "dnd|silence notifications"),
        ("notifications#history", "Notification history", "archive"),
        ("displays#arrangement", "Displays", "monitors|arrange screens|multiple monitors"),
        ("displays#display", "Display settings", "refresh rate|hz|resolution|scale|scaling|hidpi|orientation|rotation|brightness|vrr"),
        ("displays#profiles", "Display profiles", "kanshi"),
        ("input#mouse", "Mouse", "mouse acceleration|mouse speed|cursor size|sensitivity|scroll speed|middle click|pointer|left handed"),
        ("input#touchpad", "Touchpad", "trackpad|tap to click|natural scrolling"),
        ("input#keyboard", "Keyboard", "key repeat|num lock|numlock"),
        ("sound#output", "Sound output", "audio output|volume|speakers|headphones|mute|balance"),
        ("sound#input", "Microphone", "mic|sound input|audio input|voice cleanup|noise suppression"),
        ("sound#apps", "Volume mixer", "app volume|application audio"),
        ("sound#routing", "Audio routing", "sound routing|virtual devices|split stereo|mono mic"),
        ("sound#hardware", "Audio hardware", "profiles|alsa|bluetooth audio"),
        ("sound#advanced", "Advanced sound", "over amplification|latency|reset audio"),
        ("bluetooth#status", "Bluetooth", "bt|adapter|visibility"),
        ("bluetooth#devices", "Bluetooth devices", "paired devices|gamepad"),
        ("bluetooth#nearby", "Pair a device", "nearby devices|pairing"),
        ("storage#behavior", "External drive settings", "auto mount|automount|quick removal"),
        ("storage#drives", "Storage & drives", "storage|usb|disks|pinned drives|eject|mount"),
        ("language#display", "Display language", "locale|language|language preferences"),
        ("language#keyboard", "Keyboard layouts", "input sources|typing language|xkb"),
        ("language#shortcut", "Language switching", "language shortcut|switch layout"),
        ("language#formats", "Regional formats", "region|measurement units|currency|paper size"),
        ("time#system", "Time & date", "time zone|timezone|system clock|clock settings|date and time|ntp|time sync"),
        ("time#clock", "Taskbar clock", "calendar|24 hour|seconds|date format|week start"),
        ("updates#status", "System updates", "updates|check for updates|upgrade"),
        ("updates#space", "Free disk space", "storage space"),
        ("updates#notes", "Release notes", "changelog"),
        ("updates#packages", "Package updates", "pacman"),
        ("network", "Network connections", "wi-fi|wifi|ethernet|dns|vpn|wireless"),
        ("wm", "Keyboard shortcuts", "window manager|keybindings|hotkeys|wayfire|wcm"),
        ("snapshots", "Snapshots & rollback", "btrfs|snapper|restore system"),
        ("theming", "Advanced theming", "gtk|qt|kvantum|icon theme"),
    ];
    LINKS
        .iter()
        .map(|&(target, title, aliases)| {
            let page = target.split('#').next().unwrap_or(target);
            let page = match page {
                "launcher" => "Launcher Search",
                "language" => "Language & Region",
                "time" => "Time & Date",
                "updates" => "System Updates",
                "storage" => "Storage & Drives",
                "wm" | "network" | "snapshots" | "theming" => "Tools",
                _ => page,
            };
            let mut breadcrumb = page.to_owned();
            breadcrumb[..1].make_ascii_uppercase();
            let mut item = LauncherItem::result(
                format!("settings:{target}"),
                ItemKind::Setting,
                title,
                format!("Settings › {breadcrumb}"),
                "preferences-system-symbolic",
                command(&["kanso-settings", "--page", target]),
            );
            item.keywords = aliases.split('|').map(str::to_owned).collect();
            item
        })
        .collect()
}

pub(super) fn actions() -> Vec<LauncherItem> {
    let mut items = vec![
        LauncherItem::result(
            LauncherItem::TOGGLE_THEME_ID,
            ItemKind::SystemAction,
            "Toggle theme",
            "Switch between dark and light",
            "preferences-desktop-theme-symbolic",
            command(&["kanso-theme-toggle"]),
        ),
        LauncherItem::result(
            "action:trash",
            ItemKind::SystemAction,
            "Open Trash",
            "View deleted files in Thunar",
            "user-trash-symbolic",
            command(&["thunar", "trash:///"]),
        ),
    ];
    for action in default_power_actions() {
        let verb = action.kind.verb();
        let mut item = LauncherItem::result(
            format!("power:{verb}"),
            ItemKind::PowerAction,
            action.label,
            "Power",
            action.icon_name,
            LaunchAction::SessionPower { verb: verb.into() },
        );
        let aliases: &[&str] = match action.kind {
            PowerActionKind::Lock => &["lock"],
            PowerActionKind::Sleep => &["suspend"],
            PowerActionKind::Logout => &["logout", "sign out"],
            PowerActionKind::Reboot => &["restart"],
            PowerActionKind::Shutdown => &["shutdown", "power off", "poweroff"],
        };
        item.keywords = aliases.iter().map(|s| s.to_string()).collect();
        items.push(item);
    }
    items
}
