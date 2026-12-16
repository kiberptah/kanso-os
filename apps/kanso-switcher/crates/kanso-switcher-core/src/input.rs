//! Linux evdev input state probing and fallback keyboard monitoring.
//!
//! During an active Wayland drag-and-drop operation (`wl_data_device.start_drag`),
//! wlroots installs a seat keyboard grab (`data_device_keyboard_drag_interface`)
//! that suppresses `wl_keyboard.enter`, `wl_keyboard.key`, and `wl_keyboard.modifiers`
//! for all Wayland clients—including `Layer::Overlay` `KeyboardMode::Exclusive`
//! surfaces like `kanso-switcher`.
//!
//! This module provides:
//! - Pure bitmask/keycode decoding and open-mode decision logic (fully unit-tested
//!   headlessly without touching `/dev/input`).
//! - A lightweight Linux `/dev/input/event*` probe (`EVIOCGKEY`) to detect whether
//!   a pointer drag button or Alt key is physically held at open time.
//! - A transient `EvdevKeyboardMonitor` opened only while the switcher is visible
//!   without Wayland keyboard focus, enabling instant Alt-release commit (plus
//!   Escape/Enter/arrow navigation) without keeping any evdev descriptors open at idle.

use crate::model::StepDirection;

pub const EV_KEY: u16 = 0x01;

pub const KEY_ESC: u16 = 1;
pub const KEY_TAB: u16 = 15;
pub const KEY_ENTER: u16 = 28;
pub const KEY_LEFTSHIFT: u16 = 42;
pub const KEY_RIGHTSHIFT: u16 = 54;
pub const KEY_LEFTALT: u16 = 56;
pub const KEY_SPACE: u16 = 57;
pub const KEY_KPENTER: u16 = 96;
pub const KEY_RIGHTALT: u16 = 100;
pub const KEY_HOME: u16 = 102;
pub const KEY_UP: u16 = 103;
pub const KEY_LEFT: u16 = 105;
pub const KEY_RIGHT: u16 = 106;
pub const KEY_END: u16 = 107;
pub const KEY_DOWN: u16 = 108;
pub const KEY_LEFTMETA: u16 = 125;
pub const KEY_RIGHTMETA: u16 = 126;

pub const BTN_LEFT: u16 = 0x110;
pub const BTN_RIGHT: u16 = 0x111;
pub const BTN_MIDDLE: u16 = 0x112;
pub const BTN_TOUCH: u16 = 0x14a;

/// `KEY_MAX` is `0x2ff` (`KEY_CNT = 0x300 = 768` bits = 96 bytes).
pub const KEY_BITMAP_BYTES: usize = 96;
pub const EV_BITMAP_BYTES: usize = 8;

/// Actions synthesized from evdev keyboard events only while the switcher is
/// visible and does NOT hold Wayland `wl_keyboard` focus (e.g., active DnD).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FallbackKeyAction {
    AltReleased,
    Cancel,
    Commit,
    Step(StepDirection),
    SelectFirst,
    SelectLast,
    SwitchToScale { all_workspaces: bool },
    SwitchToExpo,
}

/// Snapshot of physical pointer-button and Alt key state from readable evdev devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputProbe {
    /// True if any pointer/touch drag button (`BTN_LEFT`/`BTN_RIGHT`/`BTN_MIDDLE`/`BTN_TOUCH`)
    /// is physically depressed on a readable input device.
    pub pointer_button_held: bool,
    /// `Some(true)` if `KEY_LEFTALT` or `KEY_RIGHTALT` is depressed on any readable keyboard;
    /// `Some(false)` if at least one Alt-capable keyboard was queried and neither Alt key is held;
    /// `None` if no readable keyboard device was available.
    pub alt_held: Option<bool>,
}

/// How the switcher should open given `hold_mode` and the physical input snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenInputMode {
    /// Standard interactive overlay with fullscreen backdrop and full pointer input.
    Normal,
    /// Pointer button is held (e.g., active file drag): omit fullscreen backdrop and
    /// configure an empty Wayland input region on the switcher window so Wayfire's
    /// active DnD grab remains untouched on the underlying windows, while watching
    /// evdev for Alt release.
    DragPassthrough,
    /// Fast `Alt+Tab` tap during a pointer drag where Alt was already released before
    /// the switcher mapped: commit the selected target window directly without flashing
    /// an overlay or touching pointer focus.
    ImmediateCommitDuringDrag,
}

/// Decide the open input mode purely from `hold_mode` and an `InputProbe` snapshot.
pub fn decide_open_input_mode(hold_mode: bool, probe: InputProbe) -> OpenInputMode {
    if !probe.pointer_button_held {
        return OpenInputMode::Normal;
    }
    if hold_mode && probe.alt_held == Some(false) {
        OpenInputMode::ImmediateCommitDuringDrag
    } else {
        OpenInputMode::DragPassthrough
    }
}

/// Test whether bit `code` is set in a Linux evdev bitmask.
pub fn bit_is_set(bitmap: &[u8], code: u16) -> bool {
    let idx = (code / 8) as usize;
    let bit = code % 8;
    bitmap
        .get(idx)
        .map(|byte| (byte & (1u8 << bit)) != 0)
        .unwrap_or(false)
}

