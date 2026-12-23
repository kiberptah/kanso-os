mod bluetooth;
mod glint;
mod layer_shell;
mod pages;
mod style;
mod window;

use clap::{Parser, Subcommand};
use kanso_settings_core::acrylic::{
    apply_acrylic_config_with_mode_switch, load_acrylic_config, read_current_wallpaper,
    read_theme_mode, run_opacity_watcher, switch_theme_mode, AccentPreset, AcrylicPreset,
    FolderColor, RgbaColor, ThemeMode,
};
use kanso_settings_core::audio_routing::{
    load_audio_routing_config, query_router_status, reload_router, reset_wireplumber_state,
    run_audio_diagnostics,
};
use kanso_settings_core::displays::{
    count_kanshi_profiles, format_app_scales, format_refresh_mhz, format_scale_percent,
    load_app_scales, load_display_preferences, parse_app_scale_value, query_live_displays,
    remove_app_scale, run_auto_scale_if_needed, save_app_scales, upsert_app_scale,
};
use kanso_settings_core::fonts::{
    apply_font_config, load_font_config, FontRenderingPreset, StemWeight, SubpixelMode,
};
use kanso_settings_core::input::{apply_input_config, load_input_config, MouseAccelCurve};
use kanso_settings_core::instance::{
    send_instance_command, spawn_detached_daemon, ActivateRequest,
};
use kanso_settings_core::language::{
    apply_language_config, cycle_wayfire_keyboard_layout, discover_generated_locales,
    is_valid_locale_token, load_language_config, normalize_locale_key,
    query_wayfire_keyboard_state, KeyboardLayoutEntry, LayoutSwitchShortcut, MeasurementOverride,
    PaperOverride, RegionFormatPreset, MAX_XKB_LAYOUTS,
};
use kanso_settings_core::notifications::{
    apply_notifications_settings, load_notifications_settings, NotificationToastCorner,
    MAX_TOAST_TIMEOUT_SECONDS, MAX_VISIBLE_TOASTS, MIN_TOAST_TIMEOUT_SECONDS, MIN_VISIBLE_TOASTS,
};
use kanso_settings_core::paths::KansoPaths;
use kanso_settings_core::sound::{
    apply_sound_preferences, format_balance, format_db, load_sound_preferences, query_live_sound,
    resolve_sink_by_query, resolve_source_by_query, sync_move_sink_input,
    sync_set_card_port_latency, sync_set_card_profile, sync_set_default_sink,
    sync_set_default_source, sync_set_sink_balance, sync_set_sink_mute, sync_set_sink_port,
    sync_set_sink_volume, sync_set_source_mute, sync_set_source_port, sync_set_source_volume,
    BOOST_MAX_VOLUME_PERCENT, DEFAULT_SYNC_TIMEOUT_MS,
};
use kanso_settings_core::storage::{
    apply_storage_config, discover_drives, format_bytes_human, load_pinned_entries,
    load_storage_config, query_automount_service_active,
};
use kanso_settings_core::taskbar::{
    apply_taskbar_config_with_restart, load_taskbar_config, TaskbarEdge, TaskbarLayer,
    TaskbarOverflowMode, TASKBAR_MAX_THICKNESS_PX, TASKBAR_MIN_THICKNESS_PX,
};
use kanso_settings_core::time::{
    discover_timezones, query_system_time_status, score_timezone_search_match,
    set_system_local_rtc, set_system_manual_time, set_system_ntp, set_system_timezone,
    snapshot_for_timezone, sync_system_time_now, ManualDateTime,
};
use kanso_settings_core::updates::run_update_check;
use kanso_settings_core::wallpaper_palette::{
    extract_palette_from_rgb, PaletteAlgorithm, DEFAULT_MAX_SWATCHES,
};
use kanso_settings_core::workspaces::{
    apply_workspaces_config, load_workspaces_config, query_live_workspace_state,
    ScaleWorkspaceSelectorPosition, WorkspaceOsdPosition, WorkspaceWraparound, MAX_GRID_AXIS,
    MIN_GRID_AXIS,
};
use std::env;
use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};
use window::LaunchOptions;

#[derive(Parser, Debug)]
#[command(
    name = "kanso-settings",
    version,
    about = "Kanso OS Unified Settings Hub (GTK3 / Rust)"
)]
struct Cli {
    /// Open the GUI directly to a specific category page or section anchor (`<page>` or
    /// `<page>#<anchor>`, e.g. `time#clock`, `appearance#acrylic`; defaults to "appearance" on
    /// new launch, or preserves the active page when focusing an already-open window)
    #[arg(long)]
    page: Option<String>,

    /// Open Appearance, add a local image and apply it with the current wallpaper fit
    #[arg(long, value_name = "IMAGE", conflicts_with_all = ["page", "check"])]
    set_wallpaper: Option<String>,

    /// Override home directory (useful for isolated testing)
    #[arg(long, global = true)]
    home: Option<PathBuf>,

    /// Run as a standalone foreground window that exits when closed instead of using the daemon
    #[arg(long)]
    no_daemon: bool,

    /// Run non-interactive headless configuration and environment self-checks without launching GTK
    #[arg(long)]
    check: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run the hidden resident GTK3 daemon listening on $XDG_RUNTIME_DIR/kanso-settings.sock
    Daemon {
        /// Immediately show the Settings window once initialized
        #[arg(long)]
        show_on_start: bool,

        /// Optional initial category page or `<page>#<anchor>` target when paired with --show-on-start
        #[arg(long)]
        page: Option<String>,
    },

    /// Hide the Settings window if currently visible (keeps the daemon warm for instant reopen)
    Hide,

    /// Reload Kanso Acrylic CSS tokens and mark open pages for fresh config sync in the running daemon
    Reload,

    /// Query running Settings daemon status
    Status {
        /// Emit machine-readable JSON output
        #[arg(long)]
        json: bool,
    },

    /// Gracefully stop the running Settings daemon
    Quit,

    /// Headless atomic Dark <-> Light theme mode switcher (canonical backend for `kanso-theme-toggle`)
    Theme {
        /// Switch explicitly to dark or light mode (omit to toggle)
        #[arg(long)]
        mode: Option<String>,

        /// Print the current theme mode (`dark` or `light`) and exit
        #[arg(long)]
        status: bool,

        /// Plan mutations without modifying any files or invoking live commands
        #[arg(long)]
        dry_run: bool,
    },

    /// Headless appearance, Acrylic, and font configuration verification / mutations
    Appearance {
        /// Plan mutations without modifying any files or invoking live commands
        #[arg(long)]
        dry_run: bool,

        /// Apply a curated Acrylic preset (subtle, standard, performance)
        #[arg(long)]
        preset: Option<String>,

        /// Override explicit unfocused compositor window opacity (0.40 to 1.00)
        #[arg(long)]
        window_opacity: Option<f64>,

        /// Override glass surface opacity (0.00 to 1.00)
        #[arg(long)]
        surface_opacity: Option<f64>,

        /// Override inner window section opacity (0.00 to 1.00)
        #[arg(long)]
        inner_opacity: Option<f64>,

        /// Override interactive Accent Color (preset name like cobalt/ice/sage/iris/rose/amber/copper/graphite, or #rrggbb)
        #[arg(long)]
        accent_color: Option<String>,

        /// Extract and apply the top accent color from the current wallpaper using a palette algorithm (material-you, vibrant, kmeans, median-cut, octree, chroma-peaks)
        #[arg(long)]
        accent_from_wallpaper: Option<String>,

        /// Print extracted accent palettes for the current wallpaper across all supported algorithms and exit
        #[arg(long)]
        list_wallpaper_colors: bool,

        /// Apply custom accent color identically to both Light and Dark themes (true or false)
        #[arg(long)]
        accent_both: Option<bool>,

        /// Set desktop/Thunar folder icon color mode (accent or gray)
        #[arg(long)]
        folder_color: Option<String>,

        /// Enable or disable the 1px rounded window outline (true or false)
        #[arg(long)]
        outline: Option<bool>,

        /// Override window outline color (#rrggbb or Wayfire float RGB)
        #[arg(long)]
        outline_color: Option<String>,

        /// Override window outline opacity (0.00 to 1.00)
        #[arg(long)]
        outline_opacity: Option<f64>,

        /// Apply custom window outline color identically to both Light and Dark themes (true or false)
        #[arg(long)]
        outline_both: Option<bool>,

        /// Enable or disable the 1px shell outline around taskbar, launcher, extruded widgets, and menus (true or false)
        #[arg(long)]
        shell_outline: Option<bool>,

        /// Make Shell Outline follow Window Outline's toggle, color, and opacity (true or false)
        #[arg(long)]
        shell_outline_follow_window: Option<bool>,

        /// Override shell outline color (#rrggbb or Wayfire float RGB)
        #[arg(long)]
        shell_outline_color: Option<String>,

        /// Override shell outline opacity (0.00 to 1.00)
        #[arg(long)]
        shell_outline_opacity: Option<f64>,

        /// Apply custom shell outline color identically to both Light and Dark themes (true or false)
        #[arg(long)]
        shell_outline_both: Option<bool>,

        /// Enable or disable the 2px inset window top bevel (true or false)
        #[arg(long)]
        bevel: Option<bool>,

        /// Override window top bevel color (#rrggbb or Wayfire float RGB)
        #[arg(long)]
        bevel_color: Option<String>,

        /// Override window top bevel opacity (0.00 to 1.00)
        #[arg(long)]
        bevel_opacity: Option<f64>,

        /// Apply custom window top bevel color identically to both Light and Dark themes (true or false)
        #[arg(long)]
        bevel_both: Option<bool>,

        /// Override rounded corner radius in pixels (0 to 20; drives windows and shell geometry)
        #[arg(long)]
        corner_radius: Option<i32>,

        /// Skip applying system rounded corners to custom-header (CSD) apps (true or false)
        #[arg(long)]
        skip_csd_rounded_corners: Option<bool>,

        /// Switch Dark/Light mode (dark, light)
        #[arg(long)]
        mode: Option<String>,

        /// Override UI font family
        #[arg(long)]
        ui_font: Option<String>,

        /// Override UI font size
        #[arg(long)]
        ui_size: Option<f64>,

        /// Override monospace font family
        #[arg(long)]
        mono_font: Option<String>,

        /// Override monospace font size
        #[arg(long)]
        mono_size: Option<f64>,
    },

    /// Headless font family, size, rendering preset, subpixel, and stem-weight verification / mutations
    Fonts {
        /// Plan mutations without modifying any files or invoking live commands
        #[arg(long)]
        dry_run: bool,

        /// Override UI font family
        #[arg(long)]
        ui_font: Option<String>,

        /// Override UI font size
        #[arg(long)]
        ui_size: Option<f64>,

        /// Override monospace font family
        #[arg(long)]
        mono_font: Option<String>,

        /// Override monospace font size
        #[arg(long)]
        mono_size: Option<f64>,

        /// Override font rendering preset (smooth, windows, crisp, soft, classic)
        #[arg(long)]
        preset: Option<String>,

        /// Override subpixel antialiasing mode (rgb, grayscale, bgr)
        #[arg(long)]
        subpixel: Option<String>,

        /// Override 7–12 pt FreeType stem darkening weight (default, balanced, strong)
        #[arg(long)]
        stem_weight: Option<String>,
    },

    /// Headless staged snapshot & space-guard update checks
    Updates {
        /// Run non-interactive staged update & disk/ESP space checks
        #[arg(long)]
        check: bool,

        /// Emit machine-readable JSON output
        #[arg(long)]
        json: bool,
    },

    /// Headless mouse, touchpad, and keyboard configuration verification / mutations
    Input {
        /// Plan mutations without modifying any files
        #[arg(long)]
        dry_run: bool,

        /// Override mouse pointer sensitivity (-1.0 to 1.0)
        #[arg(long, allow_hyphen_values = true)]
        mouse_speed: Option<f64>,

        /// Override mouse acceleration curve (flat, adaptive, linear-ramp, progressive)
        #[arg(long)]
        mouse_accel: Option<String>,

        /// Override mouse scroll wheel speed multiplier (0.1 to 5.0)
        #[arg(long)]
        mouse_scroll: Option<f64>,

        /// Enable or disable classic Linux primary selection / middle-click paste (true or false)
        #[arg(long)]
        primary_selection: Option<bool>,

        /// Enable or disable Windows-style middle-click autoscroll in browsers and Electron apps (true or false)
        #[arg(long)]
        middle_click_autoscroll: Option<bool>,
    },

    /// Headless sfwbar taskbar configuration verification / mutations
    Taskbar {
        /// Plan mutations without modifying sfwbar.config or restarting sfwbar
        #[arg(long)]
        dry_run: bool,

        /// Write sfwbar.config without restarting the running sfwbar instance
        #[arg(long)]
        no_restart: bool,

        /// Override screen edge (bottom, top, left, or right)
        #[arg(long)]
        edge: Option<String>,

        /// Lock or unlock taskbar edge-dragging and border resizing (true or false)
        #[arg(long)]
        locked: Option<bool>,

        /// Override bar thickness in pixels (28 to 96)
        #[arg(long)]
        thickness: Option<i32>,

        /// Override layer (top, bottom, overlay)
        #[arg(long)]
        layer: Option<String>,

        /// Override auto-hide delay in milliseconds (0 disables auto-hide)
        #[arg(long)]
        auto_hide: Option<i32>,

        /// Override hover window preview width in pixels (120 to 480, default 200)
        #[arg(long)]
        preview_size: Option<i32>,

        /// Override gap between taskbar app buttons in pixels (0 to 10, default 2)
        #[arg(long)]
        app_spacing: Option<i32>,

        /// Choose which items move into the overflow menu first (tray or apps; default tray)
        #[arg(long)]
        overflow: Option<String>,
    },

