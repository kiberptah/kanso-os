//! Safe Rust bindings to `wayland_bridge.c` (`wl_keyboard` Alt tracking +
//! `ext-foreign-toplevel-list-v1` / `ext-image-copy-capture-v1` live thumbnails).

use gtk::cairo;
use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::Cast;
use gtk::Window;
use kanso_switcher_core::model::WindowEntry;
use std::ffi::{c_char, c_int, c_void, CString};

pub type KbEnterCb = extern "C" fn(alt_held: c_int, user_data: *mut c_void);
pub type AltReleaseCb = extern "C" fn(user_data: *mut c_void);
pub type AppIdCb = extern "C" fn(app_id: *const c_char, user_data: *mut c_void);
pub type FrameReadyCb = extern "C" fn(view_id: i64, user_data: *mut c_void);
pub type BackdropClickCb = extern "C" fn(user_data: *mut c_void);
pub type BackdropScrollCb = extern "C" fn(
    dx: f64,
    dy: f64,
    discrete_x: c_int,
    discrete_y: c_int,
    is_stop: c_int,
    user_data: *mut c_void,
);
pub type PanelConfigureCb =
    extern "C" fn(width: c_int, height: c_int, scale: c_int, user_data: *mut c_void);
pub type PanelKeyCb =
    extern "C" fn(keysym: u32, keycode: u32, mods_mask: u32, user_data: *mut c_void);
pub type PanelMotionCb = extern "C" fn(x: f64, y: f64, user_data: *mut c_void);
pub type PanelLeaveCb = extern "C" fn(user_data: *mut c_void);
pub type PanelButtonCb =
    extern "C" fn(button: u32, pressed: c_int, x: f64, y: f64, user_data: *mut c_void);
pub type PanelScrollCb = extern "C" fn(
    dx: f64,
    dy: f64,
    discrete_x: c_int,
    discrete_y: c_int,
    is_stop: c_int,
    x: f64,
    y: f64,
    user_data: *mut c_void,
);
pub type PanelClosedCb = extern "C" fn(user_data: *mut c_void);

pub const MOD_SHIFT: u32 = 1 << 0;
#[allow(dead_code)]
pub const MOD_CTRL: u32 = 1 << 1;
pub const MOD_ALT: u32 = 1 << 2;
pub const MOD_SUPER: u32 = 1 << 3;

extern "C" {
    fn ks_wl_init(
        enter_cb: Option<KbEnterCb>,
        release_cb: Option<AltReleaseCb>,
        frame_cb: Option<FrameReadyCb>,
        app_id_cb: Option<AppIdCb>,
        backdrop_click_cb: Option<BackdropClickCb>,
        backdrop_scroll_cb: Option<BackdropScrollCb>,
        user_data: *mut c_void,
    ) -> c_int;
    fn ks_wl_set_shortcuts_inhibit_enabled(enabled: c_int);
    fn ks_wl_show_backdrop() -> c_int;
    fn ks_wl_hide_backdrop();
    fn ks_wl_set_panel_callbacks(
        configure_cb: Option<PanelConfigureCb>,
        key_cb: Option<PanelKeyCb>,
        motion_cb: Option<PanelMotionCb>,
        leave_cb: Option<PanelLeaveCb>,
        button_cb: Option<PanelButtonCb>,
        scroll_cb: Option<PanelScrollCb>,
        closed_cb: Option<PanelClosedCb>,
    );
    fn ks_wl_panel_available() -> c_int;
    fn ks_wl_panel_show(width: c_int, height: c_int, scale: c_int, passthrough: c_int) -> c_int;
    fn ks_wl_panel_resize(width: c_int, height: c_int, passthrough: c_int);
    fn ks_wl_panel_set_passthrough(passthrough: c_int);
    fn ks_wl_panel_set_cursor_pointer(is_pointer: c_int);
    fn ks_wl_panel_hide();
    fn ks_wl_panel_begin_draw(
        width: c_int,
        height: c_int,
        scale: c_int,
    ) -> *mut cairo::ffi::cairo_surface_t;
    fn ks_wl_panel_end_draw(dirty_x: c_int, dirty_y: c_int, dirty_w: c_int, dirty_h: c_int);
    fn ks_wl_refresh_app_ids();
    fn ks_wl_set_watched_window(window: *mut gtk::ffi::GtkWidget);
    fn ks_wl_capture_available() -> c_int;
    fn ks_wl_begin_binding_pass();
    fn ks_wl_bind_view(
        view_id: i64,
        app_id: *const c_char,
        title: *const c_char,
        pass: c_int,
    ) -> c_int;
    fn ks_wl_selection_changed(view_id: i64);
    fn ks_wl_start_capture(
        view_id: i64,
        max_w_px: c_int,
        max_h_px: c_int,
        interval_ms: u32,
    ) -> c_int;
    fn ks_wl_get_cached_thumb(view_id: i64) -> *mut cairo::ffi::cairo_surface_t;
    fn ks_wl_stop_capture(view_id: i64);
    fn ks_wl_stop_all_captures();
    fn ks_wl_shutdown();
}

pub fn init(
    enter_cb: KbEnterCb,
    release_cb: AltReleaseCb,
    frame_cb: FrameReadyCb,
    app_id_cb: AppIdCb,
    backdrop_click_cb: BackdropClickCb,
    backdrop_scroll_cb: BackdropScrollCb,
    user_data: *mut c_void,
) -> bool {
    unsafe {
        ks_wl_init(
            Some(enter_cb),
            Some(release_cb),
            Some(frame_cb),
            Some(app_id_cb),
            Some(backdrop_click_cb),
            Some(backdrop_scroll_cb),
            user_data,
        ) != 0
    }
}

