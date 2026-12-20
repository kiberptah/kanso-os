//! Raised sliding selector inside a recessed track.
use gtk::{gdk, glib, prelude::*};
use std::{cell::Cell, rc::Rc};

const SLIDE_US: f64 = 170_000.;

fn eased_position(start: f64, end: f64, elapsed_us: i64) -> (f64, bool) {
    let t = (elapsed_us.max(0) as f64 / SLIDE_US).min(1.);
    let pos = end + (start - end) * (1. - t).powi(3);
    (pos, t >= 1.)
}

fn face_span(total_width: i32, count: usize, pos: f64, rtl: bool) -> (f64, f64) {
    if total_width <= 0 || count == 0 {
        return (0., 0.);
    }
    let count_f = count as f64;
    let clamped = pos.clamp(0., count_f - 1.);
    let visual = if rtl { count_f - 1. - clamped } else { clamped };
    let width = f64::from(total_width) / count_f;
    let x = (width * visual).round();
    let right = (width * (visual + 1.)).round().min(f64::from(total_width));
    (x, (right - x).max(0.))
}

fn next_sensitive(buttons: &[gtk::RadioButton], index: usize, delta: isize) -> Option<usize> {
    let mut current = index as isize + delta;
    while current >= 0 && (current as usize) < buttons.len() {
        let candidate = current as usize;
        if buttons[candidate].is_sensitive() {
            return Some(candidate);
        }
        current += delta;
    }
    None
}

fn first_sensitive(buttons: &[gtk::RadioButton]) -> Option<usize> {
    buttons.iter().position(|b| b.is_sensitive())
}

fn last_sensitive(buttons: &[gtk::RadioButton]) -> Option<usize> {
    buttons.iter().rposition(|b| b.is_sensitive())
}

enum SegmentItem<'a> {
    Label(&'a str),
    IconLabel(&'a str, &'a str),
    IconOnly(&'a str, &'a str),
}

/// Mutually exclusive choices rendered with a sliding raised face in a recessed well.
#[derive(Clone)]
pub struct Segmented {
    well: gtk::Box,
    strip: gtk::Box,
    buttons: Vec<gtk::RadioButton>,
    pos: Rc<Cell<f64>>,
    updating: Rc<Cell<bool>>,
}

impl Segmented {
    pub fn new(labels: &[&str], initial: usize) -> Self {
        let items: Vec<_> = labels.iter().copied().map(SegmentItem::Label).collect();
        Self::from_items(&items, initial)
    }

    pub fn with_icons(items: &[(&str, &str)], initial: usize) -> Self {
        let mapped: Vec<_> = items
            .iter()
            .copied()
            .map(|(symbol, text)| SegmentItem::IconLabel(symbol, text))
            .collect();
        Self::from_items(&mapped, initial)
    }

    /// Mutually exclusive icon-only choices, each paired with a tooltip and accessible name.
    pub fn icon_only(items: &[(&str, &str)], initial: usize) -> Self {
        let mapped: Vec<_> = items
            .iter()
            .copied()
            .map(|(symbol, description)| SegmentItem::IconOnly(symbol, description))
            .collect();
        let seg = Self::from_items(&mapped, initial);
        seg.well.style_context().add_class("ku-icon-only");
        seg
    }