    /// Headless Wayland display inspection, EDID auto-scaling, per-app scaling, and kanshi profile verification
    Displays {
        /// List detected Wayland displays, modes, and EDID-recommended scales
        #[arg(long)]
        list: bool,

        /// Emit machine-readable JSON output
        #[arg(long)]
        json: bool,

        /// Plan display changes without modifying outputs or ~/.config/kanshi/config
        #[arg(long)]
        dry_run: bool,

        /// Apply EDID-recommended HiDPI scales when no saved kanshi profile matches the current displays
        #[arg(long)]
        auto_scale: bool,

        /// List configured per-app UI scale overrides from wayfire.ini
        #[arg(long)]
        list_app_scales: bool,

        /// Set a per-app UI scale override as APP_ID=SCALE (e.g. Unity-*=125% or foot=0.90; 100% removes)
        #[arg(long, value_name = "APP_ID=SCALE")]
        set_app_scale: Option<String>,

        /// Remove a per-app UI scale override by APP_ID
        #[arg(long, value_name = "APP_ID")]
        remove_app_scale: Option<String>,
    },

    /// Headless language, regional format, keyboard layout, and layout switching configuration
    Language {
        /// Plan mutations without modifying any files
        #[arg(long)]
        dry_run: bool,

        /// Print current language, regional format, keyboard layouts, and active switching shortcut
        #[arg(long)]
        list: bool,

        /// Emit machine-readable JSON output (with --list)
        #[arg(long)]
        json: bool,

        /// Set primary display language locale (e.g. en_US.UTF-8, uk_UA.UTF-8, de_DE.UTF-8)
        #[arg(long)]
        display: Option<String>,

        /// Set regional formats preset (us, uk, iso, eu, or "auto" to match display language)
        #[arg(long)]
        formats: Option<String>,

        /// Override measurement units (region, metric, imperial)
        #[arg(long)]
        measurement: Option<String>,

        /// Override default paper size (region, a4, letter)
        #[arg(long)]
        paper: Option<String>,

        /// Comma-separated keyboard layouts (e.g. "us,ua(phonetic),de")
        #[arg(long)]
        layouts: Option<String>,

        /// Language switching shortcut (super+space, alt+shift, ctrl+shift, ctrl+alt, ctrl+space, caps, none, grp:..., or custom:<super> KEY_GRAVE)
        #[arg(long)]
        shortcut: Option<String>,

        /// Switch modifier-only shortcuts (Ctrl+Shift, Alt+Shift, Ctrl+Alt) on key release to ignore app combos (true/false)
        #[arg(long)]
        switch_on_release: Option<bool>,

        /// Switch the live Wayfire keyboard layout to the next layout immediately
        #[arg(long)]
        next_layout: bool,

        /// Switch the live Wayfire keyboard layout to the previous layout immediately
        #[arg(long)]
        prev_layout: bool,
    },

    /// Headless system date, current time, timezone, and NTP sync inspection / mutations
    Time {
        /// Plan mutations without modifying system time, timezone, or NTP state
        #[arg(long)]
        dry_run: bool,

        /// Print current local time, timezone, NTP sync status, and hardware clock mode
        #[arg(long)]
        status: bool,

        /// List available civil IANA timezones with live UTC offsets
        #[arg(long)]
        list_timezones: bool,

        /// Filter listed timezones by city, country, region, or UTC offset
        #[arg(long)]
        search: Option<String>,

        /// Emit machine-readable JSON output (with --status or --list-timezones)
        #[arg(long)]
        json: bool,

        /// Set system IANA timezone (e.g. America/New_York, Europe/Kyiv, UTC)
        #[arg(long)]
        timezone: Option<String>,

        /// Enable or disable automatic NTP time synchronization (true or false)
        #[arg(long)]
        ntp: Option<bool>,

        /// Trigger an immediate NTP synchronization via systemd-timesyncd
        #[arg(long)]
        sync_now: bool,

        /// Set manual local system date & time ('YYYY-MM-DD HH:MM:SS' or 'YYYY-MM-DD HH:MM')
        #[arg(long)]
        set_time: Option<String>,

        /// Store local time in hardware RTC (true for Windows dual-boot, false for UTC)
        #[arg(long)]
        local_rtc: Option<bool>,
    },

    /// Headless Wayfire workspace layout, switching, Expo overview, vswipe, and indicator configuration
    Workspaces {
        /// Plan mutations without modifying wayfire.ini
        #[arg(long)]
        dry_run: bool,

        /// Print current workspace grid layout, switching, overview, and gesture settings
        #[arg(long)]
        list: bool,

        /// Emit machine-readable JSON output (with --list)
        #[arg(long)]
        json: bool,

        /// Override horizontal workspace count (core.vwidth, 1 to 10)
        #[arg(long)]
        columns: Option<i32>,

        /// Override vertical workspace count (core.vheight, 1 to 10)
        #[arg(long)]
        rows: Option<i32>,

        /// Override wraparound mode (false/off, true/grid, on_end/continuous)
        #[arg(long)]
        wraparound: Option<String>,

        /// Override workspace switch animation duration in milliseconds (0 to 1000)
        #[arg(long)]
        switch_duration: Option<i32>,

        /// Override gap between workspaces during switch slide in pixels (0 to 100)
        #[arg(long)]
        switch_gap: Option<i32>,

        /// Enable or disable switching workspace when dragging a window to the screen edge
        #[arg(long)]
        edge_drag: Option<bool>,

        /// Override drag-window-to-edge hold delay in milliseconds (0 to 1500)
        #[arg(long)]
        edge_delay: Option<i32>,

        /// Enable or disable the workspace selector dock inside Window Overview (Super + Tab)
        #[arg(long)]
        overview_selector: Option<bool>,

        /// Override Window Overview (Super + Tab) workspace selector screen position (top_left, top, top_right, left, right, bottom_left, bottom, bottom_right)
        #[arg(long)]
        overview_selector_position: Option<String>,

        /// Override Expo overview zoom animation duration in milliseconds (0 to 1000)
        #[arg(long)]
        expo_duration: Option<i32>,

        /// Override Expo tile spacing in pixels (0 to 60)
        #[arg(long)]
        expo_offset: Option<i32>,

        /// Override Expo inactive workspace brightness (0.0 to 1.0)
        #[arg(long)]
        expo_brightness: Option<f64>,

        /// Enable or disable keyboard navigation inside Expo overview (true or false)
        #[arg(long)]
        expo_keyboard: Option<bool>,

        /// Enable or disable multi-finger touchpad workspace swipe plugin (vswipe)
        #[arg(long)]
        vswipe: Option<bool>,

        /// Override touchpad swipe finger count (3 or 4)
        #[arg(long)]
        vswipe_fingers: Option<i32>,

        /// Enable or disable smooth 1:1 touchpad swipe transition (true or false)
        #[arg(long)]
        vswipe_smooth: Option<bool>,

        /// Enable or disable diagonal / multi-workspace free swipe movement (true or false)
        #[arg(long)]
        vswipe_free: Option<bool>,

        /// Enable or disable on-screen workspace name indicator on switch (workspace-names plugin)
        #[arg(long)]
        osd: Option<bool>,

        /// Override workspace indicator screen position (top_left, top_center, center, bottom_center, ...)
        #[arg(long)]
        osd_position: Option<String>,

        /// Override workspace indicator display duration in milliseconds (100 to 3000)
        #[arg(long)]
        osd_duration: Option<i32>,
    },

    /// Headless PipeWire / PulseAudio device, volume, balance, profile, and sound preference control
    Sound {
        /// Plan mutations without modifying sound.ini, GTK configs, or live PipeWire state
        #[arg(long)]
        dry_run: bool,

        /// List audio server status, output/input devices, hardware cards, and active app streams
        #[arg(long)]
        list: bool,

        /// Emit machine-readable JSON output (with --list)
        #[arg(long)]
        json: bool,

        /// Set default output device by index, PulseAudio name, or description substring
        #[arg(long)]
        output: Option<String>,

        /// Set default input (microphone) device by index, PulseAudio name, or description substring
        #[arg(long)]
        input: Option<String>,

        /// Set default output volume percentage (0 to 150)
        #[arg(long)]
        volume: Option<u32>,

        /// Mute or unmute default output device (true or false)
        #[arg(long)]
        mute: Option<bool>,

        /// Set default output left/right balance (-1.0 to 1.0)
        #[arg(long, allow_hyphen_values = true)]
        balance: Option<f64>,

        /// Set default input (microphone) volume percentage (0 to 150)
        #[arg(long)]
        mic_volume: Option<u32>,

        /// Mute or unmute default input (microphone) device (true or false)
        #[arg(long)]
        mic_mute: Option<bool>,

        /// Set an audio card's active profile using `<card_index>:<profile_name>`
        #[arg(long)]
        card_profile: Option<String>,

        /// Enable or disable Over-Amplification up to 150% (true or false)
        #[arg(long)]
        over_amplification: Option<bool>,

        /// Show or hide output monitor loopback sources in Input Devices (true or false)
        #[arg(long)]
        show_monitors: Option<bool>,

        /// Enable or disable system alert sounds (true or false)
        #[arg(long)]
        event_sounds: Option<bool>,

        /// Run structured audio stack diagnostics (PipeWire, WirePlumber, router, rtkit, RNNoise, quantum)
        #[arg(long)]
        diagnose: bool,

        /// Query live kanso-audio-router daemon and virtual route status
        #[arg(long)]
        routing_status: bool,

        /// Trigger live kanso-audio-router configuration reconciliation without restarting PipeWire
        #[arg(long)]
        reload_routing: bool,

        /// Clear stuck WirePlumber saved state and reload wireplumber.service
        #[arg(long)]
        reset_audio_state: bool,

        /// Switch an output sink's physical port using `<sink_idx>:<port_name>`
        #[arg(long)]
        sink_port: Option<String>,

        /// Switch an input source's physical port using `<source_idx>:<port_name>`
        #[arg(long)]
        source_port: Option<String>,

        /// Move an active playback stream to another output using `<stream_idx>:<sink_idx>`
        #[arg(long)]
        move_stream: Option<String>,

        /// Set card port latency offset in microseconds using `<card_idx>:<port_name>:<usec>`
        #[arg(long, allow_hyphen_values = true)]
        latency: Option<String>,
    },

    /// Inspect Bluetooth adapters and devices, or run the session tray and pairing agent
    Bluetooth {
        /// List adapters, devices, batteries and controller input readiness (default)
        #[arg(long, conflicts_with = "applet")]
        list: bool,
        /// Emit machine-readable JSON
        #[arg(long, conflicts_with = "applet")]
        json: bool,
        /// Run the graphical Bluetooth session service
        #[arg(long)]
        applet: bool,
    },

    /// Headless external drive automount, Quick Removal, and pinned-drive inspection / mutations
    Storage {
        /// Plan mutations without modifying storage.ini or reloading kanso-automount.service
        #[arg(long)]
        dry_run: bool,

        /// List discovered external, secondary internal, and pinned drives
        #[arg(long)]
        list: bool,

        /// Show current automount, Quick Removal, service, and pin summary
        #[arg(long)]
        status: bool,

        /// Emit machine-readable JSON output for --list or --status
        #[arg(long)]
        json: bool,

        /// Enable or disable automatic mounting of external drives on login and hotplug (true or false)
        #[arg(long)]
        auto_mount: Option<bool>,

        /// Enable or disable Windows-like Quick Removal write policy (true or false)
        #[arg(long)]
        quick_removal: Option<bool>,
    },

    /// Headless notification banner, screenshot paste-dismiss, DND, and history preferences
    Notifications {
        /// Plan mutations without modifying notifications.json or reloading kanso-notifications
        #[arg(long)]
        dry_run: bool,

        /// Show current notification preferences
        #[arg(long)]
        status: bool,

        /// Emit machine-readable JSON output for --status
        #[arg(long)]
        json: bool,

        /// Automatically dismiss the floating Kanso Screenshot toast when pasted (true or false)
        #[arg(long)]
        dismiss_screenshot_toast_on_paste: Option<bool>,

        /// Floating toast corner (bottom_right, top_right, bottom_left, top_left)
        #[arg(long)]
        toast_corner: Option<String>,

        /// Maximum simultaneous floating banners (1 to 8)
        #[arg(long)]
        max_visible_toasts: Option<usize>,

        /// Default duration in seconds for normal banners (2 to 30)
        #[arg(long)]
        timeout_seconds: Option<u32>,

        /// Show floating banners on the focused monitor (true or false)
        #[arg(long)]
        follow_focused_monitor: Option<bool>,

        /// Pause non-critical popups while fullscreen (true or false)
        #[arg(long)]
        auto_dnd_fullscreen: Option<bool>,

        /// Pause non-critical popups while screen sharing (true or false)
        #[arg(long)]
        auto_dnd_screen_share: Option<bool>,

        /// Allow critical alerts while Do Not Disturb is active (true or false)
        #[arg(long)]
        critical_bypasses_dnd: Option<bool>,

        /// Persist active notification history across logins (true or false)
        #[arg(long)]
        persist_history: Option<bool>,

        /// Enable in-memory Session Archive (true or false)
        #[arg(long)]
        archive_enabled: Option<bool>,
    },

    /// Event-driven Wayfire IPC daemon keeping the focused window at 100% and dimming unfocused windows
    WatchOpacity,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let paths = match &cli.home {
        Some(h) => KansoPaths::new(h, "/"),
        None => KansoPaths::from_env(),
    };

