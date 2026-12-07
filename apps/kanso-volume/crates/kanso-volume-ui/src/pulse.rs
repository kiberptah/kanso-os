//! Safe Rust wrapper around `src/pulse_bridge.c` (`libpulse` + `libpulse-mainloop-glib`).

use kanso_volume_core::model::{
    normalize_app_display_name, normalize_media_subtitle, resolve_app_icon_name, sort_app_streams,
    AppStream, AudioSnapshot, MasterState,
};
use std::ffi::{c_void, CStr};
use std::os::raw::c_char;

#[repr(C)]
struct KansoPaBridge {
    _private: [u8; 0],
}

#[repr(C)]
struct KansoPaAppInfo {
    index: u32,
    volume_percent: u32,
    muted: i32,
    corked: i32,
    app_name: *const c_char,
    media_name: *const c_char,
    icon_name: *const c_char,
    binary: *const c_char,
}

#[repr(C)]
struct KansoPaSnapshot {
    connected: i32,
    has_master: i32,
    master_index: u32,
    master_volume_percent: u32,
    master_muted: i32,
    master_name: *const c_char,
    master_description: *const c_char,
    apps: *const KansoPaAppInfo,
    app_count: u32,
}

type SnapshotCb = extern "C" fn(*const KansoPaSnapshot, *mut c_void);

extern "C" {
    fn kanso_pa_new(cb: SnapshotCb, user_data: *mut c_void) -> *mut KansoPaBridge;
    fn kanso_pa_free(bridge: *mut KansoPaBridge);
    fn kanso_pa_refresh(bridge: *mut KansoPaBridge);
    fn kanso_pa_set_master_volume(bridge: *mut KansoPaBridge, percent: u32);
    fn kanso_pa_set_master_mute(bridge: *mut KansoPaBridge, muted: i32);
    fn kanso_pa_set_sink_input_volume(bridge: *mut KansoPaBridge, index: u32, percent: u32);
    fn kanso_pa_set_sink_input_mute(bridge: *mut KansoPaBridge, index: u32, muted: i32);
}

fn c_str_opt<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    let s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy();
    match s {
        std::borrow::Cow::Borrowed(b) if !b.is_empty() => Some(b),
        _ => None,
    }
}

fn c_string_owned(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let s = unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

struct CallbackBox {
    cb: Box<dyn Fn(AudioSnapshot)>,
}

extern "C" fn snapshot_trampoline(raw: *const KansoPaSnapshot, user_data: *mut c_void) {
    if raw.is_null() || user_data.is_null() {
        return;
    }
    let holder = unsafe { &*(user_data as *const CallbackBox) };
    let s = unsafe { &*raw };

    let master = if s.has_master != 0 {
        MasterState {
            sink_index: Some(s.master_index),
            sink_name: c_string_owned(s.master_name).unwrap_or_default(),
            description: c_string_owned(s.master_description)
                .unwrap_or_else(|| "Output Device".to_string()),
            volume_percent: s.master_volume_percent.min(100),
            muted: s.master_muted != 0,
        }
    } else {
        MasterState::default()
    };

    let mut apps = Vec::new();
    if !s.apps.is_null() && s.app_count > 0 {
        let slice = unsafe { std::slice::from_raw_parts(s.apps, s.app_count as usize) };
        for item in slice {
            let raw_app = c_str_opt(item.app_name);
            let raw_media = c_str_opt(item.media_name);
            let raw_icon = c_str_opt(item.icon_name);
            let raw_bin = c_str_opt(item.binary);

            let display_name = normalize_app_display_name(raw_app, raw_bin, raw_media);
            let subtitle = normalize_media_subtitle(&display_name, raw_media);
            let icon = resolve_app_icon_name(raw_icon, raw_bin, raw_app);

            apps.push(AppStream {
                index: item.index,
                name: display_name,
                media_name: subtitle,
                icon_name: Some(icon),
                binary: raw_bin.map(str::to_owned),
                volume_percent: item.volume_percent.min(100),
                muted: item.muted != 0,
                corked: item.corked != 0,
            });
        }
        sort_app_streams(&mut apps);
    }

    (holder.cb)(AudioSnapshot {
        connected: s.connected != 0,
        master,
        apps,
    });
}

pub struct PulseClient {
    ptr: *mut KansoPaBridge,
    cb_box: *mut CallbackBox,
}

impl PulseClient {
    pub fn new<F>(on_snapshot: F) -> Self
    where
        F: Fn(AudioSnapshot) + 'static,
    {
        let cb_box = Box::into_raw(Box::new(CallbackBox {
            cb: Box::new(on_snapshot),
        }));
        let ptr = unsafe { kanso_pa_new(snapshot_trampoline, cb_box as *mut c_void) };
        Self { ptr, cb_box }
    }

    pub fn refresh(&self) {
        if !self.ptr.is_null() {
            unsafe { kanso_pa_refresh(self.ptr) };
        }
    }

    pub fn set_master_volume(&self, percent: u32) {
        if !self.ptr.is_null() {
            unsafe { kanso_pa_set_master_volume(self.ptr, percent.min(100)) };
        }
    }

    pub fn set_master_mute(&self, muted: bool) {
        if !self.ptr.is_null() {
            unsafe { kanso_pa_set_master_mute(self.ptr, i32::from(muted)) };
        }
    }

    pub fn set_app_volume(&self, index: u32, percent: u32) {
        if !self.ptr.is_null() {
            unsafe { kanso_pa_set_sink_input_volume(self.ptr, index, percent.min(100)) };
        }
    }

    pub fn set_app_mute(&self, index: u32, muted: bool) {
        if !self.ptr.is_null() {
            unsafe { kanso_pa_set_sink_input_mute(self.ptr, index, i32::from(muted)) };
        }
    }
}

impl Drop for PulseClient {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { kanso_pa_free(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
        if !self.cb_box.is_null() {
            unsafe {
                drop(Box::from_raw(self.cb_box));
            }
            self.cb_box = std::ptr::null_mut();
        }
    }
}