    fn from_items(items: &[SegmentItem<'_>], initial: usize) -> Self {
        let well = crate::styled(crate::column(0), "ku-segmented");
        let strip = crate::styled(
            gtk::Box::new(gtk::Orientation::Horizontal, 0),
            "ku-segmented-strip",
        );
        strip.set_homogeneous(true);

        let selected = if items.is_empty() {
            0
        } else {
            initial.min(items.len() - 1)
        };
        let mut buttons = Vec::with_capacity(items.len());
        let mut first: Option<gtk::RadioButton> = None;

        for (i, item) in items.iter().enumerate() {
            let button = match (item, &first) {
                (SegmentItem::Label(text), None) => gtk::RadioButton::with_label(text),
                (SegmentItem::Label(text), Some(peer)) => {
                    gtk::RadioButton::with_label_from_widget(peer, text)
                }
                (SegmentItem::IconLabel(symbol, text), peer) => {
                    let b = peer
                        .as_ref()
                        .map(gtk::RadioButton::from_widget)
                        .unwrap_or_default();
                    let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                    content.set_halign(gtk::Align::Center);
                    content.set_valign(gtk::Align::Center);
                    let glyph = crate::icon(symbol);
                    glyph.set_pixel_size(14);
                    let caption = gtk::Label::new(Some(text));
                    content.pack_start(&glyph, false, false, 0);
                    content.pack_start(&caption, false, false, 0);
                    b.add(&content);
                    if let Some(a) = b.accessible() {
                        a.set_name(text);
                    }
                    b
                }
                (SegmentItem::IconOnly(symbol, description), peer) => {
                    let b = peer
                        .as_ref()
                        .map(gtk::RadioButton::from_widget)
                        .unwrap_or_default();
                    let glyph = crate::icon(symbol);
                    glyph.set_pixel_size(14);
                    glyph.set_halign(gtk::Align::Center);
                    glyph.set_valign(gtk::Align::Center);
                    b.add(&glyph);
                    b.set_tooltip_text(Some(description));
                    if let Some(a) = b.accessible() {
                        a.set_name(description);
                    }
                    b
                }
            };
            button.set_mode(false);
            if first.is_none() {
                first = Some(button.clone());
            }
            if i == selected {
                button.set_active(true);
            }
            let button = crate::styled(button, "ku-button kanso-body-medium");
            strip.add(&button);
            buttons.push(button);
        }

        let pos = Rc::new(Cell::new(selected as f64));
        let count = buttons.len();
        if count > 0 {
            // Paint below the native radio labels so movement never shifts hit targets.
            let current = pos.clone();
            strip.connect_draw(move |strip, cr| {
                let (x, width) = face_span(
                    strip.allocated_width(),
                    count,
                    current.get(),
                    strip.direction() == gtk::TextDirection::Rtl,
                );
                let height = f64::from(strip.allocated_height()) - 1.;
                if width > 0. && height > 0. {
                    let style = strip.style_context();
                    style.save();
                    style.add_class("ku-segment-face");
                    gtk::render_background(&style, cr, x, 0., width, height);
                    style.restore();
                }
                glib::Propagation::Proceed
            });
        }

        let generation = Rc::new(Cell::new(0u64));
        for (i, button) in buttons.iter().enumerate() {
            let pos = pos.clone();
            let generation = generation.clone();
            let strip_ref = strip.downgrade();
            button.connect_toggled(move |button| {
                if !button.is_active() {
                    return;
                }
                let Some(strip) = strip_ref.upgrade() else {
                    return;
                };
                let id = generation.get().wrapping_add(1);
                generation.set(id);
                let end = i as f64;
                let start = pos.get();
                let animations = strip
                    .settings()
                    .is_some_and(|s| s.is_gtk_enable_animations());
                if !strip.is_mapped() || !animations || (start - end).abs() < 1e-4 {
                    pos.set(end);
                    strip.queue_draw();
                    return;
                }
                let pos = pos.clone();
                let generation = generation.clone();
                let first_frame = Cell::new(None);
                strip.add_tick_callback(move |strip, clock| {
                    if generation.get() != id {
                        return glib::ControlFlow::Break;
                    }
                    let enabled = strip
                        .settings()
                        .is_some_and(|s| s.is_gtk_enable_animations());
                    if !strip.is_mapped() || !enabled {
                        pos.set(end);
                        strip.queue_draw();
                        return glib::ControlFlow::Break;
                    }
                    let now = clock.frame_time();
                    let origin = first_frame.get().unwrap_or(now);
                    first_frame.set(Some(origin));
                    let (next_pos, done) = eased_position(start, end, now - origin);
                    pos.set(next_pos);
                    strip.queue_draw();
                    if done {
                        glib::ControlFlow::Break
                    } else {
                        glib::ControlFlow::Continue
                    }
                });
            });

            let peers = buttons.clone();
            button.connect_key_press_event(move |button, event| {
                use gdk::keys::constants as key;
                let mods = event.state() & gtk::accelerator_get_default_mod_mask();
                if !mods.is_empty() {
                    return glib::Propagation::Proceed;
                }
                let rtl = button.direction() == gtk::TextDirection::Rtl;
                let target = match event.keyval() {
                    key::Left | key::KP_Left => next_sensitive(&peers, i, if rtl { 1 } else { -1 }),
                    key::Right | key::KP_Right => {
                        next_sensitive(&peers, i, if rtl { -1 } else { 1 })
                    }
                    key::Home | key::KP_Home => first_sensitive(&peers),
                    key::End | key::KP_End => last_sensitive(&peers),
                    _ => return glib::Propagation::Proceed,
                };
                let Some(next_idx) = target else {
                    return glib::Propagation::Proceed;
                };
                let next = &peers[next_idx];
                next.grab_focus();
                next.set_active(true);
                if let Some(window) = next
                    .toplevel()
                    .and_then(|w| w.downcast::<gtk::Window>().ok())
                {
                    window.set_focus_visible(true);
                }
                glib::Propagation::Stop
            });
        }

        well.add(&strip);
        Self {
            well,
            strip,
            buttons,
            pos,
            updating: Rc::new(Cell::new(false)),
        }
    }

    /// Use the system accent for the selected face and its contrasting foreground.
    pub fn accented(self) -> Self {
        self.well.style_context().add_class("ku-accented");
        self
    }

    /// Use compact toolbar height (30 px at default text size).
    pub fn compact(self) -> Self {
        self.well.style_context().add_class("ku-compact");
        for button in &self.buttons {
            button.style_context().add_class("ku-compact");
        }
        self
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.well
    }

    pub fn strip(&self) -> &gtk::Box {
        &self.strip
    }

    pub fn buttons(&self) -> &[gtk::RadioButton] {
        &self.buttons
    }

    pub fn active(&self) -> usize {
        self.buttons
            .iter()
            .position(ToggleButtonExt::is_active)
            .unwrap_or(0)
    }

    /// Current normalized position of the raised sliding face (`0.0..=(len - 1)`).
    pub fn face_position(&self) -> f64 {
        self.pos.get()
    }

    /// Activate `index` and fire registered `connect_changed` callbacks if it changed.
    pub fn select(&self, index: usize) {
        if let Some(button) = self.buttons.get(index) {
            button.set_active(true);
        }
    }

    /// Activate `index` without firing `connect_changed` callbacks.
    pub fn set_active_quiet(&self, index: usize) {
        let Some(button) = self.buttons.get(index) else {
            return;
        };
        let previous = self.updating.replace(true);
        button.set_active(true);
        self.updating.set(previous);
    }

    pub fn set_sensitive_at(&self, index: usize, sensitive: bool) {
        if let Some(button) = self.buttons.get(index) {
            button.set_sensitive(sensitive);
        }
    }

    pub fn connect_changed(&self, on_change: impl Fn(usize) + 'static) {
        let callback = Rc::new(on_change);
        for (i, button) in self.buttons.iter().enumerate() {
            let updating = self.updating.clone();
            let callback = callback.clone();
            button.connect_toggled(move |button| {
                if button.is_active() && !updating.get() {
                    callback(i);
                }
            });
        }
    }
}

pub fn segmented(labels: &[&str], initial: usize) -> Segmented {
    Segmented::new(labels, initial)
}

#[cfg(test)]
mod tests {
    use super::{eased_position, face_span, SLIDE_US};