/// Returns true if either `KEY_LEFTALT` or `KEY_RIGHTALT` is set in `bitmap`.
pub fn bitmap_has_alt(bitmap: &[u8]) -> bool {
    bit_is_set(bitmap, KEY_LEFTALT) || bit_is_set(bitmap, KEY_RIGHTALT)
}

/// Returns true if either `KEY_LEFTMETA` or `KEY_RIGHTMETA` (Super) is set in `bitmap`.
pub fn bitmap_has_super(bitmap: &[u8]) -> bool {
    bit_is_set(bitmap, KEY_LEFTMETA) || bit_is_set(bitmap, KEY_RIGHTMETA)
}

/// Returns true if either `KEY_LEFTSHIFT` or `KEY_RIGHTSHIFT` is set in `bitmap`.
pub fn bitmap_has_shift(bitmap: &[u8]) -> bool {
    bit_is_set(bitmap, KEY_LEFTSHIFT) || bit_is_set(bitmap, KEY_RIGHTSHIFT)
}

/// Returns true if any primary mouse/touch drag button is set in `bitmap`.
pub fn bitmap_has_pointer_button(bitmap: &[u8]) -> bool {
    bit_is_set(bitmap, BTN_LEFT)
        || bit_is_set(bitmap, BTN_RIGHT)
        || bit_is_set(bitmap, BTN_MIDDLE)
        || bit_is_set(bitmap, BTN_TOUCH)
}

/// Test whether bit `code` is set in a Linux `/sys/class/input/*/device/capabilities/*`
/// space-separated hex bitmap (most-significant `unsigned long` word first).
pub fn sysfs_bitmap_has_bit(raw: &str, code: u16, word_bits: u32) -> bool {
    if word_bits == 0 || word_bits > 64 {
        return false;
    }
    let word_idx = u32::from(code) / word_bits;
    let bit_idx = u32::from(code) % word_bits;
    let Some(word_str) = raw.split_whitespace().rev().nth(word_idx as usize) else {
        return false;
    };
    let Ok(word) = u64::from_str_radix(word_str, 16) else {
        return false;
    };
    (word & (1u64 << bit_idx)) != 0
}

/// Returns true if a sysfs `capabilities/ev` bitmap advertises `EV_KEY`.
pub fn sysfs_ev_has_key(ev_raw: &str, word_bits: u32) -> bool {
    sysfs_bitmap_has_bit(ev_raw, EV_KEY, word_bits)
}

/// Returns true if a sysfs `capabilities/key` bitmap advertises Left or Right Alt.
pub fn sysfs_key_has_alt(key_raw: &str, word_bits: u32) -> bool {
    sysfs_bitmap_has_bit(key_raw, KEY_LEFTALT, word_bits)
        || sysfs_bitmap_has_bit(key_raw, KEY_RIGHTALT, word_bits)
}

/// Returns true if a sysfs `capabilities/key` bitmap advertises any primary pointer/touch button.
pub fn sysfs_key_has_pointer_button(key_raw: &str, word_bits: u32) -> bool {
    sysfs_bitmap_has_bit(key_raw, BTN_LEFT, word_bits)
        || sysfs_bitmap_has_bit(key_raw, BTN_RIGHT, word_bits)
        || sysfs_bitmap_has_bit(key_raw, BTN_MIDDLE, word_bits)
        || sysfs_bitmap_has_bit(key_raw, BTN_TOUCH, word_bits)
}

/// Map a raw evdev `EV_KEY` `(code, value)` event to a fallback switcher action.
///
/// Intentionally ignores `KEY_TAB` unless `Alt + Super` are both held (when `Alt`
/// is not held, Wayfire's own `<super> KEY_TAB` / `<super> KEY_ESC` bindings handle
/// the transition and cancel the switcher via `plugin-activation-state-changed`;
/// when only `Alt` is held, Wayfire `[command]` bindings remain the single source
/// of truth for `<alt> KEY_TAB` / `<alt> <shift> KEY_TAB`).
pub fn map_evdev_key_event_with_mods(
    code: u16,
    value: i32,
    alt_held: bool,
    super_held: bool,
    shift_held: bool,
) -> Option<FallbackKeyAction> {
    if alt_held && super_held && value == 1 {
        match code {
            KEY_TAB => {
                return Some(FallbackKeyAction::SwitchToScale {
                    all_workspaces: shift_held,
                });
            }
            KEY_ESC => return Some(FallbackKeyAction::SwitchToExpo),
            _ => {}
        }
    }
    map_evdev_key_event(code, value)
}

pub fn map_evdev_key_event(code: u16, value: i32) -> Option<FallbackKeyAction> {
    match (code, value) {
        (KEY_LEFTALT | KEY_RIGHTALT, 0) => Some(FallbackKeyAction::AltReleased),
        (KEY_ESC, 1) => Some(FallbackKeyAction::Cancel),
        (KEY_ENTER | KEY_KPENTER | KEY_SPACE, 1) => Some(FallbackKeyAction::Commit),
        (KEY_DOWN | KEY_RIGHT, 1 | 2) => Some(FallbackKeyAction::Step(StepDirection::Next)),
        (KEY_UP | KEY_LEFT, 1 | 2) => Some(FallbackKeyAction::Step(StepDirection::Prev)),
        (KEY_HOME, 1) => Some(FallbackKeyAction::SelectFirst),
        (KEY_END, 1) => Some(FallbackKeyAction::SelectLast),
        _ => None,
    }
}

