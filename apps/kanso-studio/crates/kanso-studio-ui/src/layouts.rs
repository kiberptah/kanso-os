//! Interactive button arrangements. All values belong to these examples.
use gtk::prelude::*;
use gtk::{Align, Box};
use kanso_ui::{Action::*, *};
use std::cell::Cell;
use std::rc::Rc;

pub fn page(gradients: &crate::gradients::Lab) -> Box {
    let page = column(SECTION);
    page.add(&display(gradients));
    page.add(&headphones());
    page.add(&save_dialog());
    page.add(&supporting("These examples only change the preview."));
    page
}

fn summary(symbol: &str, title: &str, detail: &gtk::Label) -> Box {
    let line = row();
    let glyph = styled(icon(symbol), "studio-badge");
    glyph.set_pixel_size(24);
    glyph.set_valign(Align::Center);
    line.add(&glyph);
    let text = column(3);
    text.set_valign(Align::Center);
    text.add(&label(title, "kanso-subtitle"));
    text.add(detail);
    line.pack_start(&text, true, true, 0);
    line
}

fn actions(leading: &gtk::Button, cancel: &gtk::Button, primary: &gtk::Button) -> Box {
    let line = styled(row(), "studio-actions");
    leading.set_halign(Align::Start);
    line.pack_start(leading, true, true, 0);
    line.add(cancel);
    line.add(primary);
    line
}

fn display(gradients: &crate::gradients::Lab) -> Box {
    let panel = styled(column(SECTION), "ku-panel");
    let status = supporting("Current scale is 125%");
    let setting = summary("video-display-symbolic", "Display scale", &status);
    let scale = gradients.dropdown(&["100%", "125%", "150%", "175%", "200%"]);
    scale.set_active(Some(2));
    scale.set_valign(Align::Center);
    if let Some(a) = scale.accessible() {
        a.set_name("Preview display scale");
    }
    setting.add(&scale);
    panel.add(&setting);

    let reset = button("Restore default", Quiet);
    let cancel = button("Cancel", Secondary);
    let apply = button("Apply", Primary);
    let saved = Rc::new(Cell::new(Some(1)));
    let choice = scale.clone();
    reset.connect_clicked(move |_| choice.set_active(Some(0)));
    let choice = scale.clone();
    let previous = saved.clone();
    let feedback = status.clone();
    cancel.connect_clicked(move |_| {
        choice.set_active(previous.get());
        feedback.set_text(&format!(
            "Kept the scale at {}",
            choice.active_text().unwrap()
        ));
    });
    apply.connect_clicked(move |_| {
        saved.set(scale.active());
        status.set_text(&format!("Applied {} scale", scale.active_text().unwrap()));
    });
    panel.add(&actions(&reset, &cancel, &apply));
    panel
}

fn headphones() -> Box {
    const PAIRED: &str = "Paired · Ready to connect";
    const CONNECTED: &str = "Connected · 86% battery";
    let status = supporting(PAIRED);
    let line = styled(
        summary("audio-headphones-symbolic", "Studio headphones", &status),
        "studio-device",
    );
    let forget = button("Forget", Destructive);
    let connect = button("Connect", Primary);
    for b in [&forget, &connect] {
        b.set_valign(Align::Center);
        line.add(b);
    }
    let connected = Rc::new(Cell::new(false));
    let state = connected.clone();
    let feedback = status.clone();
    connect.connect_clicked(move |b| {
        let on = !state.get();
        state.set(on);
        b.set_label(if on { "Disconnect" } else { "Connect" });
        feedback.set_text(if on { CONNECTED } else { PAIRED });
    });
    forget.connect_clicked(move |b| {
        let undo = !connect.is_sensitive();
        if connect.is_focus() {
            b.grab_focus();
        }
        connect.set_sensitive(undo);
        if undo {
            b.style_context().add_class("ku-destructive");
            b.set_label("Forget");
        } else {
            b.style_context().remove_class("ku-destructive");
            b.set_label("Undo");
        }
        status.set_text(match (undo, connected.get()) {
            (false, _) => "Device forgotten",
            (true, true) => CONNECTED,
            (true, false) => PAIRED,
        });
    });
    line
}

fn save_dialog() -> Box {
    let backdrop = styled(column(0), "studio-backdrop");
    let panel = styled(column(SECTION), "ku-panel studio-dialog");
    panel.set_halign(Align::Center);
    const TITLE: &str = "Save changes to “Field notes”?";
    const DETAIL: &str = "Closing without saving will discard your edits.";
    let detail = supporting(DETAIL);
    let heading = label(TITLE, "kanso-subtitle");
    let text = column(6);
    text.add(&heading);
    text.add(&detail);
    panel.add(&text);

    let discard = button("Discard", Destructive);
    let cancel = button("Cancel", Secondary);
    let save = button("Save", Primary);

    let stack = gtk::Stack::new();
    let reopen = button("Reopen dialog", Secondary);
    reopen.set_halign(Align::End);
    stack.add_named(&actions(&discard, &cancel, &save), "prompt");
    stack.add_named(&reopen, "result");
    for (b, message) in [
        (&discard, "Edits discarded"),
        (&cancel, "Editing resumed"),
        (&save, "Changes saved"),
    ] {
        let stack = stack.downgrade();
        let reopen = reopen.downgrade();
        let title = heading.clone();
        let status = detail.clone();
        b.connect_clicked(move |_| {
            if let (Some(stack), Some(reopen)) = (stack.upgrade(), reopen.upgrade()) {
                title.set_text("Field notes");
                status.set_text(message);
                stack.set_visible_child_name("result");
                reopen.grab_focus();
            }
        });
    }
    let prompt = stack.downgrade();
    reopen.connect_clicked(move |_| {
        if let Some(stack) = prompt.upgrade() {
            heading.set_text(TITLE);
            detail.set_text(DETAIL);
            stack.set_visible_child_name("prompt");
            save.grab_focus();
        }
    });
    panel.add(&stack);
    backdrop.add(&panel);
    backdrop
}
