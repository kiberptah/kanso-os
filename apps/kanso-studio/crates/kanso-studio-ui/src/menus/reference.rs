//! Working examples of the approved command and value controls.
use super::*;
use kanso_ui::settings::{group, line};

fn trigger(title: &str, menu: &gtk::Menu) -> gtk::MenuButton {
    let button = styled(gtk::MenuButton::new(), "ku-button ku-quiet ku-compact");
    let caption = row();
    caption.add(&body(title));
    caption.add(&icon("pan-down-symbolic"));
    button.add(&caption);
    if let Some(accessible) = button.accessible() {
        accessible.set_name(title);
    }
    button.set_popup(Some(menu));
    button
}

fn section_menu(status: &gtk::Label) -> gtk::MenuButton {
    let menu = styled(gtk::Menu::new(), "ku-actions");
    menu.set_reserve_toggle_size(false);
    menu.set_halign(gtk::Align::End);
    for title in ["Theme and accent", "Wallpaper", "Acrylic glass"] {
        let item = gtk::MenuItem::with_label(title);
        let feedback = status.clone();
        item.connect_activate(move |_| feedback.set_text(&format!("Preview section · {title}")));
        menu.append(&item);
    }
    menu.show_all();
    trigger("Jump to", &menu)
}

pub fn reference() -> gtk::Box {
    let page = column(18);
    let status = label(
        "Try the controls here. Changes stay in Studio.",
        "kanso-caption ku-muted menus-status",
    );
    status.set_line_wrap(true);

    let commands = styled(row(), "menus-stage");
    commands.set_spacing(24);
    let description = column(10);
    description.set_valign(gtk::Align::Center);
    description.add(&label(
        &format!("Default (A) · {}", VARIANTS[0].pitch),
        "kanso-subtitle",
    ));
    description.add(&supporting("Use the same row spacing for GTK3 commands and every taskbar menu, including widgets and submenus."));
    let hidden = Rc::new(Cell::new(true));
    // Only the file popup has a check item. Its native indicator updates in place.
    let refresh: Rc<dyn Fn()> = Rc::new(|| {});
    let popup = build_native_popup(VARIANTS[0], &hidden, &status, &refresh);
    let open = trigger("Open file menu", &popup);
    open.set_halign(gtk::Align::Start);
    description.add(&open);
    commands.pack_start(&description, true, true, 0);

    let taskbar = styled(column(0), "studio-menu-card");
    taskbar.style_context().add_class(VARIANTS[0].class);
    taskbar.set_valign(gtk::Align::Center);
    let window = styled(action_button(gtk::Button::new(), Quiet), "studio-menu-item");
    window.add(&body("Documents — Thunar"));
    let feedback = status.clone();
    window.connect_clicked(move |_| feedback.set_text("Preview window · Documents — Thunar"));
    taskbar.add(&window);
    taskbar.add(&menu_separator());
    for (icon, label) in [
        ("folder-symbolic", "New Window"),
        ("view-pin-symbolic", "Pin to taskbar"),
        ("window-close-symbolic", "Close window"),
    ] {
        let entry = Entry::Action {
            icon,
            label,
            accel: "",
            enabled: true,
            danger: false,
            submenu: false,
        };
        taskbar.add(&build_inline_row(entry, &hidden, &status, &refresh));
    }
    commands.add(&taskbar);
    page.add(&group("Context menus", &commands));

    let settings = column(12);
    settings.add(&line(
        "Action menu · 34 px",
        Some("Run a command or jump to a Settings section."),
        &section_menu(&status),
    ));
    let edge = menu(&["Bottom", "Top", "Left", "Right"]);
    let feedback = status.clone();
    edge.connect_changed(move |combo| {
        if let Some(value) = combo.active_text() {
            feedback.set_text(&format!("Preview taskbar edge · {value}"));
        }
    });
    settings.add(&line(
        "Dropdown",
        Some("Choose a value such as the taskbar edge. The selection stays visible."),
        &edge,
    ));
    page.add(&group("Settings", &settings));
    let shell = supporting(
        "Launcher and Power use 44 px rows. The window title bar uses compact buttons with 2 px gaps.",
    );
    page.add(&group("Other shell menus", &shell));
    page.add(&status);
    page
}

#[cfg(test)]
pub fn verify_reference(view: &gtk::ScrolledWindow) {
    use crate::find;
    let root = view.upcast_ref();
    let card = find::<gtk::Box>(root)
        .into_iter()
        .find(|b| b.style_context().has_class("studio-menu-card"))
        .unwrap();
    assert!(card.style_context().has_class("menu-current"));
    let items = find::<gtk::Button>(card.upcast_ref());
    assert_eq!(items.len(), 4);
    let status = find::<gtk::Label>(root)
        .into_iter()
        .find(|l| l.style_context().has_class("menus-status"))
        .unwrap();
    items[2].emit_clicked();
    assert!(status.text().contains("Pin to taskbar"));

    let buttons = find::<gtk::MenuButton>(root);
    assert_eq!(buttons.len(), 2);
    let files = buttons[0].popup().unwrap();
    assert!(files.style_context().has_class("menu-current"));
    let submenu = find::<gtk::MenuItem>(files.upcast_ref())
        .into_iter()
        .find_map(|item| item.submenu())
        .unwrap();
    assert!(submenu.style_context().has_class("menu-current"));
    let hidden = find::<gtk::CheckMenuItem>(files.upcast_ref())
        .pop()
        .unwrap();
    assert!(hidden.is_active());
    hidden.set_active(false);
    assert!(status.text().contains("Show Hidden Files"));
    let actions = buttons[1].popup().unwrap();
    assert!(actions.style_context().has_class("ku-actions"));
    actions.children()[1].activate();
    assert!(status.text().contains("Wallpaper"));

    let edge = find::<gtk::ComboBoxText>(root).pop().unwrap();
    assert!(edge.style_context().has_class("ku-dropdown"));
    assert_eq!(edge.active_text().as_deref(), Some("Bottom"));
    edge.set_active(Some(1));
    assert!(status.text().contains("Top"));
}