/// Converts discrete or smooth pointer scroll events outside the switcher window
/// into discrete selection steps (`StepDirection::Next` / `StepDirection::Prev`).
#[derive(Debug, Default, Clone)]
pub struct ScrollStepAccumulator {
    accum: f64,
}

impl ScrollStepAccumulator {
    pub fn reset(&mut self) {
        self.accum = 0.0;
    }

    /// Handle a discrete scroll event (`Up`/`Left` -> `Prev`, `Down`/`Right` -> `Next`).
    ///
    /// Returns `None` when `is_emulated` is true: GTK3's Wayland backend emits an
    /// emulated discrete event alongside the real `Smooth` event from the same
    /// pointer frame on toplevel windows with `SMOOTH_SCROLL_MASK`, so ignoring
    /// emulated discrete events prevents stepping 2 entries per mouse wheel notch.
    pub fn push_discrete(
        &mut self,
        dir: StepDirection,
        is_emulated: bool,
    ) -> Option<StepDirection> {
        if is_emulated {
            return None;
        }
        self.accum = 0.0;
        Some(dir)
    }

    /// Handle a smooth scroll delta `(dx, dy)` and optional `is_stop` flag.
    ///
    /// - A single full-detent wheel notch (`|axis| >= 0.999`, e.g. Wayland's `±1.5`
    ///   per 15° click or `±1.0`) advances by exactly 1 step and clears the
    ///   accumulator so consecutive wheel notches never drift into double steps.
    /// - Smaller continuous deltas (touchpad / high-res wheel) accumulate until
    ///   crossing `1.0` per step, resetting on direction reversal or scroll stop.
    pub fn push_smooth(
        &mut self,
        dx: f64,
        dy: f64,
        is_stop: bool,
    ) -> Option<(StepDirection, usize)> {
        let axis = if dy.abs() > 0.001 {
            dy
        } else if dx.abs() > 0.001 {
            dx
        } else {
            if is_stop {
                self.accum = 0.0;
            }
            return None;
        };

        if self.accum != 0.0 && self.accum.signum() != axis.signum() {
            self.accum = 0.0;
        }

        if axis.abs() >= 0.999 {
            self.accum = 0.0;
            let dir = if axis > 0.0 {
                StepDirection::Next
            } else {
                StepDirection::Prev
            };
            return Some((dir, 1));
        }

        self.accum += axis;
        let steps = self.accum.abs().floor() as usize;
        if steps == 0 {
            if is_stop {
                self.accum = 0.0;
            }
            return None;
        }

        let dir = if self.accum > 0.0 {
            StepDirection::Next
        } else {
            StepDirection::Prev
        };
        self.accum -= (steps as f64) * self.accum.signum();
        if is_stop {
            self.accum = 0.0;
        }
        Some((dir, steps))
    }
}

#[cfg(target_os = "linux")]
mod linux_evdev {
    use super::*;
    use std::ffi::CString;
    use std::fs;
    use std::mem::{size_of, MaybeUninit};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::sync::{mpsc, Mutex, OnceLock};
    use std::time::SystemTime;

    // Linux asm-generic/ioctl.h encoding:
    //   _IOC(dir, type, nr, size) = (dir << 30) | (size << 16) | (type << 8) | nr
    //   _IOC_READ = 2, type = 'E' (0x45)
    const IOC_READ: libc::c_ulong = 2;
    const EV_IOC_TYPE: libc::c_ulong = b'E' as libc::c_ulong;

    const fn evioc_read(nr: libc::c_ulong, len: usize) -> libc::c_ulong {
        (IOC_READ << 30) | ((len as libc::c_ulong) << 16) | (EV_IOC_TYPE << 8) | nr
    }

    const EVIOCGBIT_EV: libc::c_ulong = evioc_read(0x20, EV_BITMAP_BYTES);
    const EVIOCGBIT_KEY: libc::c_ulong =
        evioc_read(0x20 + EV_KEY as libc::c_ulong, KEY_BITMAP_BYTES);
    const EVIOCGKEY: libc::c_ulong = evioc_read(0x18, KEY_BITMAP_BYTES);

