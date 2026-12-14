use crate::pages::{make_page_scaffold, make_section, make_setting_row, BuiltPage};
use gtk::glib;
use gtk::prelude::*;
use gtk::{Align, Box as GtkBox, Button, Label, Orientation};
use kanso_settings_core::tools::{
    find_in_path, launch_detached, probe_category_summary, UtilityCategory,
};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

pub fn build_utility_page(cat: &'static UtilityCategory) -> BuiltPage {
    let (scrolled, body) = make_page_scaffold(cat.title, &[]);

    let status_card = kanso_ui::styled(kanso_ui::column(kanso_ui::GAP), "ku-section");
    let header = kanso_ui::row();
    header.pack_start(
        &kanso_ui::label("Current status", "kanso-subtitle"),
        true,
        true,
        0,
    );
    let refresh_btn = kanso_ui::icon_button("view-refresh-symbolic", "Refresh status");
    header.add(&refresh_btn);
    status_card.add(&header);
    let status_rows = kanso_ui::column(kanso_ui::GAP);
    status_card.add(&status_rows);
    body.add(&status_card);

    let refresh_status: Rc<dyn Fn()> = {
        let status_rows = status_rows.clone();
        let refresh_btn = refresh_btn.clone();
        let cat_id = cat.id;
        Rc::new(move || {
            populate_status_async(&status_rows, &refresh_btn, cat_id);
        })
    };

    refresh_status();

    {
        let refresh_status = refresh_status.clone();
        refresh_btn.connect_clicked(move |_| {
            refresh_status();
        });
    }

    let tools_card = make_section("Tools", None);
    let feedback_lbl = kanso_ui::supporting("");

    for tool in cat.tools {
        let label = tool.label.strip_prefix("Open ").unwrap_or(tool.label);
        let (row, ctrl) = make_setting_row(label, tool.description);
        let installed = find_in_path(tool.binary).is_some();

        let btn = kanso_ui::button(
            if installed { "Open" } else { "Unavailable" },
            kanso_ui::Action::Secondary,
        );
        if let Some(a) = btn.accessible() {
            a.set_name(&format!("Open {label}"));
        }
        if installed {
            let binary = tool.binary;
            let args = tool.args;
            let feedback = feedback_lbl.clone();
            btn.connect_clicked(move |_| match launch_detached(binary, args) {
                Ok(()) => {
                    feedback.style_context().remove_class("kanso-status-warn");
                    feedback.style_context().add_class("kanso-status-ok");
                    feedback.set_text(&format!("Launched {label} ({binary})."));
                }
                Err(err) => {
                    feedback.style_context().remove_class("kanso-status-ok");
                    feedback.style_context().add_class("kanso-status-warn");
                    feedback.set_text(&format!("Failed to launch {binary}: {err}"));
                }
            });
        } else {
            btn.set_sensitive(false);
        }

        ctrl.pack_start(&btn, false, false, 0);
        tools_card.pack_start(&row, false, false, 0);
    }

    tools_card.pack_start(&feedback_lbl, false, false, 2);
    body.pack_start(&tools_card, false, false, 0);

    BuiltPage {
        root: scrolled.clone().upcast(),
        scroller: scrolled,
        undo: None,
        reload: Some(refresh_status),
        anchors: Default::default(),
    }
    .with_anchor("status", &status_card)
    .with_anchor("tools", &tools_card)
}

fn populate_status_async(container: &GtkBox, refresh_btn: &Button, category_id: &'static str) {
    if container.children().is_empty() {
        let lbl = Label::new(Some("Checking system status…"));
        lbl.set_halign(Align::Start);
        lbl.style_context().add_class("kanso-body");
        lbl.style_context().add_class("kanso-muted");
        container.pack_start(&lbl, false, false, 0);
        container.show_all();
    }
    refresh_btn.set_sensitive(false);

    let (tx, rx) = mpsc::channel::<Vec<(String, String)>>();
    thread::spawn(move || {
        let _ = tx.send(probe_category_summary(category_id));
    });

    let container_ui = container.clone();
    let refresh_btn_ui = refresh_btn.clone();
    glib::timeout_add_local(Duration::from_millis(16), move || match rx.try_recv() {
        Ok(summary) => {
            render_status_rows(&container_ui, summary);
            refresh_btn_ui.set_sensitive(true);
            glib::ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(mpsc::TryRecvError::Disconnected) => {
            refresh_btn_ui.set_sensitive(true);
            glib::ControlFlow::Break
        }
    });
}

fn render_status_rows(container: &GtkBox, summary: Vec<(String, String)>) {
    for child in container.children() {
        container.remove(&child);
    }
    if summary.is_empty() {
        let lbl = Label::new(Some("Ready."));
        lbl.set_halign(Align::Start);
        lbl.style_context().add_class("kanso-body");
        lbl.style_context().add_class("kanso-muted");
        container.pack_start(&lbl, false, false, 0);
    } else {
        for (k, v) in summary {
            let row = GtkBox::new(Orientation::Horizontal, 16);
            let k_lbl = Label::new(Some(&k));
            k_lbl.set_halign(Align::Start);
            k_lbl.set_valign(Align::Start);
            k_lbl.style_context().add_class("kanso-body-lg");
            k_lbl.style_context().add_class("kanso-setting-title");

            let v_lbl = Label::new(Some(&v));
            v_lbl.set_halign(Align::End);
            v_lbl.set_xalign(1.0);
            v_lbl.set_line_wrap(true);
            v_lbl.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
            v_lbl.set_selectable(true);
            v_lbl.style_context().add_class("kanso-body");
            v_lbl.style_context().add_class("kanso-muted");

            row.pack_start(&k_lbl, false, false, 0);
            row.pack_end(&v_lbl, true, true, 0);
            container.pack_start(&row, false, false, 0);
        }
    }
    container.show_all();
}
