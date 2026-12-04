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
pub const KEY_ENTER: u16 = 28;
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

/// Returns true if any primary mouse/touch drag button is set in `bitmap`.
pub fn bitmap_has_pointer_button(bitmap: &[u8]) -> bool {
    bit_is_set(bitmap, BTN_LEFT)
        || bit_is_set(bitmap, BTN_RIGHT)
        || bit_is_set(bitmap, BTN_MIDDLE)
        || bit_is_set(bitmap, BTN_TOUCH)
}

/// Map a raw evdev `EV_KEY` `(code, value)` event to a fallback switcher action.
///
/// Intentionally ignores `KEY_TAB` (Wayfire `[command]` bindings remain the single
/// source of truth for `<alt> KEY_TAB` / `<alt> <shift> KEY_TAB`, preventing any
/// double-stepping).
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

    fn open_evdev_readonly(path: &Path) -> Option<OwnedFd> {
        let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
        let fd = unsafe {
            libc::open(
                c_path.as_ptr(),
                libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return None;
        }
        Some(unsafe { OwnedFd::from_raw_fd(fd) })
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

    /// Perform a fast one-shot query of physical pointer buttons and Alt keys
    /// across all readable `/dev/input/event*` devices (closes every fd immediately).
    pub fn probe_evdev_input() -> InputProbe {
        let mut pointer_button_held = false;
        let mut saw_alt_keyboard = false;
        let mut alt_down = false;

        for path in list_event_devices() {
            let Some(fd) = open_evdev_readonly(&path) else {
                continue;
            };
            let raw = fd.as_raw_fd();
            let Some(caps) = query_device_key_caps(raw) else {
                continue;
            };
            let has_alt = bitmap_has_alt(&caps);
            let has_btn = bitmap_has_pointer_button(&caps);
            if !has_alt && !has_btn {
                continue;
            }
            let Some(state) = query_key_state(raw) else {
                continue;
            };
            if has_alt {
                saw_alt_keyboard = true;
                if bitmap_has_alt(&state) {
                    alt_down = true;
                }
            }
            if has_btn && bitmap_has_pointer_button(&state) {
                pointer_button_held = true;
            }
        }

        InputProbe {
            pointer_button_held,
            alt_held: if saw_alt_keyboard {
                Some(alt_down)
            } else {
                None
            },
        }
    }

    /// Transient non-blocking monitor over Alt-capable `/dev/input/event*` keyboards.
    /// Opened only while `kanso-switcher` is visible without Wayland keyboard focus,
    /// and dropped immediately on hide or `wl_keyboard.enter`.
    pub struct EvdevKeyboardMonitor {
        fds: Vec<OwnedFd>,
    }

    impl EvdevKeyboardMonitor {
        pub fn open() -> Self {
            let mut fds = Vec::new();
            for path in list_event_devices() {
                let Some(fd) = open_evdev_readonly(&path) else {
                    continue;
                };
                if let Some(caps) = query_device_key_caps(fd.as_raw_fd()) {
                    if bitmap_has_alt(&caps) {
                        fds.push(fd);
                    }
                }
            }
            Self { fds }
        }

        pub fn is_empty(&self) -> bool {
            self.fds.is_empty()
        }

        pub fn raw_fds(&self) -> Vec<RawFd> {
            self.fds.iter().map(AsRawFd::as_raw_fd).collect()
        }

        /// Query live kernel key state across all watched keyboards via `EVIOCGKEY`.
        pub fn is_alt_held(&self) -> Option<bool> {
            let mut queried = false;
            for fd in &self.fds {
                if let Some(state) = query_key_state(fd.as_raw_fd()) {
                    queried = true;
                    if bitmap_has_alt(&state) {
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
                    if let Some(action) = map_evdev_key_event(ev.code, ev.value) {
                        if action == FallbackKeyAction::AltReleased
                            && self.is_alt_held() == Some(true)
                        {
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
}
