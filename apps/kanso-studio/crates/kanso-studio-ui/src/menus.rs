//! Context menu density and structure experiments comparing current GTK3 (A)
//! against tighter rhythms (B–D), full-bleed rows (E) and a Thunar quick bar (F).
mod reference;
use gtk::{gdk, glib, prelude::*};
use kanso_ui::{Action::*, *};
pub use reference::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

type RefreshSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

const SNUG: usize = 2;
const QUICK_BAR: usize = 5;

#[derive(Clone, Copy)]
struct Variant {
    code: &'static str,
    name: &'static str,
    pitch: &'static str,
    delta: &'static str,
    summary: &'static str,
    class: &'static str,
    quickbar: bool,
}

const VARIANTS: [Variant; 6] = [
    Variant {
        code: "A",
        name: "A · Default",
        pitch: "36 px",
        delta: "baseline",
        summary: "Taskbar and widget commands · 6 px frame · 1 px row gap",
        class: "menu-current",
        quickbar: false,
    },
    Variant {
        code: "B",
        name: "B · Balanced",
        pitch: "30 px",
        delta: "−17%",
        summary: "5 px frame · 10 / 7 px radii · matches 30 px compact controls",
        class: "menu-balanced",
        quickbar: false,
    },
    Variant {
        code: "C",
        name: "C · Snug",
        pitch: "26 px",
        delta: "−28%",
        summary: "GTK application menus · 4 px frame · zero row gap",
        class: "menu-snug",
        quickbar: false,
    },
    Variant {
        code: "D",
        name: "D · Classic",
        pitch: "24 px",
        delta: "−33%",
        summary: "4 px frame · 9 / 5 px radii · previous adw-gtk3 height",
        class: "menu-classic",
        quickbar: false,
    },
    Variant {
        code: "E",
        name: "E · Edge-to-edge",
        pitch: "26 px",
        delta: "−28%",
        summary: "4 px 0 frame · full-bleed hover bands · edge dividers",
        class: "menu-flush",
        quickbar: false,
    },
    Variant {
        code: "F",
        name: "F · Quick bar",
        pitch: "26 px + bar",
        delta: "−55%",
        summary: "Thunar selections · Cut / Copy / Paste / Rename / Trash above Snug rows",
        class: "menu-quickbar",
        quickbar: true,
    },
];

#[derive(Clone, Copy)]
enum Entry {
    Action {
        icon: &'static str,
        label: &'static str,
        accel: &'static str,
        enabled: bool,
        danger: bool,
        submenu: bool,
    },
    Check {
        label: &'static str,
        accel: &'static str,
    },
    Separator,
}

const THUNAR_ENTRIES: &[Entry] = &[
    Entry::Action {
        icon: "document-open-symbolic",
        label: "Open",
        accel: "Enter",
        enabled: true,
        danger: false,
        submenu: false,
    },
    Entry::Action {
        icon: "system-run-symbolic",
        label: "Open With",
        accel: "",
        enabled: true,
        danger: false,
        submenu: true,
    },
    Entry::Separator,
    Entry::Action {
        icon: "edit-cut-symbolic",
        label: "Cut",
        accel: "Ctrl+X",
        enabled: true,
        danger: false,
        submenu: false,
    },
    Entry::Action {
        icon: "edit-copy-symbolic",
        label: "Copy",
        accel: "Ctrl+C",
        enabled: true,
        danger: false,
        submenu: false,
    },
    Entry::Action {
        icon: "edit-paste-symbolic",
        label: "Paste",
        accel: "Ctrl+V",
        enabled: false,
        danger: false,
        submenu: false,
    },
    Entry::Action {
        icon: "document-edit-symbolic",
        label: "Rename…",
        accel: "F2",
        enabled: true,
        danger: false,
        submenu: false,
    },
    Entry::Action {
        icon: "user-trash-symbolic",
        label: "Move to Trash",
        accel: "Del",
        enabled: true,
        danger: true,
        submenu: false,
    },
    Entry::Separator,
    Entry::Check {
        label: "Show Hidden Files",
        accel: "Ctrl+H",
    },
    Entry::Action {
        icon: "document-properties-symbolic",
        label: "Properties",
        accel: "Alt+Enter",
        enabled: true,
        danger: false,
        submenu: false,
    },
];

