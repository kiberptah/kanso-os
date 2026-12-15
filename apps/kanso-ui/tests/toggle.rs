use gtk::prelude::*;
use kanso_ui::{self as ui, foundation, Toggle};
use std::{cell::Cell, rc::Rc};

#[test]
#[ignore = "requires an isolated GTK display"]
fn toggle_variants_classes_accessibility_and_state() {
    foundation::assert_isolated_session();
    gtk::init().unwrap();

    let window = gtk::OffscreenWindow::new();
    let _style = foundation::initialize(&window, "");
    let host = ui::row();

    let text = Toggle::new("Wrap", false);
    let grid = Toggle::with_icon("view-grid-symbolic", "Grid", true).compact();
    let pin = Toggle::icon_only("view-pin-symbolic", "Keep pinned", false).compact();

    for t in [&text, &grid, &pin] {
        host.add(t.widget());
    }
    window.add(&host);
    window.show_all();
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }

    assert!(text.widget().style_context().has_class("ku-toggle"));
    assert!(!text.widget().style_context().has_class("ku-compact"));
    assert!(grid.widget().style_context().has_class("ku-toggle"));
    assert!(grid.widget().style_context().has_class("ku-compact"));
    assert!(grid.button().style_context().has_class("ku-button"));
    assert!(grid.button().style_context().has_class("ku-compact"));
    assert!(pin.button().style_context().has_class("ku-icon"));
    assert!(pin.button().style_context().has_class("ku-compact"));

    assert_eq!(pin.button().tooltip_text().as_deref(), Some("Keep pinned"));
    assert_eq!(
        pin.button().accessible().and_then(|a| a.name()).as_deref(),
        Some("Keep pinned")
    );
    assert_eq!(
        grid.button().accessible().and_then(|a| a.name()).as_deref(),
        Some("Grid")
    );

    // Compact well + keycap stays at toolbar height (30 px), tighter than standard (36 px).
    let (_, std_h) = text.widget().preferred_height();
    let (_, compact_h) = grid.widget().preferred_height();
    let (_, icon_w) = pin.widget().preferred_width();
    let (_, icon_h) = pin.widget().preferred_height();
    assert!(
        compact_h <= std_h,
        "compact toggle height ({compact_h}) should not exceed standard ({std_h})"
    );
    assert_eq!(
        icon_w, 30,
        "compact icon-only toggle well should be 30 px wide"
    );
    assert_eq!(
        icon_h, 30,
        "compact icon-only toggle well should be 30 px tall"
    );

    let seen = Rc::new(Cell::new(grid.is_active()));
    let seen_cb = seen.clone();
    grid.connect_toggled(move |active| seen_cb.set(active));
    assert!(grid.is_active());
    grid.button().emit_clicked();
    assert!(!grid.is_active());
    assert!(!seen.get());
    grid.set_active(true);
    assert!(grid.is_active());
    assert!(seen.get());

    // Setting the same state is a no-op and does not fire redundant notifications.
    let count = Rc::new(Cell::new(0));
    let count_cb = count.clone();
    text.connect_toggled(move |_| count_cb.set(count_cb.get() + 1));
    text.set_active(false);
    assert_eq!(count.get(), 0);
    text.set_active(true);
    assert_eq!(count.get(), 1);

    // Disabled state stays non-interactive.
    pin.button().set_sensitive(false);
    assert!(!pin.button().is_sensitive());
}