    // Handle daemon control & headless subcommands BEFORE initializing GTK so CLI commands
    // succeed with no DISPLAY / WAYLAND_DISPLAY and instant IPC commands skip GTK init entirely.
    if let Some(cmd) = cli.command {
        return match cmd {
            Commands::Daemon {
                show_on_start,
                page,
            } => window::launch_gui(
                paths,
                LaunchOptions {
                    daemon_mode: true,
                    initial: show_on_start.then(|| ActivateRequest::show(page.or(cli.page))),
                },
            ),
            Commands::Hide => {
                let _ = send_instance_command(
                    &paths,
                    &ActivateRequest::hide(),
                    Duration::from_millis(1500),
                );
                ExitCode::SUCCESS
            }
            Commands::Reload => {
                let _ = send_instance_command(
                    &paths,
                    &ActivateRequest::reload(),
                    Duration::from_millis(500),
                );
                ExitCode::SUCCESS
            }
            Commands::Status { json } => run_status_cli(&paths, json),
            Commands::Quit => {
                let _ = send_instance_command(
                    &paths,
                    &ActivateRequest::quit(),
                    Duration::from_millis(1500),
                );
                ExitCode::SUCCESS
            }
            Commands::Theme {
                mode,
                status,
                dry_run,
            } => run_theme_cli(&paths, mode, status, dry_run),
            Commands::Appearance {
                dry_run,
                preset,
                window_opacity,
                surface_opacity,
                inner_opacity,
                accent_color,
                accent_from_wallpaper,
                list_wallpaper_colors,
                accent_both,
                folder_color,
                outline,
                outline_color,
                outline_opacity,
                outline_both,
                shell_outline,
                shell_outline_follow_window,
                shell_outline_color,
                shell_outline_opacity,
                shell_outline_both,
                bevel,
                bevel_color,
                bevel_opacity,
                bevel_both,
                corner_radius,
                skip_csd_rounded_corners,
                mode,
                ui_font,
                ui_size,
                mono_font,
                mono_size,
            } => run_appearance_cli(
                &paths,
                AppearanceCliArgs {
                    dry_run,
                    preset,
                    window_opacity,
                    surface_opacity,
                    inner_opacity,
                    accent_color,
                    accent_from_wallpaper,
                    list_wallpaper_colors,
                    accent_both,
                    folder_color,
                    outline,
                    outline_color,
                    outline_opacity,
                    outline_both,
                    shell_outline,
                    shell_outline_follow_window,
                    shell_outline_color,
                    shell_outline_opacity,
                    shell_outline_both,
                    bevel,
                    bevel_color,
                    bevel_opacity,
                    bevel_both,
                    corner_radius,
                    skip_csd_rounded_corners,
                    mode,
                    ui_font,
                    ui_size,
                    mono_font,
                    mono_size,
                },
            ),
            Commands::Fonts {
                dry_run,
                ui_font,
                ui_size,
                mono_font,
                mono_size,
                preset,
                subpixel,
                stem_weight,
            } => run_fonts_cli(
                &paths,
                dry_run,
                ui_font,
                ui_size,
                mono_font,
                mono_size,
                preset,
                subpixel,
                stem_weight,
            ),
            Commands::Updates { check, json } => {
                if !check {
                    eprintln!("kanso-settings updates: pass --check for headless update verification, or run `kanso-settings --page updates` for GUI.");
                    return ExitCode::from(2);
                }
                run_updates_cli(&paths, json)
            }
            Commands::Input {
                dry_run,
                mouse_speed,
                mouse_accel,
                mouse_scroll,
                primary_selection,
                middle_click_autoscroll,
            } => run_input_cli(
                &paths,
                dry_run,
                mouse_speed,
                mouse_accel,
                mouse_scroll,
                primary_selection,
                middle_click_autoscroll,
            ),
            Commands::Taskbar {
                dry_run,
                no_restart,
                edge,
                locked,
                thickness,
                layer,
                auto_hide,
                preview_size,
                app_spacing,
                overflow,
            } => run_taskbar_cli(
                &paths,
                dry_run,
                !no_restart,
                edge,
                locked,
                thickness,
                layer,
                auto_hide,
                preview_size,
                app_spacing,
                overflow,
            ),
            Commands::Displays {
                list,
                json,
                dry_run,
                auto_scale,
                list_app_scales,
                set_app_scale,
                remove_app_scale,
            } => run_displays_cli(
                &paths,
                list,
                json,
                dry_run,
                auto_scale,
                list_app_scales,
                set_app_scale,
                remove_app_scale,
            ),
            Commands::Language {
                dry_run,
                list,
                json,
                display,
                formats,
                measurement,
                paper,
                layouts,
                shortcut,
                switch_on_release,
                next_layout,
                prev_layout,
            } => run_language_cli(
                &paths,
                dry_run,
                list,
                json,
                display,
                formats,
                measurement,
                paper,
                layouts,
                shortcut,
                switch_on_release,
                next_layout,
                prev_layout,
            ),
            Commands::Time {
                dry_run,
                status,
                list_timezones,
                search,
                json,
                timezone,
                ntp,
                sync_now,
                set_time,
                local_rtc,
            } => run_time_cli(
                &paths,
                dry_run,
                status,
                list_timezones,
                search,
                json,
                timezone,
                ntp,
                sync_now,
                set_time,
                local_rtc,
            ),
            Commands::Workspaces {
                dry_run,
                list,
                json,
                columns,
                rows,
                wraparound,
                switch_duration,
                switch_gap,
                edge_drag,
                edge_delay,
                overview_selector,
                overview_selector_position,
                expo_duration,
                expo_offset,
                expo_brightness,
                expo_keyboard,
                vswipe,
                vswipe_fingers,
                vswipe_smooth,
                vswipe_free,
                osd,
                osd_position,
                osd_duration,
            } => run_workspaces_cli(
                &paths,
                dry_run,
                list,
                json,
                columns,
                rows,
                wraparound,
                switch_duration,
                switch_gap,
                edge_drag,
                edge_delay,
                overview_selector,
                overview_selector_position,
                expo_duration,
                expo_offset,
                expo_brightness,
                expo_keyboard,
                vswipe,
                vswipe_fingers,
                vswipe_smooth,
                vswipe_free,
                osd,
                osd_position,
                osd_duration,
            ),
            Commands::Sound {
                dry_run,
                list,
                json,
                output,
                input,
                volume,
                mute,
                balance,
                mic_volume,
                mic_mute,
                card_profile,
                over_amplification,
                show_monitors,
                event_sounds,
                diagnose,
                routing_status,
                reload_routing,
                reset_audio_state,
                sink_port,
                source_port,
                move_stream,
                latency,
            } => run_sound_cli(
                &paths,
                dry_run,
                list,
                json,
                output,
                input,
                volume,
                mute,
                balance,
                mic_volume,
                mic_mute,
                card_profile,
                over_amplification,
                show_monitors,
                event_sounds,
                diagnose,
                routing_status,
                reload_routing,
                reset_audio_state,
                sink_port,
                source_port,
                move_stream,
                latency,
            ),
            Commands::Bluetooth { applet, json, .. } => bluetooth::run(applet, json),
            Commands::Storage {
                dry_run,
                list,
                status,
                json,
                auto_mount,
                quick_removal,
            } => run_storage_cli(
                &paths,
                dry_run,
                list,
                status,
                json,
                auto_mount,
                quick_removal,
            ),
            Commands::Notifications {
                dry_run,
                status,
                json,
                dismiss_screenshot_toast_on_paste,
                toast_corner,
                max_visible_toasts,
                timeout_seconds,
                follow_focused_monitor,
                auto_dnd_fullscreen,
                auto_dnd_screen_share,
                critical_bypasses_dnd,
                persist_history,
                archive_enabled,
            } => run_notifications_cli(
                &paths,
                NotificationsCliArgs {
                    dry_run,
                    status,
                    json,
                    dismiss_screenshot_toast_on_paste,
                    toast_corner,
                    max_visible_toasts,
                    timeout_seconds,
                    follow_focused_monitor,
                    auto_dnd_fullscreen,
                    auto_dnd_screen_share,
                    critical_bypasses_dnd,
                    persist_history,
                    archive_enabled,
                },
            ),
            Commands::WatchOpacity => match run_opacity_watcher(&paths) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("kanso-settings watch-opacity error: {err}");
                    ExitCode::FAILURE
                }
            },
        };
    }

    if cli.check {
        return run_headless_check(&paths);
    }

    let request = if let Some(image) = cli.set_wallpaper {
        match std::path::absolute(image) {
            Ok(path) => ActivateRequest::set_wallpaper(path),
            Err(err) => {
                eprintln!("Invalid wallpaper path: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        ActivateRequest::show(cli.page)
    };

    if cli.no_daemon {
        return window::launch_gui(
            paths,
            LaunchOptions {
                daemon_mode: false,
                initial: Some(request),
            },
        );
    }

    show_or_autostart_daemon(&paths, cli.home.as_ref(), request)
}

/// Instant open path: asks an already-running `kanso-settings daemon` to unhide/focus over
/// its Unix socket (~2–5 ms, zero GTK initialization). If no daemon is running yet, spawns
/// `kanso-settings daemon` detached and presents the window as soon as its socket comes up.
fn show_or_autostart_daemon(
    paths: &KansoPaths,
    home_override: Option<&PathBuf>,
    req: ActivateRequest,
) -> ExitCode {
    if let Ok(resp) = send_instance_command(paths, &req, Duration::from_secs(2)) {
        if resp.ok {
            return ExitCode::SUCCESS;
        }
    }

    if let Ok(exe) = env::current_exe() {
        let mut args = Vec::new();
        if let Some(home) = home_override {
            args.push("--home".to_string());
            args.push(home.to_string_lossy().into_owned());
        }
        args.push("daemon".to_string());

        if spawn_detached_daemon(&exe, &args).is_ok() {
            let deadline = Instant::now() + Duration::from_millis(2500);
            while Instant::now() < deadline {
                thread::sleep(Duration::from_millis(15));
                if let Ok(resp) = send_instance_command(paths, &req, Duration::from_millis(500)) {
                    if resp.ok {
                        return ExitCode::SUCCESS;
                    }
                }
            }
        }
    }

    // Fallback: run directly in-process if detached daemon spawn/handshake did not complete.
    window::launch_gui(
        paths.clone(),
        LaunchOptions {
            daemon_mode: true,
            initial: Some(req),
        },
    )
}

fn notify_daemon_reload_if_live(paths: &KansoPaths, dry_run: bool) {
    if !dry_run && paths.is_live_home() {
        let _ = send_instance_command(
            paths,
            &ActivateRequest::reload(),
            Duration::from_millis(150),
        );
    }
}

fn run_status_cli(paths: &KansoPaths, json: bool) -> ExitCode {
    let sock = paths.instance_socket();
    match send_instance_command(
        paths,
        &ActivateRequest::status(),
        Duration::from_millis(500),
    ) {
        Ok(resp) if resp.ok => {
            let visible = resp.visible.unwrap_or(false);
            let page = resp.active_page.as_deref().unwrap_or("appearance");
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "running": true,
                        "visible": visible,
                        "active_page": page,
                        "socket": sock,
                    }))
                    .unwrap_or_default()
                );
            } else {
                println!(
                    "running=true visible={visible} active_page={page} socket={}",
                    sock.display()
                );
            }
            ExitCode::SUCCESS
        }
        _ => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "running": false,
                        "visible": false,
                        "socket": sock,
                    }))
                    .unwrap_or_default()
                );
            } else {
                println!("running=false visible=false socket={}", sock.display());
            }
            ExitCode::SUCCESS
        }
    }
}

struct AppearanceCliArgs {
    dry_run: bool,
    preset: Option<String>,
    window_opacity: Option<f64>,
    surface_opacity: Option<f64>,
    inner_opacity: Option<f64>,
    accent_color: Option<String>,
    accent_from_wallpaper: Option<String>,
    list_wallpaper_colors: bool,
    accent_both: Option<bool>,
    folder_color: Option<String>,
    outline: Option<bool>,
    outline_color: Option<String>,
    outline_opacity: Option<f64>,
    outline_both: Option<bool>,
    shell_outline: Option<bool>,
    shell_outline_follow_window: Option<bool>,
    shell_outline_color: Option<String>,
    shell_outline_opacity: Option<f64>,
    shell_outline_both: Option<bool>,
    bevel: Option<bool>,
    bevel_color: Option<String>,
    bevel_opacity: Option<f64>,
    bevel_both: Option<bool>,
    corner_radius: Option<i32>,
    skip_csd_rounded_corners: Option<bool>,
    mode: Option<String>,
    ui_font: Option<String>,
    ui_size: Option<f64>,
    mono_font: Option<String>,
    mono_size: Option<f64>,
}