const QUICK_ACTIONS: [(&str, &str, bool, bool); 5] = [
    ("edit-cut-symbolic", "Cut (Ctrl+X)", true, false),
    ("edit-copy-symbolic", "Copy (Ctrl+C)", true, false),
    ("edit-paste-symbolic", "Paste (Ctrl+V)", false, false),
    ("document-edit-symbolic", "Rename… (F2)", true, false),
    ("user-trash-symbolic", "Move to Trash (Del)", true, true),
];

const THUNAR_QUICKBAR_REMAINDER: &[Entry] = &[
    Entry::Action {
        icon: "document-open-symbolic",
        label: "Open",
        accel: "Enter",
        enabled: true,
        danger: false,
        submenu: false,
    },
    Entry::Action {
        icon: "system-run-symbolic",
        label: "Open With",
        accel: "",
        enabled: true,
        danger: false,
        submenu: true,
    },
    Entry::Separator,
    Entry::Check {
        label: "Show Hidden Files",
        accel: "Ctrl+H",
    },
    Entry::Action {
        icon: "document-properties-symbolic",
        label: "Properties",
        accel: "Alt+Enter",
        enabled: true,
        danger: false,
        submenu: false,
    },
];

const SHELL_ENTRIES: &[Entry] = &[
    Entry::Action {
        icon: "document-open-symbolic",
        label: "Open",
        accel: "",
        enabled: true,
        danger: false,
        submenu: false,
    },
    Entry::Action {
        icon: "view-refresh-symbolic",
        label: "Restart",
        accel: "",
        enabled: true,
        danger: false,
        submenu: false,
    },
    Entry::Action {
        icon: "view-pin-symbolic",
        label: "Pin to Start",
        accel: "",
        enabled: true,
        danger: false,
        submenu: false,
    },
    Entry::Separator,
    Entry::Action {
        icon: "user-trash-symbolic",
        label: "Uninstall",
        accel: "",
        enabled: true,
        danger: true,
        submenu: false,
    },
];

const OPEN_WITH_APPS: [&str; 3] = ["Image Viewer", "GIMP", "Firefox"];

fn menu_separator() -> gtk::Separator {
    let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
    sep.style_context().add_class("studio-menu-sep");
    sep
}

