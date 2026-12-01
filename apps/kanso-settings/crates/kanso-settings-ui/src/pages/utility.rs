use crate::pages::{make_card, make_page_scaffold, make_setting_row};
use gtk::prelude::*;
use gtk::{Align, Box as GtkBox, Button, Label, Orientation, ScrolledWindow};
use kanso_settings_core::tools::{
    find_in_path, launch_detached, probe_category_summary, UtilityCategory,
};

pub fn build_utility_page(cat: &'static UtilityCategory) -> ScrolledWindow {
    let (scrolled, body) = make_page_scaffold(cat.title, cat.subtitle);

    // ── Live Status Card ────────────────────────────────────────────────────
    let status_card = make_card("Current System Status", None);
    let status_rows = GtkBox::new(Orientation::Vertical, 8);
    populate_status(&status_rows, cat.id);
    status_card.pack_start(&status_rows, false, false, 0);

    let refresh_bar = GtkBox::new(Orientation::Horizontal, 8);
    let refresh_btn = Button::with_label("Refresh Status");
    refresh_btn.style_context().add_class("kanso-btn-secondary");
    refresh_bar.pack_end(&refresh_btn, false, false, 0);
    status_card.pack_start(&refresh_bar, false, false, 2);
    body.pack_start(&status_card, false, false, 0);

    {
        let status_rows = status_rows.clone();
        let cat_id = cat.id;
        refresh_btn.connect_clicked(move |_| {
            populate_status(&status_rows, cat_id);
        });
    }

    // ── Configuration Tools Card ────────────────────────────────────────────
    let tools_card = make_card(
        "Configuration Tools",
        Some("Kanso OS pairs lightweight, DE-independent standalone utilities with zero GNOME or KDE bloat."),
    );
    let feedback_lbl = Label::new(Some(""));
    feedback_lbl.set_halign(Align::Start);
    feedback_lbl.style_context().add_class("kanso-muted");

    for tool in cat.tools {
        let (row, ctrl) = make_setting_row(tool.label, tool.description);
        let installed = find_in_path(tool.binary).is_some();

        let btn = Button::with_label(if installed { "Launch" } else { "Not Installed" });
        if installed {
            btn.style_context().add_class("kanso-btn-primary");
            let binary = tool.binary;
            let args = tool.args;
            let label = tool.label;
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
            btn.style_context().add_class("kanso-btn-secondary");
        }

        ctrl.pack_start(&btn, false, false, 0);
        tools_card.pack_start(&row, false, false, 0);
    }

    tools_card.pack_start(&feedback_lbl, false, false, 2);
    body.pack_start(&tools_card, false, false, 0);

    scrolled
}

fn populate_status(container: &GtkBox, category_id: &str) {
    for child in container.children() {
        container.remove(&child);
    }
    let summary = probe_category_summary(category_id);
    if summary.is_empty() {
        let lbl = Label::new(Some("Ready."));
        lbl.set_halign(Align::Start);
        lbl.style_context().add_class("kanso-muted");
        container.pack_start(&lbl, false, false, 0);
    } else {
        for (k, v) in summary {
            let row = GtkBox::new(Orientation::Horizontal, 16);
            let k_lbl = Label::new(Some(&k));
            k_lbl.set_halign(Align::Start);
            k_lbl.set_valign(Align::Start);
            k_lbl.style_context().add_class("kanso-setting-title");

            let v_lbl = Label::new(Some(&v));
            v_lbl.set_halign(Align::End);
            v_lbl.set_xalign(1.0);
            v_lbl.set_line_wrap(true);
            v_lbl.set_selectable(true);
            v_lbl.style_context().add_class("kanso-muted");

            row.pack_start(&k_lbl, false, false, 0);
            row.pack_end(&v_lbl, true, true, 0);
            container.pack_start(&row, false, false, 0);
        }
    }
    container.show_all();
}
