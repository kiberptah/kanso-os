//! Compare native check and radio indicators without changing GTK's hit targets.
use gtk::prelude::*;
use kanso_ui::*;
use std::cell::Cell;
use std::rc::Rc;

pub fn comparison() -> gtk::Box {
    let samples = row();
    samples.set_homogeneous(true);
    samples.set_spacing(28);
    for (name, class) in [
        ("A   Illuminated", "illuminated"),
        ("B   Extruded", "extruded"),
        ("C   Intruded", "intruded"),
    ] {
        let panel = styled(column(12), class);
        panel.add(&label(name, "kanso-subtitle"));
        panel.add(&alerts());
        let playback = column(2);
        playback.add(&label("Playback", "kanso-body-medium"));
        let play = gtk::RadioButton::with_label("Play immediately");
        let wait = gtk::RadioButton::with_label_from_widget(&play, "Wait for confirmation");
        let disabled = gtk::RadioButton::with_label_from_widget(&play, "Unavailable");
        disabled.set_sensitive(false);
        for option in [play, wait, disabled] {
            playback.add(&styled(option, "studio-indicator kanso-body"));
        }
        panel.add(&playback);
        samples.add(&panel);
    }
    samples
}

fn alerts() -> gtk::Box {
    let group = column(2);
    let all = styled(
        gtk::CheckButton::with_label("All alerts"),
        "studio-indicator kanso-body-medium",
    );
    group.add(&all);
    let children = ["Messages", "Reminders", "System events"].map(|name| {
        let check = styled(
            gtk::CheckButton::with_label(name),
            "studio-indicator kanso-body",
        );
        check.set_margin_start(20);
        check.set_active(name != "Reminders");
        group.add(&check);
        check
    });
    all.set_inconsistent(true);
    // GTK emits toggled for programmatic updates too. Only the initiating
    // change should propagate to the other controls.
    let updating = Rc::new(Cell::new(false));
    for child in &children {
        let parent = all.downgrade();
        let peers = children.each_ref().map(|w| w.downgrade());
        let updating = updating.clone();
        child.connect_toggled(move |_| {
            let Some(parent) = parent.upgrade() else {
                return;
            };
            if updating.replace(true) {
                return;
            }
            let count = peers
                .iter()
                .filter_map(|w| w.upgrade())
                .filter(|w| w.is_active())
                .count();
            parent.set_inconsistent(count > 0 && count < peers.len());
            parent.set_active(count == peers.len());
            updating.set(false);
        });
    }
    all.connect_toggled(move |parent| {
        if updating.replace(true) {
            return;
        }
        parent.set_inconsistent(false);
        for child in &children {
            child.set_active(parent.is_active());
        }
        updating.set(false);
    });
    group
}

#[cfg(test)]
pub fn verify_depth() {
    use gtk::cairo::{Context, Format, ImageSurface};
    let samples = comparison();
    let window = gtk::OffscreenWindow::new();
    window.add(&samples);
    window.show_all();
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
    for (panel, class) in samples
        .children()
        .iter()
        .zip(["illuminated", "extruded", "intruded"])
    {
        assert!(panel.style_context().has_class(class));
        if class == "illuminated" {
            continue;
        }
        let groups = panel.downcast_ref::<gtk::Box>().unwrap().children();
        // Sample Reminders and Wait for confirmation away from text and glyphs.
        for group in &groups[1..] {
            let item = &group.downcast_ref::<gtk::Box>().unwrap().children()[2];
            let h = item.allocated_height();
            let mut surface = ImageSurface::create(Format::ARgb32, 20, h).unwrap();
            item.draw(&Context::new(&surface).unwrap());
            let pixels = surface.data().unwrap();
            let intensity = |y: i32| {
                let offset = ((y * 20 + 10) * 4) as usize;
                pixels[offset..offset + 3]
                    .iter()
                    .map(|&v| i32::from(v))
                    .sum::<i32>()
            };
            let upper = intensity(h / 2 - 7);
            let lower = intensity(h / 2 + 6);
            if class == "extruded" {
                assert!(upper > lower, "missing raised face on {}", item.type_());
            } else {
                assert!(upper < lower, "missing inner shadow on {}", item.type_());
            }
        }
    }
    window.hide();
    window.remove(&samples);
}