fn build_inline_row(
    entry: Entry,
    show_hidden: &Rc<Cell<bool>>,
    status: &gtk::Label,
    on_toggle_hidden: &Rc<dyn Fn()>,
) -> gtk::Widget {
    match entry {
        Entry::Separator => menu_separator().upcast(),
        Entry::Action {
            icon: symbol,
            label: title,
            accel,
            enabled,
            danger,
            submenu,
        } => {
            let btn = action_button(gtk::Button::new(), Quiet);
            let style = btn.style_context();
            style.add_class("studio-menu-item");
            if danger {
                style.add_class("studio-menu-danger");
            }
            btn.set_sensitive(enabled);
            let inner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let glyph = icon(symbol);
            glyph.set_pixel_size(16);
            glyph.style_context().add_class("studio-menu-icon");
            inner.pack_start(&glyph, false, false, 0);
            let text = label(title, "kanso-body studio-menu-label");
            text.set_xalign(0.);
            text.set_ellipsize(gtk::pango::EllipsizeMode::End);
            inner.pack_start(&text, true, true, 0);
            if submenu {
                let arrow = icon("pan-end-symbolic");
                arrow.set_pixel_size(14);
                arrow.style_context().add_class("studio-menu-arrow");
                inner.pack_end(&arrow, false, false, 0);
            } else if !accel.is_empty() {
                let shortcut = label(accel, "kanso-caption studio-menu-accel");
                shortcut.set_xalign(1.);
                inner.pack_end(&shortcut, false, false, 0);
            }
            btn.add(&inner);
            if let Some(a) = btn.accessible() {
                a.set_name(title);
            }
            let feedback = status.clone();
            btn.connect_clicked(move |_| {
                feedback.set_text(&format!(
                    "“{title}” activated in preview (no files changed)."
                ));
            });
            btn.upcast()
        }
        Entry::Check {
            label: title,
            accel,
        } => {
            let btn = action_button(gtk::Button::new(), Quiet);
            btn.style_context().add_class("studio-menu-item");
            let inner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let check = styled(
                gtk::Box::new(gtk::Orientation::Horizontal, 0),
                "studio-menu-check",
            );
            check.set_valign(gtk::Align::Center);
            if show_hidden.get() {
                check.style_context().add_class("checked");
            }
            let tick = icon("object-select-symbolic");
            tick.set_pixel_size(11);
            tick.set_halign(gtk::Align::Center);
            tick.set_valign(gtk::Align::Center);
            check.pack_start(&tick, true, true, 0);
            inner.pack_start(&check, false, false, 0);
            let text = label(title, "kanso-body studio-menu-label");
            text.set_xalign(0.);
            text.set_ellipsize(gtk::pango::EllipsizeMode::End);
            inner.pack_start(&text, true, true, 0);
            if !accel.is_empty() {
                let shortcut = label(accel, "kanso-caption studio-menu-accel");
                shortcut.set_xalign(1.);
                inner.pack_end(&shortcut, false, false, 0);
            }
            btn.add(&inner);
            if let Some(a) = btn.accessible() {
                a.set_name(title);
            }
            let flag = show_hidden.clone();
            let feedback = status.clone();
            let refresh = on_toggle_hidden.clone();
            btn.connect_clicked(move |_| {
                let next = !flag.get();
                flag.set(next);
                feedback.set_text(&format!(
                    "“{title}” toggled {} in preview.",
                    if next { "on" } else { "off" }
                ));
                refresh();
            });
            btn.upcast()
        }
    }
}

fn build_inline_quickbar(status: &gtk::Label) -> gtk::Box {
    let strip = styled(
        gtk::Box::new(gtk::Orientation::Horizontal, 2),
        "studio-menu-quickbar",
    );
    strip.set_homogeneous(true);
    for (symbol, tooltip, enabled, danger) in QUICK_ACTIONS {
        let btn = action_button(gtk::Button::new(), Quiet);
        let style = btn.style_context();
        style.add_class("studio-menu-quick-btn");
        if danger {
            style.add_class("studio-menu-danger");
        }
        btn.set_sensitive(enabled);
        btn.set_tooltip_text(Some(tooltip));
        let glyph = icon(symbol);
        glyph.set_pixel_size(15);
        glyph.style_context().add_class("studio-menu-icon");
        btn.set_image(Some(&glyph));
        if let Some(a) = btn.accessible() {
            a.set_name(tooltip);
        }
        let feedback = status.clone();
        btn.connect_clicked(move |_| {
            feedback.set_text(&format!(
                "Quick bar “{tooltip}” activated in preview (no files changed)."
            ));
        });
        strip.add(&btn);
    }
    strip
}

