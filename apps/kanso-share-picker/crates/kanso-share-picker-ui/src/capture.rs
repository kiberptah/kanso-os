//! Safe Rust bindings to `wayland_bridge.c` (`wl_output`/`zxdg_output_v1`,
//! `ext-foreign-toplevel-list-v1`, and `ext-image-copy-capture-v1` live previews).

use gtk::cairo;
use kanso_share_picker_core::protocol::{WaylandOutputInfo, WaylandToplevelInfo};
use std::ffi::{c_char, c_int, c_void, CStr, CString};

pub type FrameReadyCb = extern "C" fn(source_id: u64, user_data: *mut c_void);

type OutputEnumCb = extern "C" fn(
    name: *const c_char,
    description: *const c_char,
    logical_x: i32,
    logical_y: i32,
    logical_w: i32,
    logical_h: i32,
    physical_w: i32,
    physical_h: i32,
    refresh_mhz: i32,
    scale: i32,
    user_data: *mut c_void,
);

type ToplevelEnumCb = extern "C" fn(
    identifier: *const c_char,
    app_id: *const c_char,
    title: *const c_char,
    user_data: *mut c_void,
);

extern "C" {
    fn ksp_wl_init(frame_cb: Option<FrameReadyCb>, user_data: *mut c_void) -> c_int;
    fn ksp_wl_output_capture_available() -> c_int;
    fn ksp_wl_toplevel_capture_available() -> c_int;
    fn ksp_wl_enum_outputs(cb: Option<OutputEnumCb>, user_data: *mut c_void);
    fn ksp_wl_enum_toplevels(cb: Option<ToplevelEnumCb>, user_data: *mut c_void);
    fn ksp_wl_start_monitor_capture(
        source_id: u64,
        output_name: *const c_char,
        max_w_px: c_int,
        max_h_px: c_int,
        interval_ms: u32,
    ) -> c_int;
    fn ksp_wl_start_window_capture(
        source_id: u64,
        identifier: *const c_char,
        fallback_title: *const c_char,
        max_w_px: c_int,
        max_h_px: c_int,
        interval_ms: u32,
    ) -> c_int;
    fn ksp_wl_get_cached_thumb(source_id: u64) -> *mut cairo::ffi::cairo_surface_t;
    fn ksp_wl_stop_all_captures();
    fn ksp_wl_shutdown();
}

unsafe fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}

extern "C" fn collect_output_cb(
    name: *const c_char,
    description: *const c_char,
    logical_x: i32,
    logical_y: i32,
    logical_w: i32,
    logical_h: i32,
    physical_w: i32,
    physical_h: i32,
    refresh_mhz: i32,
    scale: i32,
    user_data: *mut c_void,
) {
    if user_data.is_null() {
        return;
    }
    let out = unsafe { &mut *(user_data as *mut Vec<WaylandOutputInfo>) };
    out.push(WaylandOutputInfo {
        name: unsafe { cstr_to_string(name) },
        description: unsafe { cstr_to_string(description) },
        logical_x,
        logical_y,
        logical_width: logical_w,
        logical_height: logical_h,
        physical_width: physical_w,
        physical_height: physical_h,
        refresh_mhz,
        scale,
    });
}

extern "C" fn collect_toplevel_cb(
    identifier: *const c_char,
    app_id: *const c_char,
    title: *const c_char,
    user_data: *mut c_void,
) {
    if user_data.is_null() {
        return;
    }
    let out = unsafe { &mut *(user_data as *mut Vec<WaylandToplevelInfo>) };
    out.push(WaylandToplevelInfo {
        identifier: unsafe { cstr_to_string(identifier) },
        app_id: unsafe { cstr_to_string(app_id) },
        title: unsafe { cstr_to_string(title) },
    });
}

pub fn init(frame_cb: FrameReadyCb, user_data: *mut c_void) -> bool {
    unsafe { ksp_wl_init(Some(frame_cb), user_data) != 0 }
}

pub fn output_capture_available() -> bool {
    unsafe { ksp_wl_output_capture_available() != 0 }
}

pub fn toplevel_capture_available() -> bool {
    unsafe { ksp_wl_toplevel_capture_available() != 0 }
}

pub fn list_outputs() -> Vec<WaylandOutputInfo> {
    let mut out = Vec::new();
    unsafe {
        ksp_wl_enum_outputs(
            Some(collect_output_cb),
            (&mut out as *mut Vec<WaylandOutputInfo>).cast::<c_void>(),
        );
    }
    out
}

pub fn list_toplevels() -> Vec<WaylandToplevelInfo> {
    let mut out = Vec::new();
    unsafe {
        ksp_wl_enum_toplevels(
            Some(collect_toplevel_cb),
            (&mut out as *mut Vec<WaylandToplevelInfo>).cast::<c_void>(),
        );
    }
    out
}

pub fn start_monitor_capture(
    source_id: usize,
    output_name: &str,
    max_w_px: i32,
    max_h_px: i32,
    interval_ms: u32,
) -> bool {
    let Ok(c_name) = CString::new(output_name) else {
        return false;
    };
    unsafe {
        ksp_wl_start_monitor_capture(
            source_id as u64,
            c_name.as_ptr(),
            max_w_px,
            max_h_px,
            interval_ms,
        ) != 0
    }
}

pub fn start_window_capture(
    source_id: usize,
    identifier: &str,
    fallback_title: &str,
    max_w_px: i32,
    max_h_px: i32,
    interval_ms: u32,
) -> bool {
    let c_ident = CString::new(identifier).unwrap_or_default();
    let c_title = CString::new(fallback_title).unwrap_or_default();
    unsafe {
        ksp_wl_start_window_capture(
            source_id as u64,
            c_ident.as_ptr(),
            c_title.as_ptr(),
            max_w_px,
            max_h_px,
            interval_ms,
        ) != 0
    }
}

pub fn get_cached_thumb(source_id: usize) -> Option<cairo::ImageSurface> {
    let raw = unsafe { ksp_wl_get_cached_thumb(source_id as u64) };
    if raw.is_null() {
        return None;
    }
    let surf = unsafe { cairo::Surface::from_raw_none(raw) };
    cairo::ImageSurface::try_from(surf).ok()
}

pub fn stop_all_captures() {
    unsafe {
        ksp_wl_stop_all_captures();
    }
}

pub fn shutdown() {
    unsafe {
        ksp_wl_shutdown();
    }
}
