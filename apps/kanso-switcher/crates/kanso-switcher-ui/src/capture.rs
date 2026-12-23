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