fn build_inline_card(
    variant: Variant,
    shell_menu: bool,
    show_hidden: &Rc<Cell<bool>>,
    status: &gtk::Label,
    on_toggle_hidden: &Rc<dyn Fn()>,
) -> gtk::Box {
    let card = styled(column(0), "studio-menu-card");
    card.style_context().add_class(variant.class);
    card.set_valign(gtk::Align::Start);

    if shell_menu {
        for &entry in SHELL_ENTRIES {
            card.add(&build_inline_row(
                entry,
                show_hidden,
                status,
                on_toggle_hidden,
            ));
        }
        return card;
    }

    if variant.quickbar {
        card.add(&build_inline_quickbar(status));
        card.add(&menu_separator());
        for &entry in THUNAR_QUICKBAR_REMAINDER {
            card.add(&build_inline_row(
                entry,
                show_hidden,
                status,
                on_toggle_hidden,
            ));
        }
    } else {
        for &entry in THUNAR_ENTRIES {
            card.add(&build_inline_row(
                entry,
                show_hidden,
                status,
                on_toggle_hidden,
            ));
        }
    }
    card
}

fn style_popup_menu(menu: &gtk::Menu, variant: Variant) {
    let style = menu.style_context();
    style.add_class("studio-menu-popup");
    style.add_class(variant.class);
    if let Some(toplevel) = menu.toplevel() {
        toplevel.style_context().add_class("studio-menu-window");
    }
}

fn build_popup_item(
    symbol: &str,
    title: &str,
    accel: &str,
    enabled: bool,
    danger: bool,
) -> gtk::MenuItem {
    let item = gtk::MenuItem::new();
    if danger {
        item.style_context().add_class("studio-menu-danger");
    }
    item.set_sensitive(enabled);
    let inner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let glyph = icon(symbol);
    glyph.set_pixel_size(16);
    glyph.style_context().add_class("studio-menu-icon");
    inner.pack_start(&glyph, false, false, 0);
    let text = label(title, "kanso-body");
    text.set_xalign(0.);
    inner.pack_start(&text, true, true, 0);
    if !accel.is_empty() {
        let shortcut = label(accel, "kanso-caption studio-menu-accel");
        shortcut.set_xalign(1.);
        inner.pack_end(&shortcut, false, false, 0);
    }
    item.add(&inner);
    item
}