fn run_theme_cli(
    paths: &KansoPaths,
    mode: Option<String>,
    status: bool,
    dry_run: bool,
) -> ExitCode {
    let current = read_theme_mode(paths);
    if status {
        println!("{}", current.as_str());
        return ExitCode::SUCCESS;
    }

    let target = match mode {
        Some(raw) => match ThemeMode::parse(&raw) {
            Some(parsed) => parsed,
            None => {
                eprintln!("error: invalid --mode '{raw}' (expected 'dark' or 'light')");
                return ExitCode::from(2);
            }
        },
        None => match current {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        },
    };

    match switch_theme_mode(paths, target, dry_run) {
        Ok(actions) => {
            for line in actions {
                println!("{line}");
            }
            println!(
                "[PASS] Kanso theme mode: {} -> {}{}",
                current.as_str(),
                target.as_str(),
                if dry_run { " (dry-run)" } else { "" }
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error switching theme mode: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run_appearance_cli(paths: &KansoPaths, args: AppearanceCliArgs) -> ExitCode {
    let AppearanceCliArgs {
        dry_run,
        preset,
        window_opacity,
        surface_opacity,
        inner_opacity,
        accent_color,
        accent_from_wallpaper,
        list_wallpaper_colors,
        accent_both,
        folder_color,
        outline,
        outline_color,
        outline_opacity,
        outline_both,
        shell_outline,
        shell_outline_follow_window,
        shell_outline_color,
        shell_outline_opacity,
        shell_outline_both,
        bevel,
        bevel_color,
        bevel_opacity,
        bevel_both,
        corner_radius,
        skip_csd_rounded_corners,
        mode,
        ui_font,
        ui_size,
        mono_font,
        mono_size,
    } = args;
    let mut actions = Vec::new();
    let mut acrylic = load_acrylic_config(paths);
    let mut mode_switch = false;

    if let Some(mode_str) = mode {
        let Some(target_mode) = ThemeMode::parse(&mode_str) else {
            eprintln!("error: invalid --mode '{mode_str}' (expected 'dark' or 'light')");
            return ExitCode::from(2);
        };
        acrylic.mode = target_mode;
        mode_switch = true;
    }

    if let Some(preset_str) = preset {
        let Some(p) = AcrylicPreset::parse(&preset_str) else {
            eprintln!(
                "error: invalid --preset '{preset_str}' (expected subtle, standard, or performance)"
            );
            return ExitCode::from(2);
        };
        acrylic.apply_preset(p);
    }
    if let Some(op) = window_opacity {
        acrylic.window_opacity = op.clamp(0.40, 1.00);
    }
    if let Some(op) = surface_opacity {
        acrylic.active_material_mut().surface_opacity = op.clamp(0.00, 1.00);
    }
    if let Some(op) = inner_opacity {
        acrylic.active_material_mut().inner_surface_opacity = op.clamp(0.00, 1.00);
    }
    if list_wallpaper_colors {
        let wp_path = read_current_wallpaper(paths);
        let samples = match pages::color_picker::decode_wallpaper_samples(&wp_path) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("error reading wallpaper {}: {err}", wp_path.display());
                return ExitCode::FAILURE;
            }
        };
        println!(
            "Wallpaper: {} (mode={})",
            wp_path.display(),
            acrylic.mode.as_str()
        );
        for algo in PaletteAlgorithm::ALL {
            let swatches =
                extract_palette_from_rgb(&samples, algo, acrylic.mode, DEFAULT_MAX_SWATCHES);
            let formatted: Vec<String> = swatches
                .iter()
                .map(|s| format!("{} ({})", s.color.to_hex_upper(), s.label))
                .collect();
            println!(
                "  {:14} [{}]: {}",
                algo.name(),
                algo.id(),
                formatted.join(", ")
            );
        }
        return ExitCode::SUCCESS;
    }

    if let Some(both) = accent_both {
        acrylic.set_accent_same_for_both(both);
    }
    if let Some(algo_str) = accent_from_wallpaper {
        let Some(algo) = PaletteAlgorithm::parse(&algo_str) else {
            eprintln!(
                "error: invalid --accent-from-wallpaper '{algo_str}' (expected material-you, vibrant, kmeans, median-cut, octree, or chroma-peaks)"
            );
            return ExitCode::from(2);
        };
        let wp_path = read_current_wallpaper(paths);
        let samples = match pages::color_picker::decode_wallpaper_samples(&wp_path) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("error reading wallpaper {}: {err}", wp_path.display());
                return ExitCode::FAILURE;
            }
        };
        let swatches = extract_palette_from_rgb(&samples, algo, acrylic.mode, DEFAULT_MAX_SWATCHES);
        let Some(top) = swatches.first() else {
            eprintln!(
                "error: could not extract any colors from {}",
                wp_path.display()
            );
            return ExitCode::FAILURE;
        };
        acrylic.set_active_accent(top.color);
        actions.push(format!(
            "[WALLPAPER-ACCENT] {} ({}) -> {} ({})",
            algo.name(),
            wp_path.display(),
            top.color.to_hex_upper(),
            top.label
        ));
    }
    if let Some(accent_str) = accent_color {
        if let Some(preset_accent) = AccentPreset::parse(&accent_str) {
            acrylic.apply_accent_preset(preset_accent);
        } else if let Some(c) = RgbaColor::from_hex_str(&accent_str)
            .or_else(|| RgbaColor::from_wayfire_str(&accent_str))
        {
            acrylic.set_active_accent(c);
        } else {
            eprintln!(
                "error: invalid --accent-color '{accent_str}' (expected preset name or #rrggbb)"
            );
            return ExitCode::from(2);
        }
    }
    if let Some(fc_str) = folder_color {
        let Some(fc) = FolderColor::parse(&fc_str) else {
            eprintln!("error: invalid --folder-color '{fc_str}' (expected 'accent' or 'gray')");
            return ExitCode::from(2);
        };
        acrylic.folder_color = fc;
    }
    if let Some(enabled) = outline {
        acrylic.outline_enabled = enabled;
    }
    if let Some(both) = outline_both {
        acrylic.set_outline_same_for_both(both);
    }
    if let Some(col_str) = outline_color {
        if let Some(c) =
            RgbaColor::from_hex_str(&col_str).or_else(|| RgbaColor::from_wayfire_str(&col_str))
        {
            acrylic.set_active_outline_color(c);
        } else {
            eprintln!(
                "error: invalid --outline-color '{col_str}' (expected #rrggbb or Wayfire float RGB)"
            );
            return ExitCode::from(2);
        }
    }
    if let Some(op) = outline_opacity {
        acrylic.set_active_outline_opacity(op);
    }
    if let Some(enabled) = shell_outline {
        acrylic.shell_outline_enabled = enabled;
    }
    if let Some(follow) = shell_outline_follow_window {
        acrylic.shell_outline_follow_window = follow;
    }
    if let Some(both) = shell_outline_both {
        acrylic.set_shell_outline_same_for_both(both);
    }
    if let Some(col_str) = shell_outline_color {
        if let Some(c) =
            RgbaColor::from_hex_str(&col_str).or_else(|| RgbaColor::from_wayfire_str(&col_str))
        {
            acrylic.set_active_shell_outline_color(c);
        } else {
            eprintln!(
                "error: invalid --shell-outline-color '{col_str}' (expected #rrggbb or Wayfire float RGB)"
            );
            return ExitCode::from(2);
        }
    }
    if let Some(op) = shell_outline_opacity {
        acrylic.set_active_shell_outline_opacity(op);
    }
    if let Some(enabled) = bevel {
        acrylic.bevel_enabled = enabled;
    }
    if let Some(both) = bevel_both {
        acrylic.set_bevel_same_for_both(both);
    }
    if let Some(col_str) = bevel_color {
        if let Some(c) =
            RgbaColor::from_hex_str(&col_str).or_else(|| RgbaColor::from_wayfire_str(&col_str))
        {
            acrylic.set_active_bevel_color(c);
        } else {
            eprintln!(
                "error: invalid --bevel-color '{col_str}' (expected #rrggbb or Wayfire float RGB)"
            );
            return ExitCode::from(2);
        }
    }
    if let Some(op) = bevel_opacity {
        acrylic.set_active_bevel_opacity(op);
    }
    if let Some(radius) = corner_radius {
        acrylic.corner_radius = radius.clamp(0, 20);
    }
    if let Some(skip_csd) = skip_csd_rounded_corners {
        acrylic.skip_csd_rounded_corners = skip_csd;
    }

    match apply_acrylic_config_with_mode_switch(paths, &acrylic, mode_switch, dry_run) {
        Ok(lines) => actions.extend(lines),
        Err(err) => {
            eprintln!("error applying Acrylic config: {err}");
            return ExitCode::FAILURE;
        }
    }

    let mut fonts = load_font_config(paths);
    let mut touch_fonts = dry_run;
    if let Some(f) = ui_font {
        fonts.ui_family = f;
        touch_fonts = true;
    }
    if let Some(s) = ui_size {
        fonts.ui_size = s;
        touch_fonts = true;
    }
    if let Some(f) = mono_font {
        fonts.mono_family = f;
        touch_fonts = true;
    }
    if let Some(s) = mono_size {
        fonts.mono_size = s;
        touch_fonts = true;
    }
    if touch_fonts {
        match apply_font_config(paths, &fonts, dry_run) {
            Ok(lines) => actions.extend(lines),
            Err(err) => {
                eprintln!("error applying font config: {err}");
                return ExitCode::FAILURE;
            }
        }
    }

    notify_daemon_reload_if_live(paths, dry_run);

    for line in actions {
        println!("{line}");
    }
    let active_mat = acrylic.active_material();
    println!(
        "[PASS] kanso-settings appearance {} (mode={}, accent={}, accent_dark={}, accent_light={}, accent_both={}, skip_csd_rounded_corners={}, outline={}@{}/{:.2}, bevel={}@{}/{:.2}, window_opacity={:.2}, surface_opacity={:.2}, inner_opacity={:.2}, blur_offset={:.2}, noise={:.3}, ui_font='{} {:.0}')",
        if dry_run { "dry-run" } else { "applied" },
        acrylic.mode.as_str(),
        acrylic.active_accent().to_hex(),
        acrylic.accent_dark.to_hex(),
        acrylic.accent_light.to_hex(),
        acrylic.accent_same_for_both,
        acrylic.skip_csd_rounded_corners,
        acrylic.outline_enabled,
        acrylic.active_outline().to_hex(),
        acrylic.active_outline().a,
        acrylic.bevel_enabled,
        acrylic.active_bevel().to_hex(),
        acrylic.active_bevel().a,
        acrylic.window_opacity,
        active_mat.surface_opacity,
        active_mat.inner_surface_opacity,
        active_mat.kawase_offset,
        active_mat.noise_strength,
        fonts.ui_family,
        fonts.ui_size
    );
    ExitCode::SUCCESS
}

#[allow(clippy::too_many_arguments)]
fn run_fonts_cli(
    paths: &KansoPaths,
    dry_run: bool,
    ui_font: Option<String>,
    ui_size: Option<f64>,
    mono_font: Option<String>,
    mono_size: Option<f64>,
    preset: Option<String>,
    subpixel: Option<String>,
    stem_weight: Option<String>,
) -> ExitCode {
    let mut fonts = load_font_config(paths);
    if let Some(f) = ui_font {
        fonts.ui_family = f;
    }
    if let Some(s) = ui_size {
        fonts.ui_size = s;
    }
    if let Some(f) = mono_font {
        fonts.mono_family = f;
    }
    if let Some(s) = mono_size {
        fonts.mono_size = s;
    }
    if let Some(preset_str) = preset {
        let Some(p) = FontRenderingPreset::parse(&preset_str) else {
            eprintln!(
                "error: invalid --preset '{preset_str}' (expected smooth, windows, crisp, soft, or classic)"
            );
            return ExitCode::from(2);
        };
        fonts.rendering_preset = p;
        if stem_weight.is_none() {
            fonts.stem_weight = p.default_stem_weight();
        }
    }
    if let Some(sub_str) = subpixel {
        let Some(mode) = SubpixelMode::parse(&sub_str) else {
            eprintln!("error: invalid --subpixel '{sub_str}' (expected rgb, grayscale, or bgr)");
            return ExitCode::from(2);
        };
        fonts.subpixel_mode = mode;
    }
    if let Some(weight_str) = stem_weight {
        let Some(w) = StemWeight::parse(&weight_str) else {
            eprintln!(
                "error: invalid --stem-weight '{weight_str}' (expected default, balanced, or strong)"
            );
            return ExitCode::from(2);
        };
        fonts.stem_weight = w;
    }

    let actions = match apply_font_config(paths, &fonts, dry_run) {
        Ok(lines) => lines,
        Err(err) => {
            eprintln!("error applying font config: {err}");
            return ExitCode::FAILURE;
        }
    };

    notify_daemon_reload_if_live(paths, dry_run);

    for line in actions {
        println!("{line}");
    }
    println!(
        "[PASS] kanso-settings fonts {} (ui_font='{} {:.0}', mono_font='{} {:.1}', preset={}, subpixel={}, stem_weight={}, freetype='{}')",
        if dry_run { "dry-run" } else { "applied" },
        fonts.ui_family,
        fonts.ui_size,
        fonts.mono_family,
        fonts.mono_size,
        fonts.rendering_preset.as_str(),
        fonts.subpixel_mode.as_str(),
        fonts.stem_weight.as_str(),
        fonts.freetype_properties()
    );
    ExitCode::SUCCESS
}

fn run_updates_cli(paths: &KansoPaths, json: bool) -> ExitCode {
    let report = run_update_check(paths);
    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(s) => println!("{s}"),
            Err(err) => {
                eprintln!("error serializing report: {err}");
                return ExitCode::FAILURE;
            }
        }
        return ExitCode::SUCCESS;
    }

    println!("OS:             {}", report.os_name);
    println!(
        "Snapshot Date:  {}",
        report.snapshot_date.as_deref().unwrap_or("unknown")
    );
    println!(
        "Repo Priority:  {} ({})",
        if report.kanso_above_extra {
            "PASS ([kanso] above [extra])"
        } else {
            "WARN ([kanso] not above [extra])"
        },
        report.repo_order.join(" -> ")
    );
    println!(
        "Root Free (/):  {:.2} GiB / {:.2} GiB [{}]",
        report.space.root.avail_gib(),
        report.space.root.total_gib(),
        if report.space.root.ok { "OK" } else { "LOW" }
    );
    if let Some(esp) = &report.space.esp {
        println!(
            "ESP Free ({}): {:.0} MiB / {:.0} MiB [{}]",
            esp.mount_point,
            esp.avail_mib(),
            esp.total_bytes as f64 / (1024.0 * 1024.0),
            if esp.ok { "OK" } else { "LOW" }
        );
    }
    println!("Check Method:   {}", report.check_method);
    println!("Pending Count:  {}", report.pending.len());
    if report.reboot_required {
        println!("Reboot Needed:  YES (kernel / NVIDIA / Wayfire / core library update)");
    }
    if report.keyring_update_needed {
        println!("Keyring Update: YES");
    }
    for pkg in &report.pending {
        let mut tags = Vec::new();
        if pkg.requires_reboot {
            tags.push("reboot");
        }
        if pkg.is_keyring {
            tags.push("keyring");
        }
        let suffix = if tags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", tags.join(", "))
        };
        println!(
            "  - {} {} -> {}{}",
            pkg.name, pkg.old_version, pkg.new_version, suffix
        );
    }
    for warn in &report.warnings {
        println!("[WARN] {warn}");
    }
    ExitCode::SUCCESS
}