pub fn set_shortcuts_inhibit_enabled(enabled: bool) {
    unsafe { ks_wl_set_shortcuts_inhibit_enabled(i32::from(enabled)) }
}

pub fn show_backdrop() -> bool {
    unsafe { ks_wl_show_backdrop() != 0 }
}

pub fn hide_backdrop() {
    unsafe { ks_wl_hide_backdrop() }
}

pub fn set_panel_callbacks(
    configure_cb: PanelConfigureCb,
    key_cb: PanelKeyCb,
    motion_cb: PanelMotionCb,
    leave_cb: PanelLeaveCb,
    button_cb: PanelButtonCb,
    scroll_cb: PanelScrollCb,
    closed_cb: PanelClosedCb,
) {
    unsafe {
        ks_wl_set_panel_callbacks(
            Some(configure_cb),
            Some(key_cb),
            Some(motion_cb),
            Some(leave_cb),
            Some(button_cb),
            Some(scroll_cb),
            Some(closed_cb),
        );
    }
}

pub fn panel_available() -> bool {
    unsafe { ks_wl_panel_available() != 0 }
}

pub fn panel_show(width: i32, height: i32, scale: i32, passthrough: bool) -> bool {
    unsafe { ks_wl_panel_show(width, height, scale, i32::from(passthrough)) != 0 }
}

pub fn panel_resize(width: i32, height: i32, passthrough: bool) {
    unsafe { ks_wl_panel_resize(width, height, i32::from(passthrough)) }
}

pub fn panel_set_passthrough(passthrough: bool) {
    unsafe { ks_wl_panel_set_passthrough(i32::from(passthrough)) }
}

pub fn panel_set_cursor_pointer(is_pointer: bool) {
    unsafe { ks_wl_panel_set_cursor_pointer(i32::from(is_pointer)) }
}

pub fn panel_hide() {
    unsafe { ks_wl_panel_hide() }
}

/// Draw into the next idle triple-buffered Wayland SHM slot and commit immediately.
pub fn panel_draw(
    width: i32,
    height: i32,
    scale: i32,
    dirty: Option<(i32, i32, i32, i32)>,
    paint: impl FnOnce(&cairo::Context),
) -> bool {
    let raw = unsafe { ks_wl_panel_begin_draw(width, height, scale) };
    if raw.is_null() {
        return false;
    }
    let surf = unsafe { cairo::Surface::from_raw_none(raw) };
    if let Ok(cr) = cairo::Context::new(&surf) {
        paint(&cr);
    }
    let (dx, dy, dw, dh) = dirty.unwrap_or((0, 0, width, height));
    unsafe {
        ks_wl_panel_end_draw(dx, dy, dw, dh);
    }
    true
}

pub fn refresh_app_ids() {
    unsafe { ks_wl_refresh_app_ids() }
}

pub fn set_watched_window(window: &Window) {
    let widget = window.upcast_ref::<gtk::Widget>();
    let ptr: *mut gtk::ffi::GtkWidget = widget.to_glib_none().0;
    unsafe {
        ks_wl_set_watched_window(ptr);
    }
}

pub fn clear_watched_window() {
    unsafe {
        ks_wl_set_watched_window(std::ptr::null_mut());
    }
}

pub fn capture_available() -> bool {
    unsafe { ks_wl_capture_available() != 0 }
}

/// Bind Wayfire `WindowEntry` rows to Wayland `ext_foreign_toplevel_handle_v1` objects.
/// Matching runs in ascending `view.id` (creation) order across 3 specificity passes so
/// duplicate-title windows (e.g. two identical terminals) pair deterministically 1:1.
pub fn bind_windows(windows: &[WindowEntry]) {
    let mut order: Vec<&WindowEntry> = windows.iter().collect();
    order.sort_by_key(|w| w.id);

    unsafe {
        ks_wl_begin_binding_pass();
    }

    let mut bound = vec![false; order.len()];
    for pass in 0..=2 {
        for (idx, win) in order.iter().enumerate() {
            if bound[idx] {
                continue;
            }
            let c_app = CString::new(win.app_id.as_str()).unwrap_or_default();
            let c_title = CString::new(win.title.as_str()).unwrap_or_default();
            let ok =
                unsafe { ks_wl_bind_view(win.id, c_app.as_ptr(), c_title.as_ptr(), pass) != 0 };
            if ok {
                bound[idx] = true;
            }
        }
    }
}

pub fn selection_changed(view_id: i64) {
    unsafe { ks_wl_selection_changed(view_id) }
}

pub fn start_capture(view_id: i64, max_w_px: i32, max_h_px: i32, interval_ms: u32) -> bool {
    unsafe { ks_wl_start_capture(view_id, max_w_px, max_h_px, interval_ms) != 0 }
}

/// Return a cloned reference to the latest cached thumbnail `cairo::ImageSurface` for `view_id`.
pub fn get_cached_thumb(view_id: i64) -> Option<cairo::ImageSurface> {
    let raw = unsafe { ks_wl_get_cached_thumb(view_id) };
    if raw.is_null() {
        return None;
    }
    let surf = unsafe { cairo::Surface::from_raw_none(raw) };
    cairo::ImageSurface::try_from(surf).ok()
}

pub fn stop_capture(view_id: i64) {
    unsafe {
        ks_wl_stop_capture(view_id);
    }
}

pub fn stop_all_captures() {
    unsafe {
        ks_wl_stop_all_captures();
    }
}

pub fn shutdown() {
    unsafe {
        ks_wl_shutdown();
    }
}