    /// Close evdev file descriptors on a dedicated background thread.
    ///
    /// Linux's `evdev_release()` calls `synchronize_rcu()` on every `close()`,
    /// blocking for ~4–29 ms per fd. Offloading `drop(fds)` keeps zero evdev
    /// descriptors open at idle while preventing RCU grace periods from stalling
    /// the GTK main thread when opening or hiding the switcher.
    fn close_fds_async(fds: Vec<OwnedFd>) {
        if fds.is_empty() {
            return;
        }
        static CLOSER: OnceLock<mpsc::Sender<Vec<OwnedFd>>> = OnceLock::new();
        let tx = CLOSER.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<Vec<OwnedFd>>();
            let _ = std::thread::Builder::new()
                .name("kanso-evdev-close".to_string())
                .spawn(move || {
                    for batch in rx {
                        drop(batch);
                    }
                });
            tx
        });
        if let Err(err) = tx.send(fds) {
            drop(err.0);
        }
    }

    #[derive(Clone, Default)]
    struct EvdevDeviceList {
        pointer_paths: Vec<PathBuf>,
        alt_keyboard_paths: Vec<PathBuf>,
    }

    #[derive(Default)]
    struct EvdevDeviceCache {
        dev_dir_mtime: Option<SystemTime>,
        devices: EvdevDeviceList,
        initialized: bool,
    }

    fn list_event_devices() -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir("/dev/input") else {
            return Vec::new();
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                let s = name.to_str()?;
                if s.starts_with("event") && s[5..].chars().all(|c| c.is_ascii_digit()) {
                    Some(entry.path())
                } else {
                    None
                }
            })
            .collect();
        paths.sort();
        paths
    }

    fn open_evdev_readonly(path: &Path) -> Result<OwnedFd, i32> {
        let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| libc::EINVAL)?;
        let fd = unsafe {
            libc::open(
                c_path.as_ptr(),
                libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            let err = std::io::Error::last_os_error()
                .raw_os_error()
                .unwrap_or(libc::EIO);
            return Err(err);
        }
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn query_device_key_caps(fd: RawFd) -> Option<[u8; KEY_BITMAP_BYTES]> {
        let mut ev_bits = [0u8; EV_BITMAP_BYTES];
        let rc = unsafe { libc::ioctl(fd, EVIOCGBIT_EV as _, ev_bits.as_mut_ptr()) };
        if rc < 0 || !bit_is_set(&ev_bits, EV_KEY) {
            return None;
        }
        let mut key_bits = [0u8; KEY_BITMAP_BYTES];
        let rc = unsafe { libc::ioctl(fd, EVIOCGBIT_KEY as _, key_bits.as_mut_ptr()) };
        if rc < 0 {
            return None;
        }
        Some(key_bits)
    }

    fn query_key_state(fd: RawFd) -> Option<[u8; KEY_BITMAP_BYTES]> {
        let mut key_state = [0u8; KEY_BITMAP_BYTES];
        let rc = unsafe { libc::ioctl(fd, EVIOCGKEY as _, key_state.as_mut_ptr()) };
        if rc < 0 {
            return None;
        }
        Some(key_state)
    }

    /// Classify an `/dev/input/eventN` device into `(has_alt, has_pointer_button)`
    /// via `/sys/class/input/eventN/device/capabilities/{ev,key}` without opening
    /// the evdev character device (avoiding USB HID wakeups and `synchronize_rcu()`
    /// close stalls on non-input devices like RGB controllers or HDMI audio jacks).
    fn classify_event_device(path: &Path, fallback_close_bag: &mut Vec<OwnedFd>) -> (bool, bool) {
        let word_bits = usize::BITS;
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            let caps_dir = PathBuf::from("/sys/class/input")
                .join(name)
                .join("device")
                .join("capabilities");
            if let Ok(ev_raw) = fs::read_to_string(caps_dir.join("ev")) {
                if !sysfs_ev_has_key(&ev_raw, word_bits) {
                    return (false, false);
                }
                if let Ok(key_raw) = fs::read_to_string(caps_dir.join("key")) {
                    return (
                        sysfs_key_has_alt(&key_raw, word_bits),
                        sysfs_key_has_pointer_button(&key_raw, word_bits),
                    );
                }
                return (false, false);
            }
        }

        // Fallback when sysfs capabilities are unavailable (e.g., restricted container).
        let Ok(fd) = open_evdev_readonly(path) else {
            return (false, false);
        };
        let result = query_device_key_caps(fd.as_raw_fd())
            .map(|caps| (bitmap_has_alt(&caps), bitmap_has_pointer_button(&caps)))
            .unwrap_or((false, false));
        fallback_close_bag.push(fd);
        result
    }

    fn scan_evdev_devices() -> EvdevDeviceList {
        let mut list = EvdevDeviceList::default();
        let mut fallback_fds = Vec::new();
        for path in list_event_devices() {
            let (has_alt, has_btn) = classify_event_device(&path, &mut fallback_fds);
            if has_btn {
                list.pointer_paths.push(path.clone());
            }
            if has_alt {
                list.alt_keyboard_paths.push(path);
            }
        }
        close_fds_async(fallback_fds);
        list
    }

    fn cached_evdev_devices(force_refresh: bool) -> EvdevDeviceList {
        static CACHE: OnceLock<Mutex<EvdevDeviceCache>> = OnceLock::new();
        let mutex = CACHE.get_or_init(|| Mutex::new(EvdevDeviceCache::default()));
        let current_mtime = fs::metadata("/dev/input").and_then(|m| m.modified()).ok();

        let Ok(mut guard) = mutex.lock() else {
            return scan_evdev_devices();
        };
        if !force_refresh && guard.initialized && guard.dev_dir_mtime == current_mtime {
            return guard.devices.clone();
        }

        let scanned = scan_evdev_devices();
        guard.dev_dir_mtime = current_mtime;
        guard.devices = scanned.clone();
        guard.initialized = true;
        scanned
    }

    fn is_device_gone_errno(err: i32) -> bool {
        err == libc::ENOENT || err == libc::ENODEV
    }

    /// Perform an ultra-low-latency one-shot query of physical pointer buttons (and
    /// Alt keys only when a pointer drag button is held) using cached sysfs-filtered
    /// `/dev/input/event*` paths and background `close()` offloading.
    pub fn probe_evdev_input() -> InputProbe {
        for attempt in 0..2 {
            let devices = cached_evdev_devices(attempt > 0);
            let mut opened_fds = Vec::new();
            let mut pointer_button_held = false;
            let mut saw_alt_keyboard = false;
            let mut alt_down = false;
            let mut stale_device = false;
            let mut combo_alt_checked: Vec<PathBuf> = Vec::new();

            for path in &devices.pointer_paths {
                let fd = match open_evdev_readonly(path) {
                    Ok(fd) => fd,
                    Err(err) => {
                        if is_device_gone_errno(err) {
                            stale_device = true;
                        }
                        continue;
                    }
                };
                let raw = fd.as_raw_fd();
                if let Some(state) = query_key_state(raw) {
                    if bitmap_has_pointer_button(&state) {
                        pointer_button_held = true;
                    }
                    if devices.alt_keyboard_paths.contains(path) {
                        saw_alt_keyboard = true;
                        if bitmap_has_alt(&state) {
                            alt_down = true;
                        }
                        combo_alt_checked.push(path.clone());
                    }
                }
                opened_fds.push(fd);
            }

            if stale_device && attempt == 0 {
                close_fds_async(opened_fds);
                continue;
            }

            // Fast path (99.9% of Alt+Tab presses): no drag button is held, so
            // `decide_open_input_mode()` always chooses `Normal` without needing
            // to open any keyboard devices.
            if !pointer_button_held {
                close_fds_async(opened_fds);
                return InputProbe {
                    pointer_button_held: false,
                    alt_held: None,
                };
            }

            // Drag active: query Alt key state across keyboard devices so fast
            // Alt+Tab taps during a drag commit immediately without flashing UI.
            for path in &devices.alt_keyboard_paths {
                if combo_alt_checked.contains(path) {
                    continue;
                }
                let fd = match open_evdev_readonly(path) {
                    Ok(fd) => fd,
                    Err(err) => {
                        if is_device_gone_errno(err) {
                            stale_device = true;
                        }
                        continue;
                    }
                };
                if let Some(state) = query_key_state(fd.as_raw_fd()) {
                    saw_alt_keyboard = true;
                    if bitmap_has_alt(&state) {
                        alt_down = true;
                    }
                }
                opened_fds.push(fd);
            }

            close_fds_async(opened_fds);

            if stale_device && attempt == 0 {
                continue;
            }

            return InputProbe {
                pointer_button_held: true,
                alt_held: if saw_alt_keyboard {
                    Some(alt_down)
                } else {
                    None
                },
            };
        }

        InputProbe::default()
    }

    /// Transient non-blocking monitor over Alt-capable `/dev/input/event*` keyboards.
    /// Opened only while `kanso-switcher` is visible without Wayland keyboard focus,
    /// and dropped immediately on hide or `wl_keyboard.enter` (closing fds off-thread).
    pub struct EvdevKeyboardMonitor {
        fds: Vec<OwnedFd>,
    }

    impl Drop for EvdevKeyboardMonitor {
        fn drop(&mut self) {
            let fds = std::mem::take(&mut self.fds);
            close_fds_async(fds);
        }
    }

    impl EvdevKeyboardMonitor {
        pub fn open() -> Self {
            for attempt in 0..2 {
                let devices = cached_evdev_devices(attempt > 0);
                let mut fds = Vec::new();
                let mut stale_device = false;
                for path in &devices.alt_keyboard_paths {
                    match open_evdev_readonly(path) {
                        Ok(fd) => fds.push(fd),
                        Err(err) if is_device_gone_errno(err) => stale_device = true,
                        Err(_) => {}
                    }
                }
                if stale_device && attempt == 0 {
                    close_fds_async(fds);
                    continue;
                }
                return Self { fds };
            }
            Self { fds: Vec::new() }
        }

        pub fn is_empty(&self) -> bool {
            self.fds.is_empty()
        }

        pub fn raw_fds(&self) -> Vec<RawFd> {
            self.fds.iter().map(AsRawFd::as_raw_fd).collect()
        }

        /// Query live kernel key state across all watched keyboards via `EVIOCGKEY`.
        pub fn is_alt_held(&self) -> Option<bool> {
            self.any_key_held(bitmap_has_alt)
        }

        pub fn is_super_held(&self) -> Option<bool> {
            self.any_key_held(bitmap_has_super)
        }

        pub fn is_shift_held(&self) -> Option<bool> {
            self.any_key_held(bitmap_has_shift)
        }

        fn any_key_held(&self, pred: fn(&[u8]) -> bool) -> Option<bool> {
            let mut queried = false;
            for fd in &self.fds {
                if let Some(state) = query_key_state(fd.as_raw_fd()) {
                    queried = true;
                    if pred(&state) {
                        return Some(true);
                    }
                }
            }
            if queried {
                Some(false)
            } else {
                None
            }
        }

        /// Drain all queued `input_event` records from `target_fd` (or all fds if `None`).
        ///
        /// When an Alt key release is observed, double-checks `is_alt_held()` across
        /// all keyboards so releasing one Alt key while the other remains held does
        /// not prematurely emit `FallbackKeyAction::AltReleased`.
        pub fn drain_events(&self, target_fd: Option<RawFd>) -> Vec<FallbackKeyAction> {
            let mut actions = Vec::new();
            let ev_size = size_of::<libc::input_event>();

            for fd in &self.fds {
                let raw = fd.as_raw_fd();
                if let Some(only) = target_fd {
                    if raw != only {
                        continue;
                    }
                }

                loop {
                    let mut ev = MaybeUninit::<libc::input_event>::uninit();
                    let n = unsafe { libc::read(raw, ev.as_mut_ptr().cast(), ev_size) };
                    if n < 0 {
                        let err = std::io::Error::last_os_error();
                        if err.raw_os_error() == Some(libc::EINTR) {
                            continue;
                        }
                        break;
                    }
                    if (n as usize) < ev_size {
                        break;
                    }
                    let ev = unsafe { ev.assume_init() };
                    if ev.type_ != EV_KEY {
                        continue;
                    }
                    let alt_held = self.is_alt_held() == Some(true);
                    let super_held = self.is_super_held() == Some(true);
                    let shift_held = self.is_shift_held() == Some(true);
                    if let Some(action) = map_evdev_key_event_with_mods(
                        ev.code, ev.value, alt_held, super_held, shift_held,
                    ) {
                        if action == FallbackKeyAction::AltReleased && alt_held {
                            continue;
                        }
                        actions.push(action);
                    }
                }
            }

            actions
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod linux_evdev {
    use super::*;

    pub fn probe_evdev_input() -> InputProbe {
        InputProbe::default()
    }

    pub struct EvdevKeyboardMonitor;

    impl EvdevKeyboardMonitor {
        pub fn open() -> Self {
            Self
        }

        pub fn is_empty(&self) -> bool {
            true
        }

        pub fn raw_fds(&self) -> Vec<i32> {
            Vec::new()
        }

        pub fn is_alt_held(&self) -> Option<bool> {
            None
        }

        pub fn is_super_held(&self) -> Option<bool> {
            None
        }

        pub fn is_shift_held(&self) -> Option<bool> {
            None
        }

        pub fn drain_events(&self, _target_fd: Option<i32>) -> Vec<FallbackKeyAction> {
            Vec::new()
        }
    }
}

pub use linux_evdev::{probe_evdev_input, EvdevKeyboardMonitor};

#[cfg(test)]
mod tests {
    use super::*;

    fn set_bit(bitmap: &mut [u8], code: u16) {
        let idx = (code / 8) as usize;
        let bit = code % 8;
        bitmap[idx] |= 1u8 << bit;
    }

    #[test]
    fn bit_helpers_detect_alt_and_pointer_buttons() {
        let mut bits = [0u8; KEY_BITMAP_BYTES];
        assert!(!bitmap_has_alt(&bits));
        assert!(!bitmap_has_pointer_button(&bits));

        set_bit(&mut bits, KEY_LEFTALT);
        assert!(bitmap_has_alt(&bits));
        assert!(!bitmap_has_pointer_button(&bits));

        let mut right_alt = [0u8; KEY_BITMAP_BYTES];
        set_bit(&mut right_alt, KEY_RIGHTALT);
        assert!(bitmap_has_alt(&right_alt));

        for btn in [BTN_LEFT, BTN_RIGHT, BTN_MIDDLE, BTN_TOUCH] {
            let mut b = [0u8; KEY_BITMAP_BYTES];
            set_bit(&mut b, btn);
            assert!(
                bitmap_has_pointer_button(&b),
                "expected button {btn:#x} to be detected"
            );
            assert!(!bitmap_has_alt(&b));
        }

        // Out-of-bounds bit safely returns false.
        assert!(!bit_is_set(&[0xffu8; 4], BTN_LEFT));
    }

    #[test]
    fn open_input_mode_handles_normal_drag_fast_tap_and_unreadable_evdev() {
        // Normal (no button held): always Normal regardless of Alt state.
        assert_eq!(
            decide_open_input_mode(
                true,
                InputProbe {
                    pointer_button_held: false,
                    alt_held: Some(true),
                }
            ),
            OpenInputMode::Normal
        );
        assert_eq!(
            decide_open_input_mode(
                true,
                InputProbe {
                    pointer_button_held: false,
                    alt_held: Some(false),
                }
            ),
            OpenInputMode::Normal
        );
        assert_eq!(
            decide_open_input_mode(
                true,
                InputProbe {
                    pointer_button_held: false,
                    alt_held: None,
                }
            ),
            OpenInputMode::Normal
        );

        // Drag active + Alt still held -> DragPassthrough overlay.
        assert_eq!(
            decide_open_input_mode(
                true,
                InputProbe {
                    pointer_button_held: true,
                    alt_held: Some(true),
                }
            ),
            OpenInputMode::DragPassthrough
        );

        // Drag active + Alt unknown (keyboard unreadable) -> DragPassthrough (never misfire commit).
        assert_eq!(
            decide_open_input_mode(
                true,
                InputProbe {
                    pointer_button_held: true,
                    alt_held: None,
                }
            ),
            OpenInputMode::DragPassthrough
        );

        // Drag active + fast Alt+Tab tap (Alt already released) in hold_mode -> ImmediateCommitDuringDrag.
        assert_eq!(
            decide_open_input_mode(
                true,
                InputProbe {
                    pointer_button_held: true,
                    alt_held: Some(false),
                }
            ),
            OpenInputMode::ImmediateCommitDuringDrag
        );

        // Drag active + interactive `kanso-switcher show` (hold_mode = false) -> stay open in DragPassthrough.
        assert_eq!(
            decide_open_input_mode(
                false,
                InputProbe {
                    pointer_button_held: true,
                    alt_held: Some(false),
                }
            ),
            OpenInputMode::DragPassthrough
        );
    }

    #[test]
    fn fallback_key_mapping_commits_on_alt_release_and_ignores_tab() {
        assert_eq!(
            map_evdev_key_event(KEY_LEFTALT, 0),
            Some(FallbackKeyAction::AltReleased)
        );
        assert_eq!(
            map_evdev_key_event(KEY_RIGHTALT, 0),
            Some(FallbackKeyAction::AltReleased)
        );
        // Pressing or repeating Alt should not trigger release.
        assert_eq!(map_evdev_key_event(KEY_LEFTALT, 1), None);
        assert_eq!(map_evdev_key_event(KEY_LEFTALT, 2), None);

        // Navigation, commit, and cancel keys.
        assert_eq!(
            map_evdev_key_event(KEY_ESC, 1),
            Some(FallbackKeyAction::Cancel)
        );
        assert_eq!(map_evdev_key_event(KEY_ESC, 0), None);
        assert_eq!(
            map_evdev_key_event(KEY_ENTER, 1),
            Some(FallbackKeyAction::Commit)
        );
        assert_eq!(
            map_evdev_key_event(KEY_KPENTER, 1),
            Some(FallbackKeyAction::Commit)
        );
        assert_eq!(
            map_evdev_key_event(KEY_SPACE, 1),
            Some(FallbackKeyAction::Commit)
        );
        assert_eq!(
            map_evdev_key_event(KEY_DOWN, 1),
            Some(FallbackKeyAction::Step(StepDirection::Next))
        );
        assert_eq!(
            map_evdev_key_event(KEY_RIGHT, 2),
            Some(FallbackKeyAction::Step(StepDirection::Next))
        );
        assert_eq!(
            map_evdev_key_event(KEY_UP, 1),
            Some(FallbackKeyAction::Step(StepDirection::Prev))
        );
        assert_eq!(
            map_evdev_key_event(KEY_LEFT, 2),
            Some(FallbackKeyAction::Step(StepDirection::Prev))
        );
        assert_eq!(
            map_evdev_key_event(KEY_HOME, 1),
            Some(FallbackKeyAction::SelectFirst)
        );
        assert_eq!(
            map_evdev_key_event(KEY_END, 1),
            Some(FallbackKeyAction::SelectLast)
        );

        // KEY_TAB (15) must be ignored so Wayfire [command] never double-steps.
        assert_eq!(map_evdev_key_event(15, 1), None);
        assert_eq!(map_evdev_key_event(15, 0), None);
    }

    #[test]
    fn fallback_key_mapping_switches_to_scale_or_expo_only_when_alt_and_super_held() {
        let mut bits = [0u8; KEY_BITMAP_BYTES];
        assert!(!bitmap_has_super(&bits));
        assert!(!bitmap_has_shift(&bits));
        set_bit(&mut bits, KEY_LEFTMETA);
        set_bit(&mut bits, KEY_RIGHTSHIFT);
        assert!(bitmap_has_super(&bits));
        assert!(bitmap_has_shift(&bits));

        // Alt+Super+Tab -> scale, Alt+Super+Shift+Tab -> scale all workspaces, Alt+Super+Esc -> expo
        assert_eq!(
            map_evdev_key_event_with_mods(KEY_TAB, 1, true, true, false),
            Some(FallbackKeyAction::SwitchToScale {
                all_workspaces: false
            })
        );
        assert_eq!(
            map_evdev_key_event_with_mods(KEY_TAB, 1, true, true, true),
            Some(FallbackKeyAction::SwitchToScale {
                all_workspaces: true
            })
        );
        assert_eq!(
            map_evdev_key_event_with_mods(KEY_ESC, 1, true, true, false),
            Some(FallbackKeyAction::SwitchToExpo)
        );

        // Without Alt held, Wayfire's own bindings handle Super+Tab/Super+Esc directly so evdev
        // must never double-toggle them.
        assert_eq!(
            map_evdev_key_event_with_mods(KEY_TAB, 1, false, true, false),
            None
        );
        assert_eq!(
            map_evdev_key_event_with_mods(KEY_ESC, 1, false, true, false),
            Some(FallbackKeyAction::Cancel)
        );
        // Without Super held, Alt+Tab stays ignored by evdev and Esc cancels.
        assert_eq!(
            map_evdev_key_event_with_mods(KEY_TAB, 1, true, false, false),
            None
        );
        assert_eq!(
            map_evdev_key_event_with_mods(KEY_ESC, 1, true, false, false),
            Some(FallbackKeyAction::Cancel)
        );
    }

    #[test]
    fn scroll_step_accumulator_steps_one_per_mouse_notch_without_drift() {
        let mut acc = ScrollStepAccumulator::default();
        // Standard Wayland 15-degree mouse wheel emits an emulated discrete event
        // followed by a Smooth dy = ±1.5 event in the same frame; only 1 step must fire.
        for _ in 0..5 {
            assert_eq!(acc.push_discrete(StepDirection::Next, true), None);
            assert_eq!(
                acc.push_smooth(0.0, 1.5, false),
                Some((StepDirection::Next, 1))
            );
        }
        for _ in 0..5 {
            assert_eq!(acc.push_discrete(StepDirection::Prev, true), None);
            assert_eq!(
                acc.push_smooth(0.0, -1.5, false),
                Some((StepDirection::Prev, 1))
            );
        }
        // Genuine non-emulated discrete scroll events still step once.
        assert_eq!(
            acc.push_discrete(StepDirection::Next, false),
            Some(StepDirection::Next)
        );
        assert_eq!(
            acc.push_discrete(StepDirection::Prev, false),
            Some(StepDirection::Prev)
        );
    }

    #[test]
    fn scroll_step_accumulator_accumulates_fractional_deltas_and_resets_on_stop_or_reverse() {
        let mut acc = ScrollStepAccumulator::default();
        assert_eq!(acc.push_smooth(0.0, 0.4, false), None);
        assert_eq!(acc.push_smooth(0.0, 0.4, false), None);
        assert_eq!(
            acc.push_smooth(0.0, 0.4, false),
            Some((StepDirection::Next, 1))
        );
        // Remaining 0.2 residue is cleared on stop.
        assert_eq!(acc.push_smooth(0.0, 0.0, true), None);
        assert_eq!(acc.push_smooth(0.0, 0.85, false), None);

        // Reversing direction clears positive residue immediately.
        assert_eq!(acc.push_smooth(0.0, -0.6, false), None);
        assert_eq!(
            acc.push_smooth(0.0, -0.5, false),
            Some((StepDirection::Prev, 1))
        );

        // Horizontal smooth deltas also work when dy is 0.
        acc.reset();
        assert_eq!(
            acc.push_smooth(1.0, 0.0, false),
            Some((StepDirection::Next, 1))
        );
        assert_eq!(
            acc.push_smooth(-1.0, 0.0, false),
            Some((StepDirection::Prev, 1))
        );
    }

    #[test]
    fn sysfs_capability_bitmaps_detect_ev_key_alt_and_pointer_buttons() {
        // Real 64-bit sysfs EV bitmaps:
        // - Keyboard: 120013 (bit 1 = EV_KEY set)
        // - RGB controller (MSI Mystic Light): 9 (bits 0 and 3 only, no EV_KEY)
        // - HDMI audio jack: 21 (bits 0 and 5 only, no EV_KEY)
        assert!(sysfs_ev_has_key("120013", 64));
        assert!(sysfs_ev_has_key("17", 64));
        assert!(!sysfs_ev_has_key("9", 64));
        assert!(!sysfs_ev_has_key("21", 64));
        assert!(!sysfs_ev_has_key("", 64));

        // 64-bit word 0 covers codes 0..63 (KEY_LEFTALT = 56 -> 1 << 56),
        // word 1 covers codes 64..127 (KEY_RIGHTALT = 100 -> bit 36 -> 1 << 36),
        // word 4 covers codes 256..319 (BTN_LEFT = 272 -> bit 16 -> 1 << 16).
        let left_alt_64 = format!("{:x}", 1u64 << 56);
        assert!(sysfs_key_has_alt(&left_alt_64, 64));
        assert!(!sysfs_key_has_pointer_button(&left_alt_64, 64));

        let right_alt_64 = format!("{:x} 0", 1u64 << (KEY_RIGHTALT - 64));
        assert!(sysfs_key_has_alt(&right_alt_64, 64));
        assert!(!sysfs_key_has_pointer_button(&right_alt_64, 64));

        let mouse_btn_left_64 = format!("{:x} 0 0 0 0", 1u64 << (BTN_LEFT - 256));
        assert!(sysfs_key_has_pointer_button(&mouse_btn_left_64, 64));
        assert!(!sysfs_key_has_alt(&mouse_btn_left_64, 64));

        // Power button (code 116 -> word 1 bit 52): neither Alt nor pointer button.
        let power_btn_64 = format!("{:x} 0", 1u64 << (116 - 64));
        assert!(!sysfs_key_has_alt(&power_btn_64, 64));
        assert!(!sysfs_key_has_pointer_button(&power_btn_64, 64));

        // 32-bit word layout check (KEY_LEFTALT = 56 -> word 1 bit 24; BTN_TOUCH = 330 -> word 10 bit 10).
        let left_alt_32 = format!("{:x} 0", 1u64 << (KEY_LEFTALT - 32));
        assert!(sysfs_key_has_alt(&left_alt_32, 32));
        let touch_32 = format!("{:x} 0 0 0 0 0 0 0 0 0 0", 1u64 << (BTN_TOUCH - 320));
        assert!(sysfs_key_has_pointer_button(&touch_32, 32));
    }
}
