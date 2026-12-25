use crate::{engine::Conflict, window::*};
use gtk::prelude::*;
use kanso_ui::{self as ui, Action};
use std::{path::PathBuf, sync::mpsc::Sender};

pub struct Question {
    pub path: PathBuf,
    pub proposed: PathBuf,
    pub replace: bool,
    pub reply: Sender<(Conflict, bool)>,
}

pub fn ask(app: &App, question: Question) {
    let card = ui::dialog::card(true);
    card.add(&ui::label("An item already exists", "kanso-heading"));
    let label = short(&question.path.display().to_string());
    label.set_width_chars(44);
    label.set_tooltip_text(Some(&question.path.display().to_string()));
    card.add(&label);
    let name = short(&format!(
        "Save as New creates {}",
        question.proposed.file_name().unwrap().to_string_lossy()
    ));
    name.set_width_chars(44);
    name.set_tooltip_text(Some(&question.proposed.display().to_string()));
    card.add(&name);
    if question.replace {
        card.add(&ui::supporting(
            "Replace moves this file to Trash and requires individual confirmation.",
        ));
    }
    let all = ui::checkbox("Apply to all conflicts");
    card.add(&all);
    let row = ui::row();
    let cancel = ui::button("Cancel", Action::Secondary);
    row.add(&cancel);
    let keep = ui::button("Save as New", Action::Primary);
    for (name, choice) in [
        ("Skip", Conflict::Skip),
        ("Replace", Conflict::Replace),
        ("Save as New", Conflict::SaveAsNew),
    ] {
        if choice == Conflict::Replace && !question.replace {
            continue;
        }
        let button = match choice {
            Conflict::SaveAsNew => keep.clone(),
            Conflict::Replace => ui::button(name, Action::Destructive),
            Conflict::Skip => ui::button(name, Action::Secondary),
        };
        if choice == Conflict::Replace {
            let replace = button.downgrade();
            all.connect_toggled(move |control| {
                if let Some(b) = replace.upgrade() {
                    b.set_sensitive(!control.is_active())
                }
            });
        }
        let (reply, all) = (question.reply.clone(), all.clone());
        button.connect_clicked(move |b| {
            let _ = reply.send((choice, all.is_active()));
            if choice != Conflict::SaveAsNew {
                b.toplevel()
                    .unwrap()
                    .downcast::<gtk::Window>()
                    .unwrap()
                    .close()
            }
        });
        row.add(&button);
    }
    card.add(&row);
    ui::dialog::present(
        &app.stop,
        "Extraction conflict",
        &card,
        &cancel,
        &keep,
        false,
        keep.upcast_ref(),
    );
}