fn build_native_popup(
    variant: Variant,
    show_hidden: &Rc<Cell<bool>>,
    status: &gtk::Label,
    on_toggle_hidden: &Rc<dyn Fn()>,
) -> gtk::Menu {
    let menu = gtk::Menu::new();
    menu.set_reserve_toggle_size(false);
    menu.set_width_request(228);
    style_popup_menu(&menu, variant);

    let submenu = gtk::Menu::new();
    submenu.set_reserve_toggle_size(false);
    submenu.set_width_request(176);
    style_popup_menu(
        &submenu,
        if variant.quickbar {
            VARIANTS[SNUG]
        } else {
            variant
        },
    );
    for app in OPEN_WITH_APPS {
        let sub_item = build_popup_item("application-x-executable-symbolic", app, "", true, false);
        let feedback = status.clone();
        sub_item.connect_activate(move |_| {
            feedback.set_text(&format!("Popup submenu “Open With → {app}” activated."));
        });
        submenu.append(&sub_item);
    }
    submenu.show_all();

    let append_entry = |menu: &gtk::Menu, entry: Entry, row_idx: Option<u32>| {
        let widget: gtk::MenuItem = match entry {
            Entry::Separator => gtk::SeparatorMenuItem::new().upcast(),
            Entry::Action {
                icon: symbol,
                label: title,
                accel,
                enabled,
                danger,
                submenu: has_submenu,
            } => {
                let item = build_popup_item(symbol, title, accel, enabled, danger);
                if has_submenu {
                    item.set_submenu(Some(&submenu));
                } else {
                    let feedback = status.clone();
                    item.connect_activate(move |_| {
                        feedback
                            .set_text(&format!("Popup “{title}” ({}) activated.", variant.name));
                    });
                }
                item
            }
            Entry::Check {
                label: title,
                accel,
            } => {
                let check = gtk::CheckMenuItem::new();
                check.set_active(show_hidden.get());
                let inner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                let text = label(title, "kanso-body");
                text.set_xalign(0.);
                inner.pack_start(&text, true, true, 0);
                if !accel.is_empty() {
                    let shortcut = label(accel, "kanso-caption studio-menu-accel");
                    shortcut.set_xalign(1.);
                    inner.pack_end(&shortcut, false, false, 0);
                }
                check.add(&inner);
                let flag = show_hidden.clone();
                let feedback = status.clone();
                let refresh = on_toggle_hidden.clone();
                check.connect_toggled(move |item| {
                    let next = item.is_active();
                    if flag.get() != next {
                        flag.set(next);
                        feedback.set_text(&format!(
                            "Popup “{title}” toggled {}.",
                            if next { "on" } else { "off" }
                        ));
                        refresh();
                    }
                });
                check.upcast()
            }
        };
        if let Some(row) = row_idx {
            menu.attach(&widget, 0, QUICK_ACTIONS.len() as u32, row, row + 1);
        } else {
            menu.append(&widget);
        }
    };

    if variant.quickbar {
        for (col, (symbol, tooltip, enabled, danger)) in QUICK_ACTIONS.into_iter().enumerate() {
            let item = gtk::MenuItem::new();
            let style = item.style_context();
            style.add_class("studio-menu-quick-item");
            if danger {
                style.add_class("studio-menu-danger");
            }
            item.set_sensitive(enabled);
            item.set_tooltip_text(Some(tooltip));
            if let Some(accessible) = item.accessible() {
                accessible.set_name(tooltip);
            }
            let glyph = icon(symbol);
            glyph.set_pixel_size(15);
            glyph.set_halign(gtk::Align::Center);
            glyph.style_context().add_class("studio-menu-icon");
            item.add(&glyph);
            let feedback = status.clone();
            item.connect_activate(move |_| {
                feedback.set_text(&format!("Popup quick bar “{tooltip}” activated."));
            });
            menu.attach(&item, col as u32, col as u32 + 1, 0, 1);
        }
        append_entry(&menu, Entry::Separator, Some(1));
        for (offset, &entry) in THUNAR_QUICKBAR_REMAINDER.iter().enumerate() {
            append_entry(&menu, entry, Some(offset as u32 + 2));
        }
    } else {
        for &entry in THUNAR_ENTRIES {
            append_entry(&menu, entry, None);
        }
    }

    menu.show_all();
    menu
}

fn replace_child(host: &gtk::Box, child: &impl IsA<gtk::Widget>) {
    for old in host.children() {
        host.remove(&old);
    }
    host.add(child);
    host.show_all();
}

