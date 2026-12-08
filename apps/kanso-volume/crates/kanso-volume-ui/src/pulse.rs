//! Safe Rust wrapper around `src/pulse_bridge.c` (`libpulse` + `libpulse-mainloop-glib`).

use kanso_volume_core::model::{
    normalize_app_display_name, normalize_media_subtitle, resolve_app_icon_name,
    resolve_output_icon_name, sort_app_streams, sort_output_devices, AppStream, AudioSnapshot,
    DefaultMicState, MasterState, OutputDevice, BOOST_MAX_VOLUME_PERCENT, MAX_VOLUME_PERCENT,
};
use std::ffi::{c_void, CStr, CString};
use std::os::raw::c_char;

#[repr(C)]
struct KansoPaBridge {
    _private: [u8; 0],
}

#[repr(C)]
struct KansoPaSinkInfo {
    index: u32,
    channels: u8,
    volume_percent: u32,
    muted: i32,
    is_default: i32,
    kanso_managed: i32,
    name: *const c_char,
    description: *const c_char,
    icon_name: *const c_char,
    form_factor: *const c_char,
    kanso_parent_node: *const c_char,
    kanso_parent_channels: *const c_char,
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
    sinks: *const KansoPaSinkInfo,
    sink_count: u32,
    has_mic: i32,
    mic_index: u32,
    mic_muted: i32,
    mic_name: *const c_char,
    mic_description: *const c_char,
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
    fn kanso_pa_set_default_sink(bridge: *mut KansoPaBridge, sink_name: *const c_char);
    fn kanso_pa_set_source_mute(bridge: *mut KansoPaBridge, index: u32, muted: i32);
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
            volume_percent: s.master_volume_percent.min(BOOST_MAX_VOLUME_PERCENT),
            muted: s.master_muted != 0,
        }
    } else {
        MasterState::default()
    };

    let mut outputs = Vec::new();
    if !s.sinks.is_null() && s.sink_count > 0 {
        let slice = unsafe { std::slice::from_raw_parts(s.sinks, s.sink_count as usize) };
        for item in slice {
            let name = c_string_owned(item.name).unwrap_or_default();
            let description = c_string_owned(item.description).unwrap_or_else(|| {
                if name.is_empty() {
                    "Output Device".to_string()
                } else {
                    name.clone()
                }
            });
            let raw_icon = c_str_opt(item.icon_name);
            let raw_ff = c_str_opt(item.form_factor);
            let resolved_icon =
                resolve_output_icon_name(raw_ff, raw_icon, &name, &description).to_string();

            outputs.push(OutputDevice {
                index: item.index,
                name,
                description,
                icon_name: resolved_icon,
                is_default: item.is_default != 0,
                channels: item.channels,
                kanso_managed: item.kanso_managed != 0,
                kanso_parent_node: c_string_owned(item.kanso_parent_node).unwrap_or_default(),
                kanso_parent_channels: c_string_owned(item.kanso_parent_channels)
                    .unwrap_or_default(),
            });
        }
        sort_output_devices(&mut outputs);
    }

    let default_mic = if s.has_mic != 0 {
        DefaultMicState {
            index: Some(s.mic_index),
            name: c_string_owned(s.mic_name).unwrap_or_default(),
            description: c_string_owned(s.mic_description)
                .unwrap_or_else(|| "Microphone".to_string()),
            muted: s.mic_muted != 0,
            available: true,
        }
    } else {
        DefaultMicState::default()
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
                volume_percent: item.volume_percent.min(MAX_VOLUME_PERCENT),
                muted: item.muted != 0,
                corked: item.corked != 0,
            });
        }
        sort_app_streams(&mut apps);
    }

    (holder.cb)(AudioSnapshot {
        connected: s.connected != 0,
        master,
        outputs,
        default_mic,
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
            unsafe { kanso_pa_set_master_volume(self.ptr, percent.min(BOOST_MAX_VOLUME_PERCENT)) };
        }
    }

    pub fn set_master_mute(&self, muted: bool) {
        if !self.ptr.is_null() {
            unsafe { kanso_pa_set_master_mute(self.ptr, i32::from(muted)) };
        }
    }

    pub fn set_default_sink(&self, sink_name: &str) {
        if self.ptr.is_null() || sink_name.is_empty() {
            return;
        }
        if let Ok(c_name) = CString::new(sink_name) {
            unsafe { kanso_pa_set_default_sink(self.ptr, c_name.as_ptr()) };
        }
    }

    pub fn set_source_mute(&self, index: u32, muted: bool) {
        if !self.ptr.is_null() {
            unsafe { kanso_pa_set_source_mute(self.ptr, index, i32::from(muted)) };
        }
    }

    pub fn set_app_volume(&self, index: u32, percent: u32) {
        if !self.ptr.is_null() {
            unsafe {
                kanso_pa_set_sink_input_volume(self.ptr, index, percent.min(MAX_VOLUME_PERCENT))
            };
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
