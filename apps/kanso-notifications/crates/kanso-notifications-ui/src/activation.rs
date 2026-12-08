use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::WidgetExt;
use gtk::Window;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;

extern "C" {
    fn kanso_mint_activation_token(
        gdk_window: *mut gtk::gdk::ffi::GdkWindow,
        app_id: *const c_char,
    ) -> *mut c_char;
}

/// Mints a Wayland `xdg-activation-v1` token for a mapped `GtkWindow` so clicking
/// a notification or link cleanly focuses/raises the target application window.
pub fn mint_activation_token(window: &Window, app_id: Option<&str>) -> Option<String> {
    let gdk_win = window.window()?;
    let c_app_id = app_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| CString::new(s).ok());
    let app_ptr = c_app_id.as_ref().map_or(std::ptr::null(), |cs| cs.as_ptr());

    let raw = unsafe { kanso_mint_activation_token(gdk_win.to_glib_none().0, app_ptr) };
    if raw.is_null() {
        return None;
    }
    let token = unsafe { CStr::from_ptr(raw) }
        .to_str()
        .ok()
        .map(str::to_owned)
        .filter(|s| !s.is_empty());
    unsafe {
        libc::free(raw.cast());
    }
    token
}