pub fn page() -> gtk::Box {
    let page = column(10);
    page.add(&supporting(
        "A, C and F are in production. Compare them with experiments B, D and E.",
    ));

    let preview = styled(column(10), "ku-panel menus-preview");

    // Control row 1: variant picker (A–F) and layout mode (vs Default | App + Shell).
    let controls = row();
    let codes: Vec<&str> = VARIANTS.iter().map(|v| v.code).collect();
    let variant_picker = Segmented::new(&codes, SNUG).compact();
    variant_picker
        .widget()
        .style_context()
        .add_class("menus-picker");
    variant_picker.widget().set_valign(gtk::Align::Center);
    controls.pack_start(variant_picker.widget(), false, false, 0);

    let mode_picker = Segmented::new(&["vs Default", "App + Shell"], 0).compact();
    mode_picker
        .widget()
        .style_context()
        .add_class("menus-mode-picker");
    mode_picker.widget().set_valign(gtk::Align::Center);
    controls.pack_end(mode_picker.widget(), false, false, 0);
    preview.add(&controls);

    // Control row 2: active variant summary + real Wayfire-blurred popup trigger.
    let summary_row = row();
    let summary_box = column(1);
    summary_box.set_hexpand(true);
    summary_box.set_valign(gtk::Align::Center);
    let active_title = label("", "kanso-body-medium menus-active-title");
    active_title.set_line_wrap(true);
    let active_note = label("", "kanso-caption ku-muted menus-active-note");
    active_note.set_line_wrap(true);
    summary_box.add(&active_title);
    summary_box.add(&active_note);
    summary_row.pack_start(&summary_box, true, true, 0);

    let open_popup = button("Open popup", Secondary);
    open_popup.style_context().add_class("ku-compact");
    open_popup.style_context().add_class("menus-open-popup");
    open_popup.set_valign(gtk::Align::Center);
    summary_row.pack_end(&open_popup, false, false, 0);
    preview.add(&summary_row);

    // Comparison stage: two side-by-side top-aligned inline menus + right-click popup area.
    let stage_events = gtk::EventBox::new();
    stage_events.set_visible_window(false);
    stage_events.add_events(gdk::EventMask::BUTTON_PRESS_MASK);

    let stage = styled(row(), "menus-stage parallel-columns");
    stage.set_homogeneous(true);
    stage.set_spacing(14);

    let make_column = |slot_class: &str| {
        let col = styled(column(6), slot_class);
        col.set_halign(gtk::Align::Center);
        col.set_valign(gtk::Align::Start);
        let head = row();
        let name = label("", "kanso-body-medium");
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let metric = label("", "kanso-caption ku-muted");
        metric.set_xalign(1.);
        head.pack_start(&name, true, true, 0);
        head.pack_end(&metric, false, false, 0);
        col.add(&head);
        let slot = column(0);
        slot.set_valign(gtk::Align::Start);
        col.pack_start(&slot, false, false, 0);
        (col, name, metric, slot)
    };

    let (left_col, left_title, left_metric, left_slot) = make_column("menus-col-left");
    let (right_col, right_title, right_metric, right_slot) = make_column("menus-col-right");
    stage.add(&left_col);
    stage.add(&right_col);
    stage_events.add(&stage);
    preview.add(&stage_events);

    let status = label(
        "Click any row, press Open popup, or right-click the stage for a real Wayfire-blurred menu.",
        "kanso-caption ku-muted menus-status",
    );
    status.set_line_wrap(true);
    preview.add(&status);

    let selected_variant = Rc::new(Cell::new(SNUG));
    let selected_mode = Rc::new(Cell::new(0usize)); // 0 = vs Default, 1 = App + Shell
    let show_hidden = Rc::new(Cell::new(true));
    let active_popup: Rc<RefCell<Option<gtk::Menu>>> = Rc::new(RefCell::new(None));

    // Shared render closure rebuilt on variant, mode, or check-item changes.
    let render_ref: RefreshSlot = Rc::new(RefCell::new(None));
    let render: Rc<dyn Fn()> = {
        let selected_variant = selected_variant.clone();
        let selected_mode = selected_mode.clone();
        let show_hidden = show_hidden.clone();
        let active_title = active_title.clone();
        let active_note = active_note.clone();
        let left_title = left_title.clone();
        let left_metric = left_metric.clone();
        let left_slot = left_slot.clone();
        let right_title = right_title.clone();
        let right_metric = right_metric.clone();
        let right_slot = right_slot.clone();
        let status = status.clone();
        let render_ref = render_ref.clone();
        Rc::new(move || {
            let v = VARIANTS[selected_variant.get()];
            let split_tiers = selected_mode.get() == 1;
            active_title.set_text(&format!("{} · {} ({})", v.name, v.pitch, v.delta));
            active_note.set_text(v.summary);

            let refresh: Rc<dyn Fn()> = {
                let render_ref = render_ref.clone();
                Rc::new(move || {
                    if let Some(cb) = render_ref.borrow().as_ref().cloned() {
                        cb();
                    }
                })
            };

            if split_tiers {
                left_title.set_text(&format!("File · {}", v.name));
                left_metric.set_text(&format!("{} · {}", v.pitch, v.delta));
                replace_child(
                    &left_slot,
                    &build_inline_card(v, false, &show_hidden, &status, &refresh),
                );

                right_title.set_text("Shell sample");
                right_metric.set_text("A · 36 px");
                replace_child(
                    &right_slot,
                    &build_inline_card(VARIANTS[0], true, &show_hidden, &status, &refresh),
                );
            } else {
                left_title.set_text(VARIANTS[0].name);
                left_metric.set_text("36 px · baseline");
                replace_child(
                    &left_slot,
                    &build_inline_card(VARIANTS[0], false, &show_hidden, &status, &refresh),
                );

                right_title.set_text(v.name);
                right_metric.set_text(&format!("{} · {}", v.pitch, v.delta));
                replace_child(
                    &right_slot,
                    &build_inline_card(v, false, &show_hidden, &status, &refresh),
                );
            }
        })
    };
    *render_ref.borrow_mut() = Some(render.clone());
    render();

    {
        let selected_variant = selected_variant.clone();
        let render = render.clone();
        variant_picker.connect_changed(move |index| {
            selected_variant.set(index);
            render();
        });
    }
    {
        let selected_mode = selected_mode.clone();
        let render = render.clone();
        mode_picker.connect_changed(move |index| {
            selected_mode.set(index);
            render();
        });
    }

    let make_popup = {
        let selected_variant = selected_variant.clone();
        let show_hidden = show_hidden.clone();
        let status = status.clone();
        let render = render.clone();
        let active_popup = active_popup.clone();
        Rc::new(move || -> gtk::Menu {
            let v = VARIANTS[selected_variant.get()];
            let menu = build_native_popup(v, &show_hidden, &status, &render);
            active_popup.replace(Some(menu.clone()));
            menu
        })
    };

    {
        let make_popup = make_popup.clone();
        open_popup.connect_clicked(move |btn| {
            let menu = make_popup();
            menu.set_rect_anchor_dy(4);
            let rtl = btn.direction() == gtk::TextDirection::Rtl;
            menu.popup_at_widget(
                btn,
                if rtl {
                    gdk::Gravity::SouthWest
                } else {
                    gdk::Gravity::SouthEast
                },
                if rtl {
                    gdk::Gravity::NorthWest
                } else {
                    gdk::Gravity::NorthEast
                },
                gtk::current_event().as_ref(),
            );
        });
    }

    {
        let make_popup = make_popup.clone();
        stage_events.connect_button_press_event(move |_, event| {
            if event.triggers_context_menu() {
                let menu = make_popup();
                menu.set_rect_anchor_dy(0);
                menu.popup_at_pointer(gtk::current_event().as_ref());
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }

    page.add(&preview);
    page
}

#[cfg(test)]
pub fn verify(view: &gtk::ScrolledWindow) {
    let boxes = crate::find::<gtk::Box>(view.upcast_ref());
    let variant_picker = boxes
        .iter()
        .find(|b| b.style_context().has_class("menus-picker"))
        .expect("menus variant picker must exist");
    let variant_radios = crate::find::<gtk::RadioButton>(variant_picker.upcast_ref());
    let mode_picker = boxes
        .iter()
        .find(|b| b.style_context().has_class("menus-mode-picker"))
        .expect("menus mode picker must exist");
    let mode_radios = crate::find::<gtk::RadioButton>(mode_picker.upcast_ref());

    let pick_variant = |code: &str| {
        variant_radios
            .iter()
            .find(|r| r.label().as_deref() == Some(code))
            .unwrap_or_else(|| panic!("variant {code} selector must exist"))
            .set_active(true);
    };

    let right_col = boxes
        .iter()
        .find(|b| b.style_context().has_class("menus-col-right"))
        .expect("right comparison column must exist");
    let left_col = boxes
        .iter()
        .find(|b| b.style_context().has_class("menus-col-left"))
        .expect("left comparison column must exist");

    // The experiment starts on C · Snug vs A · Default baseline.
    let card_in = |col: &gtk::Box| {
        crate::find::<gtk::Box>(col.upcast_ref())
            .into_iter()
            .find(|b| b.style_context().has_class("studio-menu-card"))
            .expect("inline menu card must exist")
    };
    assert!(card_in(left_col).style_context().has_class("menu-current"));
    assert!(card_in(right_col)
        .style_context()
        .has_class(VARIANTS[SNUG].class));

    // Verify all 6 variants apply cleanly and compact variants are shorter than A · Default.
    let mut heights = Vec::new();
    for v in VARIANTS {
        pick_variant(v.code);
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
        let card = card_in(right_col);
        assert!(
            card.style_context().has_class(v.class),
            "right card missing {}",
            v.class
        );
        let (_, natural_h) = card.preferred_height();
        heights.push((v.code, natural_h));
        if v.quickbar {
            assert!(
                crate::find::<gtk::Box>(card.upcast_ref())
                    .iter()
                    .any(|b| b.style_context().has_class("studio-menu-quickbar")),
                "F · Quick bar must render its horizontal action strip"
            );
        }
    }
    let current_h = heights[0].1;
    let balanced_h = heights[1].1;
    let snug_h = heights[2].1;
    let classic_h = heights[3].1;
    let flush_h = heights[4].1;
    let quickbar_h = heights[5].1;
    assert!(
        current_h > balanced_h && balanced_h > snug_h && snug_h > classic_h,
        "expected monotonic density heights: A={current_h} > B={balanced_h} > C={snug_h} > D={classic_h}"
    );
    assert!(
        flush_h < current_h && quickbar_h < classic_h,
        "expected E={flush_h} < A={current_h} and F={quickbar_h} < D={classic_h}"
    );

    // Toggle Show Hidden Files and verify both baseline & candidate reflect the state.
    pick_variant(VARIANTS[SNUG].code);
    let check_buttons: Vec<_> = crate::find::<gtk::Button>(right_col.upcast_ref())
        .into_iter()
        .filter(|b| {
            crate::find::<gtk::Label>(b.upcast_ref())
                .iter()
                .any(|l| l.text() == "Show Hidden Files")
        })
        .collect();
    assert_eq!(check_buttons.len(), 1);
    check_buttons[0].emit_clicked();
    let check_boxes: Vec<_> = crate::find::<gtk::Box>(view.upcast_ref())
        .into_iter()
        .filter(|b| b.style_context().has_class("studio-menu-check"))
        .collect();
    assert_eq!(check_boxes.len(), 2);
    assert!(check_boxes
        .iter()
        .all(|c| !c.style_context().has_class("checked")));

    // Switch to App + Shell comparison mode and verify both columns update.
    mode_radios[1].set_active(true);
    assert!(card_in(left_col)
        .style_context()
        .has_class(VARIANTS[SNUG].class));
    assert!(card_in(right_col).style_context().has_class("menu-current"));
    let shell_labels: Vec<String> = crate::find::<gtk::Label>(right_col.upcast_ref())
        .into_iter()
        .map(|l| l.text().to_string())
        .collect();
    assert!(shell_labels.iter().any(|t| t == "Pin to Start"));

    // Verify native GtkMenu popup builds cleanly for both regular and quickbar variants.
    let status = label("", "kanso-caption");
    let flag = Rc::new(Cell::new(true));
    let noop: Rc<dyn Fn()> = Rc::new(|| {});
    for v in [VARIANTS[0], VARIANTS[2], VARIANTS[5]] {
        let popup = build_native_popup(v, &flag, &status, &noop);
        assert!(popup.style_context().has_class("studio-menu-popup"));
        assert!(popup.style_context().has_class(v.class));
        assert!(popup.children().len() >= 6);
    }

    // Restore defaults before exiting.
    mode_radios[0].set_active(true);
    pick_variant(VARIANTS[SNUG].code);
}