fn run_input_cli(
    paths: &KansoPaths,
    dry_run: bool,
    mouse_speed: Option<f64>,
    mouse_accel: Option<String>,
    mouse_scroll: Option<f64>,
    primary_selection: Option<bool>,
    middle_click_autoscroll: Option<bool>,
) -> ExitCode {
    let mut cfg = load_input_config(paths);
    if let Some(speed) = mouse_speed {
        cfg.mouse_cursor_speed = speed;
    }
    if let Some(accel_str) = mouse_accel {
        let Some(curve) = MouseAccelCurve::parse(&accel_str) else {
            eprintln!(
                "error: invalid --mouse-accel '{accel_str}' (expected flat, adaptive, linear-ramp, or progressive)"
            );
            return ExitCode::from(2);
        };
        cfg.mouse_accel_profile = curve;
    }
    if let Some(scroll) = mouse_scroll {
        cfg.mouse_scroll_speed = scroll;
    }
    if let Some(primary) = primary_selection {
        cfg.primary_selection = primary;
    }
    if let Some(autoscroll) = middle_click_autoscroll {
        cfg.middle_click_autoscroll = autoscroll;
    }

    match apply_input_config(paths, &cfg, dry_run) {
        Ok(actions) => {
            notify_daemon_reload_if_live(paths, dry_run);
            for line in actions {
                println!("{line}");
            }
            println!(
                "[PASS] kanso-settings input {} (mouse_speed={:+.2}, accel={}, scroll={:.2}x, primary_selection={}, middle_click_autoscroll={})",
                if dry_run { "dry-run" } else { "applied" },
                cfg.mouse_cursor_speed,
                cfg.mouse_accel_profile.as_str(),
                cfg.mouse_scroll_speed,
                cfg.primary_selection,
                cfg.middle_click_autoscroll
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error applying input config: {err}");
            ExitCode::FAILURE
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_taskbar_cli(
    paths: &KansoPaths,
    dry_run: bool,
    restart: bool,
    edge: Option<String>,
    locked: Option<bool>,
    thickness: Option<i32>,
    layer: Option<String>,
    auto_hide: Option<i32>,
    preview_size: Option<i32>,
    app_spacing: Option<i32>,
    overflow: Option<String>,
) -> ExitCode {
    let mut cfg = load_taskbar_config(paths);
    if let Some(edge_str) = edge {
        let Some(parsed) = TaskbarEdge::parse(&edge_str) else {
            eprintln!("error: invalid --edge '{edge_str}' (expected bottom, top, left, or right)");
            return ExitCode::from(2);
        };
        cfg.edge = parsed;
    }
    if let Some(is_locked) = locked {
        cfg.locked = is_locked;
    }
    if let Some(px) = thickness {
        cfg.thickness_px = px.clamp(TASKBAR_MIN_THICKNESS_PX, TASKBAR_MAX_THICKNESS_PX);
    }
    if let Some(layer_str) = layer {
        let Some(parsed) = TaskbarLayer::parse(&layer_str) else {
            eprintln!("error: invalid --layer '{layer_str}' (expected top, bottom, or overlay)");
            return ExitCode::from(2);
        };
        cfg.layer = parsed;
    }
    if let Some(ms) = auto_hide {
        cfg.auto_hide_ms = ms.clamp(0, 5000);
    }
    if let Some(px) = preview_size {
        cfg.preview_width_px = px.clamp(120, 480);
    }
    if let Some(px) = app_spacing {
        cfg.app_spacing_px = px.clamp(0, 10);
    }
    if let Some(ov_str) = overflow {
        let Some(parsed) = TaskbarOverflowMode::parse(&ov_str) else {
            eprintln!("error: invalid --overflow '{ov_str}' (expected tray or apps)");
            return ExitCode::from(2);
        };
        cfg.overflow_mode = parsed;
    }

    match apply_taskbar_config_with_restart(paths, &cfg, dry_run, restart) {
        Ok(actions) => {
            notify_daemon_reload_if_live(paths, dry_run);
            for line in actions {
                println!("{line}");
            }
            println!(
                "[PASS] kanso-settings taskbar {} (edge={}, locked={}, overflow={}, thickness={}px, layer={}, auto_hide={}ms, app_spacing={}px, preview_width={}px)",
                if dry_run { "dry-run" } else { "applied" },
                cfg.edge.as_str(),
                cfg.locked,
                cfg.overflow_mode.as_str(),
                cfg.thickness_px,
                cfg.layer.as_str(),
                cfg.auto_hide_ms,
                cfg.app_spacing_px,
                cfg.preview_width_px
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error applying taskbar config: {err}");
            ExitCode::FAILURE
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_displays_cli(
    paths: &KansoPaths,
    list: bool,
    json: bool,
    dry_run: bool,
    auto_scale: bool,
    list_app_scales: bool,
    set_app_scale: Option<String>,
    remove_app_scale_id: Option<String>,
) -> ExitCode {
    let prefs = load_display_preferences(paths);
    let mut app_scales = load_app_scales(paths);
    let kanshi_text = std::fs::read_to_string(paths.kanshi_config()).unwrap_or_default();
    let saved_profiles = count_kanshi_profiles(&kanshi_text);

    if let Some(spec) = set_app_scale {
        let Some((app_id, scale_str)) = spec.rsplit_once('=') else {
            eprintln!(
                "kanso-settings displays --set-app-scale expects APP_ID=SCALE (e.g. Unity-*=125%)."
            );
            return ExitCode::from(2);
        };
        let Some(scale) = parse_app_scale_value(scale_str) else {
            eprintln!("kanso-settings displays --set-app-scale: invalid scale '{scale_str}' (use 50%–300% or 0.50–3.00).");
            return ExitCode::from(2);
        };
        match upsert_app_scale(&mut app_scales, app_id, scale) {
            Ok(_) => {
                if !dry_run {
                    if let Err(err) = save_app_scales(paths, &app_scales) {
                        eprintln!("kanso-settings displays --set-app-scale: {err}");
                        return ExitCode::FAILURE;
                    }
                }
                if json {
                    let payload = serde_json::json!({
                        "dry_run": dry_run,
                        "app_scales": app_scales,
                        "wayfire_value": format_app_scales(&app_scales),
                    });
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
                    );
                } else {
                    println!(
                        "[PASS] kanso-settings displays app-scale {} ({} -> {}, total={})",
                        if dry_run { "dry-run" } else { "saved" },
                        app_id.trim(),
                        format_scale_percent(scale),
                        app_scales.len()
                    );
                }
                return ExitCode::SUCCESS;
            }
            Err(err) => {
                eprintln!("kanso-settings displays --set-app-scale: {err}");
                return ExitCode::from(2);
            }
        }
    }

    if let Some(app_id) = remove_app_scale_id {
        let removed = remove_app_scale(&mut app_scales, &app_id);
        if removed && !dry_run {
            if let Err(err) = save_app_scales(paths, &app_scales) {
                eprintln!("kanso-settings displays --remove-app-scale: {err}");
                return ExitCode::FAILURE;
            }
        }
        if json {
            let payload = serde_json::json!({
                "dry_run": dry_run,
                "removed": removed,
                "app_scales": app_scales,
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
            );
        } else {
            println!(
                "[PASS] kanso-settings displays remove-app-scale {} ({}, removed={}, remaining={})",
                if dry_run { "dry-run" } else { "saved" },
                app_id.trim(),
                removed,
                app_scales.len()
            );
        }
        return ExitCode::SUCCESS;
    }

    if list_app_scales {
        if json {
            let payload = serde_json::json!({
                "app_scales": app_scales,
                "wayfire_value": format_app_scales(&app_scales),
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
            );
        } else {
            for entry in &app_scales {
                println!("{} = {}", entry.app_id, format_scale_percent(entry.scale));
            }
            println!(
                "[PASS] kanso-settings displays list-app-scales ({} override(s))",
                app_scales.len()
            );
        }
        return ExitCode::SUCCESS;
    }

    if auto_scale {
        match run_auto_scale_if_needed(paths, dry_run) {
            Ok(outcome) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&outcome).unwrap_or_else(|_| "{}".to_string())
                    );
                } else {
                    for line in &outcome.actions {
                        println!("{line}");
                    }
                    println!(
                        "[PASS] kanso-settings displays auto-scale {} (changed={})",
                        if dry_run { "dry-run" } else { "complete" },
                        outcome.changed
                    );
                }
                return ExitCode::SUCCESS;
            }
            Err(err) => {
                if dry_run {
                    println!("[SKIP] {err}");
                    println!(
                        "[PASS] kanso-settings displays dry-run (auto_scale={}, saved_profiles={})",
                        prefs.auto_scale_new_displays, saved_profiles
                    );
                    return ExitCode::SUCCESS;
                }
                eprintln!("kanso-settings displays --auto-scale: {err}");
                return ExitCode::FAILURE;
            }
        }
    }

    match query_live_displays() {
        Ok(heads) => {
            if json {
                let payload = serde_json::json!({
                    "preferences": prefs,
                    "app_scales": app_scales,
                    "saved_kanshi_profiles": saved_profiles,
                    "displays": heads,
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
                );
                return ExitCode::SUCCESS;
            }
            if list || dry_run {
                for (i, h) in heads.iter().enumerate() {
                    let (pw, ph) = h.active_pixel_size();
                    let (lw, lh) = h.logical_size();
                    let rec = h.recommended_scale();
                    println!(
                        "Display {}: {} [{}] {}x{} @ {} | scale {} (rec {}) -> logical {}x{} | pos {},{} | {} | vrr={}",
                        i + 1,
                        h.friendly_name(),
                        if h.enabled { "enabled" } else { "disabled" },
                        pw,
                        ph,
                        format_refresh_mhz(h.mode_refresh_mhz),
                        format_scale_percent(h.scale),
                        format_scale_percent(rec),
                        lw,
                        lh,
                        h.x,
                        h.y,
                        h.transform.kanshi_token(),
                        if h.adaptive_sync {
                            "on"
                        } else if h.adaptive_sync_supported {
                            "off"
                        } else {
                            "unsupported"
                        }
                    );
                }
                println!(
                    "[PASS] kanso-settings displays {} ({} output(s), auto_scale={}, saved_profiles={})",
                    if dry_run { "dry-run" } else { "list" },
                    heads.len(),
                    prefs.auto_scale_new_displays,
                    saved_profiles
                );
                return ExitCode::SUCCESS;
            }
            eprintln!("kanso-settings displays: pass --list, --dry-run, or --auto-scale for CLI use, or run `kanso-settings --page displays` for GUI.");
            ExitCode::from(2)
        }
        Err(err) => {
            if dry_run {
                if json {
                    let payload = serde_json::json!({
                        "headless": true,
                        "reason": err,
                        "preferences": prefs,
                        "app_scales": app_scales,
                        "saved_kanshi_profiles": saved_profiles,
                    });
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
                    );
                } else {
                    println!("[HEADLESS] {err}");
                    println!(
                        "[PASS] kanso-settings displays dry-run (auto_scale={}, saved_profiles={})",
                        prefs.auto_scale_new_displays, saved_profiles
                    );
                }
                return ExitCode::SUCCESS;
            }
            eprintln!("kanso-settings displays: {err}");
            ExitCode::FAILURE
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_language_cli(
    paths: &KansoPaths,
    dry_run: bool,
    list: bool,
    json: bool,
    display: Option<String>,
    formats: Option<String>,
    measurement: Option<String>,
    paper: Option<String>,
    layouts: Option<String>,
    shortcut: Option<String>,
    switch_on_release: Option<bool>,
    next_layout: bool,
    prev_layout: bool,
) -> ExitCode {
    if next_layout || prev_layout {
        let delta = if prev_layout { -1 } else { 1 };
        return match cycle_wayfire_keyboard_layout(delta) {
            Ok(state) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&state).unwrap_or_else(|_| "{}".to_string())
                    );
                } else {
                    println!("{} (index {})", state.layout, state.layout_index);
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("kanso-settings language layout switch error: {err}");
                ExitCode::FAILURE
            }
        };
    }

    let mut cfg = load_language_config(paths);
    let mut mutated = false;

    if let Some(disp) = display {
        let norm = normalize_locale_key(&disp);
        if !is_valid_locale_token(&norm) {
            eprintln!("error: invalid --display locale '{disp}'");
            return ExitCode::from(2);
        }
        cfg.preferred_languages.retain(|l| l != &norm);
        cfg.preferred_languages.insert(0, norm);
        mutated = true;
    }

    if let Some(fmt_raw) = formats {
        let lower = fmt_raw.trim().to_ascii_lowercase();
        if lower == "auto" || lower == "same" || lower == "default" {
            cfg.formats_locale = None;
        } else if let Some(preset) = RegionFormatPreset::parse(&fmt_raw) {
            cfg.formats_locale = Some(preset.locale().to_string());
        } else {
            eprintln!(
                "error: invalid --formats preset '{fmt_raw}' (expected auto, us [en_US.UTF-8], uk [en_GB.UTF-8], iso [en_SE.UTF-8], or eu [de_DE.UTF-8])"
            );
            return ExitCode::from(2);
        }
        mutated = true;
    }

    if let Some(meas_raw) = measurement {
        let Some(parsed) = MeasurementOverride::parse(&meas_raw) else {
            eprintln!(
                "error: invalid --measurement '{meas_raw}' (expected region, metric, or imperial)"
            );
            return ExitCode::from(2);
        };
        cfg.measurement_override = parsed;
        mutated = true;
    }

    if let Some(paper_raw) = paper {
        let Some(parsed) = PaperOverride::parse(&paper_raw) else {
            eprintln!("error: invalid --paper '{paper_raw}' (expected region, a4, or letter)");
            return ExitCode::from(2);
        };
        cfg.paper_override = parsed;
        mutated = true;
    }

    if let Some(layouts_raw) = layouts {
        let mut parsed_list = Vec::new();
        for tok in layouts_raw.split(',') {
            if tok.trim().is_empty() {
                continue;
            }
            let Some(entry) = KeyboardLayoutEntry::parse_spec(tok) else {
                eprintln!(
                    "error: invalid keyboard layout entry '{tok}' (expected e.g. 'us', 'ua(phonetic)', or 'us:colemak')"
                );
                return ExitCode::from(2);
            };
            if !parsed_list.contains(&entry) {
                parsed_list.push(entry);
            }
        }
        if parsed_list.is_empty() {
            eprintln!("error: --layouts must contain at least one keyboard layout");
            return ExitCode::from(2);
        }
        if parsed_list.len() > MAX_XKB_LAYOUTS {
            eprintln!("error: at most {MAX_XKB_LAYOUTS} simultaneous XKB layouts are supported");
            return ExitCode::from(2);
        }
        cfg.keyboard_layouts = parsed_list;
        mutated = true;
    }

    if let Some(sc_raw) = shortcut {
        let Some(parsed) = LayoutSwitchShortcut::parse_cli(&sc_raw) else {
            eprintln!(
                "error: invalid --shortcut '{sc_raw}' (expected super+space, alt+shift, ctrl+shift, ctrl+alt, ctrl+space, caps, none, grp:..., or custom:<super> KEY_GRAVE)"
            );
            return ExitCode::from(2);
        };
        cfg.switch_shortcut = parsed;
        mutated = true;
    }

    if let Some(rel) = switch_on_release {
        cfg.switch_on_release = rel;
        mutated = true;
    }

    if list && !mutated && !dry_run {
        let generated = discover_generated_locales(paths);
        let missing = cfg.missing_generated_locales(&generated);
        let live = query_wayfire_keyboard_state();
        if json {
            let payload = serde_json::json!({
                "config": cfg,
                "missing_generated_locales": missing,
                "live_keyboard": live,
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
            );
        } else {
            println!("Display Language: {}", cfg.primary_language());
            if cfg.preferred_languages.len() > 1 {
                println!("Fallback Chain:   {}", cfg.language_fallback_chain());
            }
            let eff_fmt = cfg.effective_formats_locale();
            let preset_note = RegionFormatPreset::from_locale(eff_fmt)
                .map(|p| format!(" — {}", p.label()))
                .unwrap_or_default();
            println!(
                "Regional Formats: {}{}{}",
                eff_fmt,
                preset_note,
                if cfg.formats_locale.is_none() {
                    " (matches display)"
                } else {
                    ""
                }
            );
            println!("Measurement:      {}", cfg.measurement_override.label());
            println!("Paper Size:       {}", cfg.paper_override.label());
            let lays: Vec<String> = cfg
                .keyboard_layouts
                .iter()
                .map(|e| e.spec_string())
                .collect();
            println!("Keyboard Layouts: {}", lays.join(", "));
            println!(
                "Switch Shortcut:  {} ({})",
                cfg.switch_shortcut.display_label(),
                cfg.switch_shortcut.summary_value()
            );
            let rel_note = if let Some(b) = cfg
                .switch_shortcut
                .active_release_binding(cfg.switch_on_release)
            {
                format!("on (active via Wayfire `{b}`)")
            } else if cfg.switch_on_release {
                "on (applies to Ctrl+Shift, Alt+Shift, Ctrl+Alt)".to_string()
            } else {
                "off (XKB press mode)".to_string()
            };
            println!("Switch on Release: {rel_note}");
            if let Some(kb) = live {
                println!(
                    "Active Layout:    {} (index {})",
                    kb.layout, kb.layout_index
                );
            }
            if !missing.is_empty() {
                println!("Ungenerated:      {}", missing.join(", "));
            }
            println!("[PASS] kanso-settings language list");
        }
        return ExitCode::SUCCESS;
    }

    if !mutated && !dry_run {
        eprintln!("kanso-settings language: pass --list, --dry-run, --next-layout, or mutation flags, or run `kanso-settings --page language` for GUI.");
        return ExitCode::from(2);
    }

    match apply_language_config(paths, &cfg, dry_run) {
        Ok(actions) => {
            notify_daemon_reload_if_live(paths, dry_run);
            for line in actions {
                println!("{line}");
            }
            println!(
                "[PASS] kanso-settings language {} (display={}, formats={}, layouts={}, variant='{}', shortcut={}, switch_on_release={})",
                if dry_run { "dry-run" } else { "applied" },
                cfg.primary_language(),
                cfg.effective_formats_locale(),
                cfg.xkb_layout_string(),
                cfg.xkb_variant_string(),
                cfg.switch_shortcut.summary_value(),
                cfg.switch_on_release
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error applying language config: {err}");
            ExitCode::FAILURE
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_time_cli(
    paths: &KansoPaths,
    dry_run: bool,
    status: bool,
    list_timezones: bool,
    search: Option<String>,
    json: bool,
    timezone: Option<String>,
    ntp: Option<bool>,
    sync_now: bool,
    set_time: Option<String>,
    local_rtc: Option<bool>,
) -> ExitCode {
    if list_timezones {
        let cur = query_system_time_status();
        let query = search.as_deref().unwrap_or("").trim().to_ascii_lowercase();
        let mut zones = discover_timezones(Some(&cur.timezone));
        if !query.is_empty() {
            let mut scored: Vec<_> = zones
                .into_iter()
                .filter_map(|z| score_timezone_search_match(&query, &z).map(|score| (score, z)))
                .collect();
            scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.city.cmp(&b.1.city)));
            zones = scored.into_iter().map(|(_, z)| z).collect();
        }
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&zones).unwrap_or_else(|_| "[]".to_string())
            );
        } else {
            for z in &zones {
                let marker = if z.contains_id(&cur.timezone) {
                    "*"
                } else {
                    " "
                };
                println!("{marker} {:<48} [{}]", z.picker_title(), z.id);
            }
            println!(
                "[PASS] kanso-settings time list-timezones ({} zone(s))",
                zones.len()
            );
        }
        return ExitCode::SUCCESS;
    }

    let has_mutation = timezone.is_some()
        || ntp.is_some()
        || sync_now
        || set_time.is_some()
        || local_rtc.is_some();

    if status || (!has_mutation && dry_run) {
        let st = query_system_time_status();
        let snap = snapshot_for_timezone(&st.timezone);
        let tb = load_taskbar_config(paths);
        if json {
            let payload = serde_json::json!({
                "status": st,
                "local_time": snap.format_time(tb.clock_24h, true),
                "local_date": snap.format_long_date(),
                "utc_offset": snap.utc_offset_label,
                "abbr": snap.abbr,
                "sync_summary": st.sync_summary_line(),
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
            );
        } else {
            println!(
                "Local Time:  {} ({})",
                snap.format_time(tb.clock_24h, true),
                snap.format_long_date()
            );
            println!(
                "Time Zone:   {} ({}, {})",
                st.timezone, snap.abbr, snap.utc_offset_label
            );
            println!(
                "NTP Sync:    {} (synchronized={}, can_ntp={})",
                if st.ntp_enabled { "on" } else { "off" },
                st.ntp_synchronized,
                st.can_ntp
            );
            println!("Sync Info:   {}", st.sync_summary_line());
            println!(
                "Hardware RTC: {}",
                if st.local_rtc {
                    "Local Time"
                } else {
                    "UTC (Recommended)"
                }
            );
            println!(
                "[PASS] kanso-settings time {}",
                if dry_run { "dry-run" } else { "status" }
            );
        }
        return ExitCode::SUCCESS;
    }

    if !has_mutation {
        eprintln!("kanso-settings time: pass --status, --list-timezones, --dry-run, or mutation flags (--timezone, --ntp, --sync-now, --set-time, --local-rtc), or run `kanso-settings --page time` for GUI.");
        return ExitCode::from(2);
    }

    let mut actions = Vec::new();

    if let Some(tz) = timezone {
        match set_system_timezone(&tz, dry_run) {
            Ok(msg) => actions.push(msg),
            Err(err) => {
                eprintln!("error setting timezone: {err}");
                return ExitCode::FAILURE;
            }
        }
    }

    // Apply --ntp before --set-time so disabling NTP + setting manual time works in one command
    if let Some(enable_ntp) = ntp {
        match set_system_ntp(enable_ntp, dry_run) {
            Ok(msg) => actions.push(msg),
            Err(err) => {
                eprintln!("error updating NTP sync: {err}");
                return ExitCode::FAILURE;
            }
        }
    }

    if let Some(dt_raw) = set_time {
        let dt = match ManualDateTime::parse(&dt_raw) {
            Ok(d) => d,
            Err(err) => {
                eprintln!("error: invalid --set-time '{dt_raw}': {err}");
                return ExitCode::from(2);
            }
        };
        match set_system_manual_time(dt, dry_run) {
            Ok(msg) => actions.push(msg),
            Err(err) => {
                eprintln!("error setting system time: {err}");
                return ExitCode::FAILURE;
            }
        }
    }

    if sync_now {
        match sync_system_time_now(dry_run) {
            Ok(msg) => actions.push(msg),
            Err(err) => {
                eprintln!("error synchronizing system time: {err}");
                return ExitCode::FAILURE;
            }
        }
    }

    if let Some(rtc) = local_rtc {
        match set_system_local_rtc(rtc, dry_run) {
            Ok(msg) => actions.push(msg),
            Err(err) => {
                eprintln!("error updating hardware RTC mode: {err}");
                return ExitCode::FAILURE;
            }
        }
    }

    notify_daemon_reload_if_live(paths, dry_run);
    for line in actions {
        println!("{line}");
    }
    println!(
        "[PASS] kanso-settings time {}",
        if dry_run { "dry-run" } else { "applied" }
    );
    ExitCode::SUCCESS
}

#[allow(clippy::too_many_arguments)]
fn run_workspaces_cli(
    paths: &KansoPaths,
    dry_run: bool,
    list: bool,
    json: bool,
    columns: Option<i32>,
    rows: Option<i32>,
    wraparound: Option<String>,
    switch_duration: Option<i32>,
    switch_gap: Option<i32>,
    edge_drag: Option<bool>,
    edge_delay: Option<i32>,
    overview_selector: Option<bool>,
    overview_selector_position: Option<String>,
    expo_duration: Option<i32>,
    expo_offset: Option<i32>,
    expo_brightness: Option<f64>,
    expo_keyboard: Option<bool>,
    vswipe: Option<bool>,
    vswipe_fingers: Option<i32>,
    vswipe_smooth: Option<bool>,
    vswipe_free: Option<bool>,
    osd: Option<bool>,
    osd_position: Option<String>,
    osd_duration: Option<i32>,
) -> ExitCode {
    let mut cfg = load_workspaces_config(paths);
    let mut mutated = false;

    if let Some(c) = columns {
        cfg.vwidth = c.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
        mutated = true;
    }
    if let Some(r) = rows {
        cfg.vheight = r.clamp(MIN_GRID_AXIS, MAX_GRID_AXIS);
        mutated = true;
    }
    if let Some(w_raw) = wraparound {
        let Some(parsed) = WorkspaceWraparound::parse(&w_raw) else {
            eprintln!("error: invalid --wraparound '{w_raw}' (expected false/off, true/grid, or on_end/continuous)");
            return ExitCode::from(2);
        };
        cfg.wraparound = parsed;
        mutated = true;
    }
    if let Some(ms) = switch_duration {
        cfg.switch_duration_ms = ms.clamp(0, 1000);
        mutated = true;
    }
    if let Some(px) = switch_gap {
        cfg.switch_gap_px = px.clamp(0, 100);
        mutated = true;
    }
    if let Some(en) = edge_drag {
        cfg.edge_drag_switch = en;
        mutated = true;
    }
    if let Some(ms) = edge_delay {
        cfg.edge_drag_delay_ms = ms.clamp(0, 1500);
        mutated = true;
    }
    if let Some(en) = overview_selector {
        cfg.scale_workspace_selector = en;
        mutated = true;
    }
    if let Some(pos_raw) = overview_selector_position {
        let Some(parsed) = ScaleWorkspaceSelectorPosition::parse(&pos_raw) else {
            eprintln!("error: invalid --overview-selector-position '{pos_raw}' (expected top_left, top, top_right, left, right, bottom_left, bottom, or bottom_right)");
            return ExitCode::from(2);
        };
        cfg.scale_workspace_selector_position = parsed;
        mutated = true;
    }
    if let Some(ms) = expo_duration {
        cfg.expo_duration_ms = ms.clamp(0, 1000);
        mutated = true;
    }
    if let Some(px) = expo_offset {
        cfg.expo_offset_px = px.clamp(0, 60);
        mutated = true;
    }
    if let Some(b) = expo_brightness {
        cfg.expo_inactive_brightness = (b.clamp(0.0, 1.0) * 100.0).round() / 100.0;
        mutated = true;
    }
    if let Some(kb) = expo_keyboard {
        cfg.expo_keyboard_interaction = kb;
        mutated = true;
    }
    if let Some(en) = vswipe {
        cfg.vswipe_enabled = en;
        mutated = true;
    }
    if let Some(f) = vswipe_fingers {
        if f != 3 && f != 4 {
            eprintln!("error: invalid --vswipe-fingers '{f}' (expected 3 or 4)");
            return ExitCode::from(2);
        }
        cfg.vswipe_fingers = f;
        mutated = true;
    }
    if let Some(en) = vswipe_smooth {
        cfg.vswipe_smooth_transition = en;
        mutated = true;
    }
    if let Some(en) = vswipe_free {
        cfg.vswipe_free_movement = en;
        mutated = true;
    }
    if let Some(en) = osd {
        cfg.osd_enabled = en;
        mutated = true;
    }
    if let Some(pos_raw) = osd_position {
        let Some(parsed) = WorkspaceOsdPosition::parse(&pos_raw) else {
            eprintln!("error: invalid --osd-position '{pos_raw}' (expected top_left, top_center, top_right, center_left, center, center_right, bottom_left, bottom_center, or bottom_right)");
            return ExitCode::from(2);
        };
        cfg.osd_position = parsed;
        mutated = true;
    }
    if let Some(ms) = osd_duration {
        cfg.osd_display_duration_ms = ms.clamp(100, 3000);
        mutated = true;
    }

    if list && !mutated && !dry_run {
        let live = if paths.is_live_home() {
            query_live_workspace_state()
        } else {
            None
        };
        if json {
            let payload = serde_json::json!({
                "config": cfg,
                "layout_mode": cfg.layout_mode(),
                "total_workspaces": cfg.total_workspaces(),
                "live": live.as_ref().map(|l| serde_json::json!({
                    "output_id": l.output_id,
                    "output_name": l.output_name,
                    "active_x": l.active_x,
                    "active_y": l.active_y,
                    "grid_width": l.grid_width,
                    "grid_height": l.grid_height,
                })),
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
            );
        } else {
            println!("Layout:            {}", cfg.layout_summary());
            println!("Grid Size:         {} x {}", cfg.vwidth, cfg.vheight);
            println!("Wraparound:        {}", cfg.wraparound.label());
            println!(
                "Switch Animation:  {}ms (gap {}px)",
                cfg.switch_duration_ms, cfg.switch_gap_px
            );
            println!(
                "Edge Drag Switch:  {}",
                if cfg.edge_drag_switch {
                    format!("on ({}ms hold)", cfg.edge_drag_delay_ms)
                } else {
                    "off".to_string()
                }
            );
            println!(
                "Window Overview:   selector {} ({})",
                if cfg.scale_workspace_selector {
                    "on"
                } else {
                    "off"
                },
                cfg.scale_workspace_selector_position.label()
            );
            println!(
                "Expo Overview:     {}ms zoom, {}px spacing, {:.0}% inactive brightness, keyboard={}",
                cfg.expo_duration_ms,
                cfg.expo_offset_px,
                cfg.expo_inactive_brightness * 100.0,
                cfg.expo_keyboard_interaction
            );
            println!(
                "Touchpad Swipe:    {} ({} fingers, smooth={}, free={})",
                if cfg.vswipe_enabled { "on" } else { "off" },
                cfg.vswipe_fingers,
                cfg.vswipe_smooth_transition,
                cfg.vswipe_free_movement
            );
            println!(
                "Switch Indicator:  {} ({}, {}ms)",
                if cfg.osd_enabled { "on" } else { "off" },
                cfg.osd_position.label(),
                cfg.osd_display_duration_ms
            );
            if let Some(l) = live {
                let idx = (l.active_y * l.grid_width + l.active_x + 1).max(1);
                println!(
                    "Live Active:       {} — Workspace {} ({}, {}) on {}×{}",
                    l.output_name, idx, l.active_x, l.active_y, l.grid_width, l.grid_height
                );
            }
            println!("[PASS] kanso-settings workspaces list");
        }
        return ExitCode::SUCCESS;
    }

    if !mutated && !dry_run {
        eprintln!("kanso-settings workspaces: pass --list, --dry-run, or mutation flags (--columns, --rows, --wraparound, --vswipe, --osd, ...), or run `kanso-settings --page workspaces` for GUI.");
        return ExitCode::from(2);
    }

    match apply_workspaces_config(paths, &cfg, dry_run) {
        Ok(actions) => {
            notify_daemon_reload_if_live(paths, dry_run);
            for line in actions {
                println!("{line}");
            }
            println!(
                "[PASS] kanso-settings workspaces {} (grid={}x{}, wraparound={}, switch={}ms, edge_drag={}, overview_selector={}:{}, expo={}ms, vswipe={}, osd={})",
                if dry_run { "dry-run" } else { "applied" },
                cfg.vwidth,
                cfg.vheight,
                cfg.wraparound.as_wayfire_str(),
                cfg.switch_duration_ms,
                if cfg.edge_drag_switch {
                    format!("{}ms", cfg.edge_drag_delay_ms)
                } else {
                    "off".to_string()
                },
                if cfg.scale_workspace_selector {
                    "on"
                } else {
                    "off"
                },
                cfg.scale_workspace_selector_position.as_wayfire_str(),
                cfg.expo_duration_ms,
                cfg.vswipe_enabled,
                cfg.osd_enabled
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error applying workspaces config: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run_headless_check(paths: &KansoPaths) -> ExitCode {
    if let Err(err) = kanso_search_config::SearchConfig::load(&paths.xdg_kanso_dir()) {
        eprintln!("Invalid launcher search preferences: {err}");
        return ExitCode::FAILURE;
    }
    let acrylic = load_acrylic_config(paths);
    let fonts = load_font_config(paths);
    let prefs = load_sound_preferences(paths);
    let routing = load_audio_routing_config(paths);
    let storage = load_storage_config(paths);
    println!(
        "[PASS] kanso-settings --check (mode={}, ui_font='{} {:.0}', over_amplification={}, routing_schema=v{}, splits={}, mirrors={}, vchans={}, auto_mount={}, quick_removal={})",
        acrylic.mode.as_str(),
        fonts.ui_family,
        fonts.ui_size,
        prefs.over_amplification,
        routing.version,
        routing.output_splits.len(),
        routing.mirrors.len(),
        routing.virtual_channels.len(),
        storage.auto_mount,
        storage.quick_removal
    );
    ExitCode::SUCCESS
}

#[allow(clippy::too_many_arguments)]
fn run_sound_cli(
    paths: &KansoPaths,
    dry_run: bool,
    list: bool,
    json: bool,
    output: Option<String>,
    input: Option<String>,
    volume: Option<u32>,
    mute: Option<bool>,
    balance: Option<f64>,
    mic_volume: Option<u32>,
    mic_mute: Option<bool>,
    card_profile: Option<String>,
    over_amplification: Option<bool>,
    show_monitors: Option<bool>,
    event_sounds: Option<bool>,
    diagnose: bool,
    routing_status: bool,
    reload_routing: bool,
    reset_audio_state: bool,
    sink_port: Option<String>,
    source_port: Option<String>,
    move_stream: Option<String>,
    latency: Option<String>,
) -> ExitCode {
    let mut prefs = load_sound_preferences(paths);
    let routing_cfg = load_audio_routing_config(paths);
    let mut pref_mutated = false;

    if let Some(v) = over_amplification {
        prefs.over_amplification = v;
        pref_mutated = true;
    }
    if let Some(v) = show_monitors {
        prefs.show_monitor_sources = v;
        pref_mutated = true;
    }
    if let Some(v) = event_sounds {
        prefs.event_sounds_enabled = v;
        pref_mutated = true;
    }

    let live_mutated = output.is_some()
        || input.is_some()
        || volume.is_some()
        || mute.is_some()
        || balance.is_some()
        || mic_volume.is_some()
        || mic_mute.is_some()
        || card_profile.is_some()
        || sink_port.is_some()
        || source_port.is_some()
        || move_stream.is_some()
        || latency.is_some();

    let live_result = query_live_sound(DEFAULT_SYNC_TIMEOUT_MS);

    if diagnose {
        let diag = run_audio_diagnostics(paths, live_result.as_ref().ok());
        if json {
            match serde_json::to_string_pretty(&diag) {
                Ok(s) => println!("{s}"),
                Err(e) => {
                    eprintln!("failed to serialize audio diagnostics: {e}");
                    return ExitCode::FAILURE;
                }
            }
        } else {
            println!("Diagnostics Source: {}", diag.source);
            for chk in &diag.checks {
                println!(
                    "  [{:<5}] {:<20} {}",
                    chk.status.to_ascii_uppercase(),
                    chk.name,
                    chk.detail
                );
            }
            for warn in &diag.warnings {
                println!("  [WARN]  {warn}");
            }
            println!("[PASS] kanso-settings sound diagnose");
        }
        return ExitCode::SUCCESS;
    }

    if routing_status {
        let status = query_router_status();
        if json {
            let payload = serde_json::json!({
                "config_path": paths.audio_routing_json(),
                "config": routing_cfg,
                "status": status,
            });
            match serde_json::to_string_pretty(&payload) {
                Ok(s) => println!("{s}"),
                Err(e) => {
                    eprintln!("failed to serialize routing status: {e}");
                    return ExitCode::FAILURE;
                }
            }
        } else {
            println!(
                "Router Daemon:     {}",
                if status.daemon_running {
                    "Running"
                } else {
                    "Not running"
                }
            );
            println!(
                "Config File:       {}",
                paths.audio_routing_json().display()
            );
            if let Some(err) = status.error.as_deref() {
                println!("Note:              {err}");
            }
            println!("Routes ({}):", status.routes.len());
            for r in &status.routes {
                println!(
                    "  - [{}] {} ({}) -> {} [{}]{}",
                    r.kind,
                    r.name,
                    r.node_name,
                    r.target_node,
                    r.state,
                    if r.detail.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", r.detail)
                    }
                );
            }
            println!("[PASS] kanso-settings sound routing-status");
        }
        return ExitCode::SUCCESS;
    }

    if list {
        match live_result {
            Ok(snap) => {
                if json {
                    let payload = serde_json::json!({
                        "preferences": prefs,
                        "routing_config": routing_cfg,
                        "snapshot": snap,
                    });
                    match serde_json::to_string_pretty(&payload) {
                        Ok(s) => println!("{s}"),
                        Err(e) => {
                            eprintln!("failed to serialize sound status: {e}");
                            return ExitCode::FAILURE;
                        }
                    }
                } else {
                    println!(
                        "Audio Server:      {} ({})",
                        snap.server.server_name, snap.server.default_sample_spec
                    );
                    println!(
                        "Preferences:       over_amplification={}, show_monitors={}, event_sounds={}",
                        prefs.over_amplification,
                        prefs.show_monitor_sources,
                        prefs.event_sounds_enabled
                    );
                    println!("Outputs ({}):", snap.sinks.len());
                    for s in &snap.sinks {
                        let mark = if s.name == snap.server.default_sink_name {
                            "*"
                        } else {
                            " "
                        };
                        println!(
                            "  {mark} [{}] {} — {}% ({}, {})",
                            s.index,
                            s.description,
                            s.volume_percent,
                            format_db(s.volume_db, s.muted),
                            format_balance(s.balance)
                        );
                    }
                    let visible_in = snap.visible_sources(prefs.show_monitor_sources);
                    println!("Inputs ({}):", visible_in.len());
                    for s in visible_in {
                        let mark = if s.name == snap.server.default_source_name {
                            "*"
                        } else {
                            " "
                        };
                        println!(
                            "  {mark} [{}] {} — {}% ({})",
                            s.index,
                            s.description,
                            s.volume_percent,
                            format_db(s.volume_db, s.muted)
                        );
                    }
                    println!("Hardware Cards ({}):", snap.cards.len());
                    for c in &snap.cards {
                        println!(
                            "    [{}] {} — profile={}",
                            c.index,
                            c.description,
                            c.active_profile.as_deref().unwrap_or("none")
                        );
                    }
                    println!(
                        "Active Streams:    {} playback, {} recording",
                        snap.playback_streams.len(),
                        snap.recording_streams.len()
                    );
                    println!("[PASS] kanso-settings sound list");
                }
                return ExitCode::SUCCESS;
            }
            Err(err) => {
                if json {
                    let payload = serde_json::json!({
                        "connected": false,
                        "error": err,
                        "preferences": prefs,
                    });
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
                    );
                } else {
                    println!("Audio Server:      Disconnected ({err})");
                    println!(
                        "Preferences:       over_amplification={}, show_monitors={}, event_sounds={}",
                        prefs.over_amplification,
                        prefs.show_monitor_sources,
                        prefs.event_sounds_enabled
                    );
                }
                return ExitCode::SUCCESS;
            }
        }
    }

    if !pref_mutated && !live_mutated && !reload_routing && !reset_audio_state && !dry_run {
        eprintln!("kanso-settings sound: pass --list, --diagnose, --routing-status, --reload-routing, --reset-audio-state, --dry-run, or mutation flags (--output, --input, --volume, --mute, --balance, --mic-volume, --mic-mute, --card-profile, --sink-port, --source-port, --move-stream, --latency, --over-amplification), or run `kanso-settings --page sound` for GUI.");
        return ExitCode::from(2);
    }

    let mut actions = Vec::new();
    if pref_mutated || dry_run {
        match apply_sound_preferences(paths, &prefs, dry_run) {
            Ok(mut pref_actions) => actions.append(&mut pref_actions),
            Err(err) => {
                eprintln!("error applying sound preferences: {err}");
                return ExitCode::FAILURE;
            }
        }
    }

    if live_mutated {
        let snap = match live_result {
            Ok(s) => s,
            Err(err) => {
                eprintln!("error connecting to audio server: {err}");
                return ExitCode::FAILURE;
            }
        };

        if let Some(q) = output.as_deref() {
            let Some(sink) = resolve_sink_by_query(&snap, q) else {
                eprintln!("no output device matching '{q}'");
                return ExitCode::from(2);
            };
            actions.push(format!(
                "Set default output -> {} ({})",
                sink.description, sink.name
            ));
            if !dry_run {
                if let Err(e) = sync_set_default_sink(&sink.name) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        if let Some(q) = input.as_deref() {
            let Some(src) = resolve_source_by_query(&snap, q) else {
                eprintln!("no input device matching '{q}'");
                return ExitCode::from(2);
            };
            actions.push(format!(
                "Set default input -> {} ({})",
                src.description, src.name
            ));
            if !dry_run {
                if let Err(e) = sync_set_default_source(&src.name) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        if let Some(vol) = volume {
            if vol > BOOST_MAX_VOLUME_PERCENT {
                eprintln!("volume {vol}% exceeds maximum {BOOST_MAX_VOLUME_PERCENT}%");
                return ExitCode::from(2);
            }
            let Some(sink) = snap.default_sink() else {
                eprintln!("no active output device available");
                return ExitCode::FAILURE;
            };
            actions.push(format!(
                "Set output '{}' volume -> {vol}%",
                sink.description
            ));
            if !dry_run {
                if let Err(e) = sync_set_sink_volume(sink.index, vol) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        if let Some(m) = mute {
            let Some(sink) = snap.default_sink() else {
                eprintln!("no active output device available");
                return ExitCode::FAILURE;
            };
            actions.push(format!(
                "{} output '{}'",
                if m { "Mute" } else { "Unmute" },
                sink.description
            ));
            if !dry_run {
                if let Err(e) = sync_set_sink_mute(sink.index, m) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        if let Some(bal) = balance {
            if !(-1.0..=1.0).contains(&bal) {
                eprintln!("balance {bal} must be within -1.0..=1.0");
                return ExitCode::from(2);
            }
            let Some(sink) = snap.default_sink() else {
                eprintln!("no active output device available");
                return ExitCode::FAILURE;
            };
            actions.push(format!(
                "Set output '{}' balance -> {}",
                sink.description,
                format_balance(bal)
            ));
            if !dry_run {
                if let Err(e) = sync_set_sink_balance(sink.index, bal) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        if let Some(vol) = mic_volume {
            if vol > BOOST_MAX_VOLUME_PERCENT {
                eprintln!("mic volume {vol}% exceeds maximum {BOOST_MAX_VOLUME_PERCENT}%");
                return ExitCode::from(2);
            }
            let Some(src) = snap.default_source(prefs.show_monitor_sources) else {
                eprintln!("no active input device available");
                return ExitCode::FAILURE;
            };
            actions.push(format!("Set input '{}' volume -> {vol}%", src.description));
            if !dry_run {
                if let Err(e) = sync_set_source_volume(src.index, vol) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        if let Some(m) = mic_mute {
            let Some(src) = snap.default_source(prefs.show_monitor_sources) else {
                eprintln!("no active input device available");
                return ExitCode::FAILURE;
            };
            actions.push(format!(
                "{} input '{}'",
                if m { "Mute" } else { "Unmute" },
                src.description
            ));
            if !dry_run {
                if let Err(e) = sync_set_source_mute(src.index, m) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        if let Some(spec) = card_profile.as_deref() {
            let Some((cid_str, pname)) = spec.split_once(':') else {
                eprintln!("--card-profile expects '<card_index>:<profile_name>'");
                return ExitCode::from(2);
            };
            let Ok(cid) = cid_str.trim().parse::<u32>() else {
                eprintln!("invalid card index '{cid_str}'");
                return ExitCode::from(2);
            };
            actions.push(format!("Set card #{cid} profile -> {pname}"));
            if !dry_run {
                if let Err(e) = sync_set_card_profile(cid, pname.trim()) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        if let Some(spec) = sink_port.as_deref() {
            let Some((sid_str, pname)) = spec.split_once(':') else {
                eprintln!("--sink-port expects '<sink_idx>:<port_name>'");
                return ExitCode::from(2);
            };
            let Ok(sid) = sid_str.trim().parse::<u32>() else {
                eprintln!("invalid sink index '{sid_str}'");
                return ExitCode::from(2);
            };
            let port = pname.trim();
            if port.is_empty() {
                eprintln!("--sink-port port name cannot be empty");
                return ExitCode::from(2);
            }
            actions.push(format!("Set output #{sid} port -> {port}"));
            if !dry_run {
                if let Err(e) = sync_set_sink_port(sid, port) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        if let Some(spec) = source_port.as_deref() {
            let Some((sid_str, pname)) = spec.split_once(':') else {
                eprintln!("--source-port expects '<source_idx>:<port_name>'");
                return ExitCode::from(2);
            };
            let Ok(sid) = sid_str.trim().parse::<u32>() else {
                eprintln!("invalid source index '{sid_str}'");
                return ExitCode::from(2);
            };
            let port = pname.trim();
            if port.is_empty() {
                eprintln!("--source-port port name cannot be empty");
                return ExitCode::from(2);
            }
            actions.push(format!("Set input #{sid} port -> {port}"));
            if !dry_run {
                if let Err(e) = sync_set_source_port(sid, port) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        if let Some(spec) = move_stream.as_deref() {
            let Some((st_str, sk_str)) = spec.split_once(':') else {
                eprintln!("--move-stream expects '<stream_idx>:<sink_idx>'");
                return ExitCode::from(2);
            };
            let Ok(stream_idx) = st_str.trim().parse::<u32>() else {
                eprintln!("invalid stream index '{st_str}'");
                return ExitCode::from(2);
            };
            let Ok(sink_idx) = sk_str.trim().parse::<u32>() else {
                eprintln!("invalid sink index '{sk_str}'");
                return ExitCode::from(2);
            };
            actions.push(format!(
                "Move playback stream #{stream_idx} -> output #{sink_idx}"
            ));
            if !dry_run {
                if let Err(e) = sync_move_sink_input(stream_idx, sink_idx) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        if let Some(spec) = latency.as_deref() {
            let Some((cid_str, rest)) = spec.split_once(':') else {
                eprintln!("--latency expects '<card_idx>:<port_name>:<usec>'");
                return ExitCode::from(2);
            };
            let Some((pname, usec_str)) = rest.rsplit_once(':') else {
                eprintln!("--latency expects '<card_idx>:<port_name>:<usec>'");
                return ExitCode::from(2);
            };
            let Ok(cid) = cid_str.trim().parse::<u32>() else {
                eprintln!("invalid card index '{cid_str}'");
                return ExitCode::from(2);
            };
            let Ok(usec) = usec_str.trim().parse::<i64>() else {
                eprintln!("invalid latency offset microseconds '{usec_str}'");
                return ExitCode::from(2);
            };
            let port = pname.trim();
            if port.is_empty() {
                eprintln!("--latency port name cannot be empty");
                return ExitCode::from(2);
            }
            actions.push(format!(
                "Set card #{cid} port '{port}' latency offset -> {usec} usec"
            ));
            if !dry_run {
                if let Err(e) = sync_set_card_port_latency(cid, port, usec) {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            }
        }
    } else if dry_run {
        match live_result {
            Ok(snap) => actions.push(format!(
                "PipeWire reachable ({}, {} outputs, {} inputs, {} cards)",
                snap.server.server_name,
                snap.sinks.len(),
                snap.visible_sources(prefs.show_monitor_sources).len(),
                snap.cards.len()
            )),
            Err(err) => actions.push(format!("PipeWire offline ({err})")),
        }
    }

    if reload_routing {
        actions.push("Reload kanso-audio-router configuration".to_string());
        if !dry_run {
            match reload_router() {
                Ok(msg) => actions.push(msg),
                Err(err) => {
                    eprintln!("warning: {err}");
                    return ExitCode::FAILURE;
                }
            }
        }
    }

    if reset_audio_state {
        actions.push("Clear ~/.local/state/wireplumber and reload wireplumber.service".to_string());
        if !dry_run {
            match reset_wireplumber_state() {
                Ok(msg) => actions.push(msg),
                Err(err) => {
                    eprintln!("error resetting WirePlumber state: {err}");
                    return ExitCode::FAILURE;
                }
            }
        }
    }

    if pref_mutated || reload_routing || reset_audio_state {
        notify_daemon_reload_if_live(paths, dry_run);
    }

    for line in actions {
        println!("{line}");
    }
    println!(
        "[PASS] kanso-settings sound {} (over_amplification={}, show_monitors={}, event_sounds={})",
        if dry_run { "dry-run" } else { "applied" },
        prefs.over_amplification,
        prefs.show_monitor_sources,
        prefs.event_sounds_enabled
    );
    ExitCode::SUCCESS
}

fn run_storage_cli(
    paths: &KansoPaths,
    dry_run: bool,
    list: bool,
    status: bool,
    json: bool,
    auto_mount: Option<bool>,
    quick_removal: Option<bool>,
) -> ExitCode {
    let mut cfg = load_storage_config(paths);
    let mutated = auto_mount.is_some() || quick_removal.is_some();

    if (list || status) && mutated {
        eprintln!(
            "kanso-settings storage: cannot combine --list/--status with --auto-mount/--quick-removal; run mutations and inspection separately."
        );
        return ExitCode::from(2);
    }

    if list || status {
        let drives = match discover_drives(paths) {
            Ok(d) => d,
            Err(err) => {
                eprintln!("kanso-settings storage: {err}");
                return ExitCode::FAILURE;
            }
        };
        let pins = load_pinned_entries(paths);
        let service_active = query_automount_service_active();
        if json {
            let payload = serde_json::json!({
                "config": cfg,
                "automount_service_active": service_active,
                "pins": pins,
                "drives": drives,
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&payload).unwrap_or_default()
            );
            return ExitCode::SUCCESS;
        }
        println!(
            "auto_mount={} quick_removal={} service_active={} pins={} drives={}",
            cfg.auto_mount,
            cfg.quick_removal,
            service_active,
            pins.len(),
            drives.len()
        );
        if list {
            for d in &drives {
                let kind = if d.is_external {
                    "external"
                } else {
                    "internal"
                };
                let state = if !d.is_connected {
                    "unplugged"
                } else if d.is_mounted() {
                    "mounted"
                } else if d.is_encrypted {
                    "encrypted"
                } else {
                    "unmounted"
                };
                let mp = d
                    .mountpoint
                    .as_deref()
                    .or(d.pinned_mountpoint.as_deref())
                    .unwrap_or("-");
                let size = if d.size_bytes > 0 {
                    format_bytes_human(d.size_bytes)
                } else {
                    "-".to_string()
                };
                let pin_tag = if d.is_pinned() { " [pinned]" } else { "" };
                println!(
                    "  [{kind}] {} ({}, {}, {}) state={state}{pin_tag} path={mp}",
                    d.display_name(),
                    d.fstype,
                    size,
                    if d.device.is_empty() {
                        &d.uuid
                    } else {
                        &d.device
                    }
                );
            }
        }
        return ExitCode::SUCCESS;
    }

    if !mutated && !dry_run {
        eprintln!(
            "kanso-settings storage: pass --list, --status, --dry-run, --auto-mount <bool>, or --quick-removal <bool> (or run `kanso-settings --page storage` for GUI)."
        );
        return ExitCode::from(2);
    }

    if let Some(v) = auto_mount {
        cfg.auto_mount = v;
    }
    if let Some(v) = quick_removal {
        cfg.quick_removal = v;
    }

    match apply_storage_config(paths, &cfg, dry_run) {
        Ok(report) => {
            notify_daemon_reload_if_live(paths, dry_run);
            for line in report.actions {
                println!("{line}");
            }
            if quick_removal.is_some() && !dry_run {
                let pins = load_pinned_entries(paths);
                if !pins.is_empty() {
                    let qr_flag = if cfg.quick_removal { "1" } else { "0" };
                    println!(
                        "Note: {} pinned drive(s) in /etc/fstab still use their previous mount options; run `pkexec /usr/lib/kanso/kanso-storage-helper sync-policy --quick-removal {qr_flag} --remount` or apply from Kanso Settings.",
                        pins.len()
                    );
                }
            }
            println!(
                "[PASS] kanso-settings storage {} (auto_mount={}, quick_removal={})",
                if dry_run { "dry-run" } else { "applied" },
                cfg.auto_mount,
                cfg.quick_removal
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error applying storage settings: {err}");
            ExitCode::FAILURE
        }
    }
}

struct NotificationsCliArgs {
    dry_run: bool,
    status: bool,
    json: bool,
    dismiss_screenshot_toast_on_paste: Option<bool>,
    toast_corner: Option<String>,
    max_visible_toasts: Option<usize>,
    timeout_seconds: Option<u32>,
    follow_focused_monitor: Option<bool>,
    auto_dnd_fullscreen: Option<bool>,
    auto_dnd_screen_share: Option<bool>,
    critical_bypasses_dnd: Option<bool>,
    persist_history: Option<bool>,
    archive_enabled: Option<bool>,
}

fn run_notifications_cli(paths: &KansoPaths, args: NotificationsCliArgs) -> ExitCode {
    let mut cfg = load_notifications_settings(paths);
    let mutated = args.dismiss_screenshot_toast_on_paste.is_some()
        || args.toast_corner.is_some()
        || args.max_visible_toasts.is_some()
        || args.timeout_seconds.is_some()
        || args.follow_focused_monitor.is_some()
        || args.auto_dnd_fullscreen.is_some()
        || args.auto_dnd_screen_share.is_some()
        || args.critical_bypasses_dnd.is_some()
        || args.persist_history.is_some()
        || args.archive_enabled.is_some();

    if args.status && !mutated && !args.dry_run {
        if args.json {
            println!("{}", serde_json::to_string_pretty(&cfg).unwrap_or_default());
        } else {
            println!(
                "toast_corner={} max_visible_toasts={} timeout_normal_ms={} follow_focused_monitor={} dismiss_screenshot_toast_on_paste={} auto_dnd_fullscreen={} auto_dnd_screen_share={} critical_bypasses_dnd={} persist_history={} archive_enabled={}",
                cfg.toast_corner.as_str(),
                cfg.max_visible_toasts,
                cfg.timeout_normal_ms,
                cfg.follow_focused_monitor,
                cfg.dismiss_screenshot_toast_on_paste,
                cfg.auto_dnd_fullscreen,
                cfg.auto_dnd_screen_share,
                cfg.critical_bypasses_dnd,
                cfg.persist_history,
                cfg.archive_enabled,
            );
        }
        return ExitCode::SUCCESS;
    }

    if !mutated && !args.dry_run {
        eprintln!(
            "kanso-settings notifications: pass --status, --dry-run, or a preference flag such as --dismiss-screenshot-toast-on-paste <true|false> (or run `kanso-settings --page notifications` for GUI)."
        );
        return ExitCode::from(2);
    }

    if let Some(raw_corner) = args.toast_corner.as_deref() {
        match NotificationToastCorner::from_key(raw_corner) {
            Some(c) => cfg.toast_corner = c,
            None => {
                eprintln!(
                    "invalid --toast-corner '{raw_corner}' (expected bottom_right, top_right, bottom_left, or top_left)"
                );
                return ExitCode::from(2);
            }
        }
    }
    if let Some(v) = args.max_visible_toasts {
        if !(MIN_VISIBLE_TOASTS..=MAX_VISIBLE_TOASTS).contains(&v) {
            eprintln!(
                "--max-visible-toasts must be between {MIN_VISIBLE_TOASTS} and {MAX_VISIBLE_TOASTS}"
            );
            return ExitCode::from(2);
        }
        cfg.max_visible_toasts = v;
    }
    if let Some(secs) = args.timeout_seconds {
        if !(MIN_TOAST_TIMEOUT_SECONDS..=MAX_TOAST_TIMEOUT_SECONDS).contains(&secs) {
            eprintln!(
                "--timeout-seconds must be between {MIN_TOAST_TIMEOUT_SECONDS} and {MAX_TOAST_TIMEOUT_SECONDS}"
            );
            return ExitCode::from(2);
        }
        cfg.timeout_normal_ms = secs * 1000;
    }
    if let Some(v) = args.follow_focused_monitor {
        cfg.follow_focused_monitor = v;
    }
    if let Some(v) = args.dismiss_screenshot_toast_on_paste {
        cfg.dismiss_screenshot_toast_on_paste = v;
    }
    if let Some(v) = args.auto_dnd_fullscreen {
        cfg.auto_dnd_fullscreen = v;
    }
    if let Some(v) = args.auto_dnd_screen_share {
        cfg.auto_dnd_screen_share = v;
    }
    if let Some(v) = args.critical_bypasses_dnd {
        cfg.critical_bypasses_dnd = v;
    }
    if let Some(v) = args.persist_history {
        cfg.persist_history = v;
    }
    if let Some(v) = args.archive_enabled {
        cfg.archive_enabled = v;
    }

    match apply_notifications_settings(paths, &cfg, args.dry_run) {
        Ok(report) => {
            notify_daemon_reload_if_live(paths, args.dry_run);
            for line in report.actions {
                println!("{line}");
            }
            println!(
                "[PASS] kanso-settings notifications {} (corner={}, max_toasts={}, timeout_ms={}, dismiss_screenshot_toast_on_paste={})",
                if args.dry_run { "dry-run" } else { "applied" },
                cfg.toast_corner.as_str(),
                cfg.max_visible_toasts,
                cfg.timeout_normal_ms,
                cfg.dismiss_screenshot_toast_on_paste
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error applying notification settings: {err}");
            ExitCode::FAILURE
        }
    }
}