    #[test]
    fn easing_moves_monotonically_and_finishes_at_target() {
        let (start, done_start) = eased_position(0.0, 2.0, 0);
        assert_eq!(start, 0.0);
        assert!(!done_start);

        let (mid, done_mid) = eased_position(0.0, 2.0, (SLIDE_US / 2.0) as i64);
        assert!(
            mid > 1.0 && mid < 2.0,
            "cubic ease-out passes midpoint early: {mid}"
        );
        assert!(!done_mid);

        let (end, done_end) = eased_position(0.0, 2.0, SLIDE_US as i64);
        assert_eq!(end, 2.0);
        assert!(done_end);

        let (past, done_past) = eased_position(2.0, 0.0, (SLIDE_US * 3.0) as i64);
        assert_eq!(past, 0.0);
        assert!(done_past);
    }

    #[test]
    fn face_span_stays_flush_and_mirrors_in_rtl() {
        for total in [90, 98, 100, 101, 180] {
            let (x0, w0) = face_span(total, 3, 0.0, false);
            assert_eq!(x0, 0.0);
            assert!(w0 > 0.0);

            let (x2, w2) = face_span(total, 3, 2.0, false);
            assert_eq!(x2 + w2, f64::from(total));

            let (rtl0_x, rtl0_w) = face_span(total, 3, 0.0, true);
            assert_eq!(rtl0_x + rtl0_w, f64::from(total));

            let (rtl2_x, rtl2_w) = face_span(total, 3, 2.0, true);
            assert_eq!(rtl2_x, 0.0);
            assert!(rtl2_w > 0.0);
        }
        assert_eq!(face_span(0, 3, 0.0, false), (0.0, 0.0));
        assert_eq!(face_span(120, 0, 0.0, false), (0.0, 0.0));
    }
}
