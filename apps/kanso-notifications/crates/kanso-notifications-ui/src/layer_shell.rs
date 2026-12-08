//! Safe Rust bindings to `libgtk-layer-shell.so` (`gtk-layer-shell-0`).

use gtk::gdk::Monitor;
use gtk::glib::translate::ToGlibPtr;
use gtk::Window;
use kanso_notifications_core::taskbar::{AnchorGeometry, SurfaceLayer, ToastAnchorGeometry};
use std::ffi::CString;
use std::os::raw::{c_char, c_int};

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Layer {
    Background = 0,
    Bottom = 1,
    Top = 2,
    Overlay = 3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left = 0,
    Right = 1,
    Top = 2,
    Bottom = 3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum KeyboardMode {
    None = 0,
    Exclusive = 1,
    OnDemand = 2,
}

extern "C" {
    fn gtk_layer_is_supported() -> c_int;
    fn gtk_layer_init_for_window(window: *mut gtk::ffi::GtkWindow);
    fn gtk_layer_set_namespace(window: *mut gtk::ffi::GtkWindow, name_space: *const c_char);
    fn gtk_layer_set_layer(window: *mut gtk::ffi::GtkWindow, layer: Layer);
    fn gtk_layer_set_monitor(
        window: *mut gtk::ffi::GtkWindow,
        monitor: *mut gtk::gdk::ffi::GdkMonitor,
    );
    fn gtk_layer_set_anchor(window: *mut gtk::ffi::GtkWindow, edge: Edge, anchor: c_int);
    fn gtk_layer_set_margin(window: *mut gtk::ffi::GtkWindow, edge: Edge, margin_size: c_int);
    fn gtk_layer_set_exclusive_zone(window: *mut gtk::ffi::GtkWindow, exclusive_zone: c_int);
    fn gtk_layer_set_keyboard_mode(window: *mut gtk::ffi::GtkWindow, mode: KeyboardMode);
}

pub fn is_supported() -> bool {
    unsafe { gtk_layer_is_supported() != 0 }
}

pub fn init_for_window(window: &Window) {
    let ptr: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
    unsafe {
        gtk_layer_init_for_window(ptr);
    }
}

pub fn set_namespace(window: &Window, namespace: &str) {
    let Ok(c_ns) = CString::new(namespace) else {
        return;
    };
    let ptr: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
    unsafe {
        gtk_layer_set_namespace(ptr, c_ns.as_ptr());
    }
}

pub fn set_layer(window: &Window, layer: Layer) {
    let ptr: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
    unsafe {
        gtk_layer_set_layer(ptr, layer);
    }
}

pub fn set_monitor(window: &Window, monitor: Option<&Monitor>) {
    let ptr: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
    let mon_ptr: *mut gtk::gdk::ffi::GdkMonitor = match monitor {
        Some(m) => m.to_glib_none().0,
        None => std::ptr::null_mut(),
    };
    unsafe {
        gtk_layer_set_monitor(ptr, mon_ptr);
    }
}

pub fn set_anchor(window: &Window, edge: Edge, anchored: bool) {
    let ptr: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
    unsafe {
        gtk_layer_set_anchor(ptr, edge, i32::from(anchored));
    }
}

pub fn set_margin(window: &Window, edge: Edge, margin_px: i32) {
    let ptr: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
    unsafe {
        gtk_layer_set_margin(ptr, edge, margin_px);
    }
}

pub fn set_exclusive_zone(window: &Window, zone: i32) {
    let ptr: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
    unsafe {
        gtk_layer_set_exclusive_zone(ptr, zone);
    }
}

pub fn set_keyboard_mode(window: &Window, mode: KeyboardMode) {
    let ptr: *mut gtk::ffi::GtkWindow = window.to_glib_none().0;
    unsafe {
        gtk_layer_set_keyboard_mode(ptr, mode);
    }
}

pub fn surface_layer_to_layer(layer: SurfaceLayer) -> Layer {
    match layer {
        SurfaceLayer::Top => Layer::Top,
        SurfaceLayer::Overlay => Layer::Overlay,
    }
}

pub fn apply_anchor_geometry(window: &Window, geo: &AnchorGeometry) {
    set_layer(window, surface_layer_to_layer(geo.layer));
    set_exclusive_zone(window, 0);
    set_anchor(window, Edge::Left, geo.anchor_left);
    set_anchor(window, Edge::Right, geo.anchor_right);
    set_anchor(window, Edge::Top, geo.anchor_top);
    set_anchor(window, Edge::Bottom, geo.anchor_bottom);
    set_margin(window, Edge::Left, geo.margin_left);
    set_margin(window, Edge::Right, geo.margin_right);
    set_margin(window, Edge::Top, geo.margin_top);
    set_margin(window, Edge::Bottom, geo.margin_bottom);
}

pub fn apply_toast_anchor_geometry(window: &Window, geo: &ToastAnchorGeometry) {
    set_layer(window, Layer::Overlay);
    set_exclusive_zone(window, 0);
    set_anchor(window, Edge::Left, geo.anchor_left);
    set_anchor(window, Edge::Right, geo.anchor_right);
    set_anchor(window, Edge::Top, geo.anchor_top);
    set_anchor(window, Edge::Bottom, geo.anchor_bottom);
    set_margin(window, Edge::Left, geo.margin_left);
    set_margin(window, Edge::Right, geo.margin_right);
    set_margin(window, Edge::Top, geo.margin_top);
    set_margin(window, Edge::Bottom, geo.margin_bottom);
}
