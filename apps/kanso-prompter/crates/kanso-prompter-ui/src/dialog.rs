use crate::style::install_css;
use gtk::gdk::keys::constants as keys;
use gtk::glib::{self, ControlFlow, Propagation};
use gtk::pango::WrapMode;
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, CheckButton, Entry, EntryIconPosition, IconSize, Image,
    InputPurpose, Label, Orientation, ProgressBar, Window, WindowPosition, WindowType,
};
use kanso_prompter_core::paths::KansoPrompterPaths;
use kanso_prompter_core::protocol::{
    password_strength_score, validate_password_input, PasswordValidation, PromptProperties,
    PromptType,
};
use kanso_ui::{self as ui, Action};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::Duration;
use tokio::sync::oneshot;
use zeroize::Zeroizing;

#[derive(Debug)]
pub enum UiResponse {
    Accepted {
        secret: Option<Zeroizing<String>>,
        choice_chosen: bool,
    },
    Cancelled,
}

pub enum UiCommand {
    ShowOrUpdate {
        prompt_type: PromptType,
        properties: Box<PromptProperties>,
        response_tx: oneshot::Sender<UiResponse>,
    },
    Close,
    Shutdown,
}

struct ActivePromptSlot {
    prompt_type: PromptType,
    password_new: bool,
    response_tx: Option<oneshot::Sender<UiResponse>>,
}

struct PromptDialog {
    window: Window,
    provider: ui::foundation::LiveStyle,
    message_label: Label,
    description_label: Label,
    warning_box: GtkBox,
    warning_label: Label,
    password_section: GtkBox,
    password_label: Label,
    password_entry: Entry,
    confirm_box: GtkBox,
    confirm_entry: Entry,
    feedback_label: Label,
    strength_box: GtkBox,
    strength_bar: ProgressBar,
    strength_label: Label,
    choice_check: CheckButton,
    cancel_btn: Button,
    confirm_btn: Button,
    slot: Rc<RefCell<Option<ActivePromptSlot>>>,
}

impl PromptDialog {
    fn new(paths: KansoPrompterPaths) -> Rc<Self> {
        let provider = install_css(&paths);

        let window = Window::new(WindowType::Toplevel);
        ui::foundation::bind_window(&window);
        window.set_title("Authentication Required");
        window.set_role("kanso-prompter");
        window.set_position(WindowPosition::Center);
        window.set_resizable(false);
        window.set_default_size(430, -1);
        window.set_size_request(430, -1);
        window.set_keep_above(true);
        window.set_icon_name(Some("dialog-password-symbolic"));
        window.style_context().add_class("ku-prompt");

        // Enable RGBA visual so GTK3 paints @kanso_bg translucently for Wayfire Acrylic blur
        if let Some(screen) = gtk::prelude::WidgetExt::screen(&window) {
            if let Some(visual) = screen.rgba_visual() {
                window.set_visual(Some(&visual));
            }
        }

        let root = GtkBox::new(Orientation::Vertical, 14);
        root.style_context().add_class("ku-prompt-body");

        // Header: icon badge + message & description
        let header = GtkBox::new(Orientation::Horizontal, 14);
        header.set_valign(Align::Start);

        let icon_badge = GtkBox::new(Orientation::Vertical, 0);
        icon_badge.set_valign(Align::Start);
        icon_badge.style_context().add_class("ku-app-icon-compact");
        let icon = Image::from_icon_name(Some("dialog-password-symbolic"), IconSize::LargeToolbar);
        icon.set_pixel_size(24);
        icon_badge.pack_start(&icon, false, false, 0);

        let text_col = GtkBox::new(Orientation::Vertical, 5);
        text_col.set_hexpand(true);

        let message_label = Label::new(None);
        message_label.set_halign(Align::Start);
        message_label.set_xalign(0.0);
        message_label.set_line_wrap(true);
        message_label.set_line_wrap_mode(WrapMode::WordChar);
        message_label.set_max_width_chars(38);
        message_label.style_context().add_class("kanso-title-4");

        let description_label = Label::new(None);
        description_label.set_halign(Align::Start);
        description_label.set_xalign(0.0);
        description_label.set_line_wrap(true);
        description_label.set_line_wrap_mode(WrapMode::WordChar);
        description_label.set_max_width_chars(46);
        description_label.style_context().add_class("kanso-body");
        description_label.style_context().add_class("ku-muted");

        text_col.pack_start(&message_label, false, false, 0);
        text_col.pack_start(&description_label, false, false, 0);

        header.pack_start(&icon_badge, false, false, 0);
        header.pack_start(&text_col, true, true, 0);
        root.pack_start(&header, false, false, 0);

        // Warning banner (shown on wrong password or destructive warning)
        let warning_box = GtkBox::new(Orientation::Horizontal, 8);
        warning_box.style_context().add_class("ku-alert");
        let warning_icon = Image::from_icon_name(Some("dialog-warning-symbolic"), IconSize::Menu);
        let warning_label = Label::new(None);
        warning_label.set_halign(Align::Start);
        warning_label.set_xalign(0.0);
        warning_label.set_line_wrap(true);
        warning_label.set_max_width_chars(44);
        warning_label.style_context().add_class("kanso-body-medium");
        warning_box.pack_start(&warning_icon, false, false, 0);
        warning_box.pack_start(&warning_label, true, true, 0);
        root.pack_start(&warning_box, false, false, 0);

        // Password fields section
        let password_section = GtkBox::new(Orientation::Vertical, 10);

        let pw_group = GtkBox::new(Orientation::Vertical, 5);
        let password_label = Label::new(Some("Password"));
        password_label.set_halign(Align::Start);
        password_label
            .style_context()
            .add_class("kanso-body-medium");
        let password_entry = make_password_entry("Enter password");
        password_label.set_mnemonic_widget(Some(&password_entry));
        pw_group.pack_start(&password_label, false, false, 0);
        pw_group.pack_start(&password_entry, false, false, 0);
        password_section.pack_start(&pw_group, false, false, 0);

        let confirm_box = GtkBox::new(Orientation::Vertical, 5);
        let confirm_label = Label::new(Some("Confirm password"));
        confirm_label.set_halign(Align::Start);
        confirm_label.style_context().add_class("kanso-body-medium");
        let confirm_entry = make_password_entry("Re-enter password");
        confirm_label.set_mnemonic_widget(Some(&confirm_entry));
        confirm_box.pack_start(&confirm_label, false, false, 0);
        confirm_box.pack_start(&confirm_entry, false, false, 0);
        password_section.pack_start(&confirm_box, false, false, 0);

        // Strength indicator for new passwords
        let strength_box = GtkBox::new(Orientation::Horizontal, 8);
        let strength_bar = ui::styled(ProgressBar::new(), "ku-progress");
        strength_bar.set_hexpand(true);
        strength_bar.set_valign(Align::Center);
        if let Some(accessible) = strength_bar.accessible() {
            accessible.set_name("Password strength");
        }
        let strength_label = Label::new(None);
        strength_label.style_context().add_class("kanso-caption");
        strength_label.style_context().add_class("ku-muted");
        strength_box.pack_start(&strength_bar, true, true, 0);
        strength_box.pack_start(&strength_label, false, false, 0);
        password_section.pack_start(&strength_box, false, false, 0);

        // Hint or mismatch line
        let feedback_label = Label::new(None);
        feedback_label.set_halign(Align::Start);
        feedback_label.set_xalign(0.0);
        feedback_label.set_line_wrap(true);
        feedback_label.set_max_width_chars(48);
        feedback_label.style_context().add_class("kanso-caption");
        password_section.pack_start(&feedback_label, false, false, 0);

        root.pack_start(&password_section, false, false, 0);

        // Optional choice checkbox
        let choice_check = ui::checkbox("");
        choice_check.set_halign(Align::Start);
        root.pack_start(&choice_check, false, false, 0);

        // Action buttons
        let actions = GtkBox::new(Orientation::Horizontal, 8);
        actions.set_halign(Align::End);
        actions.set_margin_top(4);

        let cancel_btn = ui::button("Cancel", Action::Secondary);

        let confirm_btn = ui::button("Unlock", Action::Primary);
        confirm_btn.set_can_default(true);

        actions.pack_start(&cancel_btn, false, false, 0);
        actions.pack_start(&confirm_btn, false, false, 0);
        root.pack_start(&actions, false, false, 0);

        window.add(&root);
        window.set_default(Some(&confirm_btn));
        // In GTK3 all newly created widgets default to visible=false; show the
        // container tree up front so show_or_update can toggle optional sections.
        root.show_all();

        let dialog = Rc::new(Self {
            window,
            provider,
            message_label,
            description_label,
            warning_box,
            warning_label,
            password_section,
            password_label,
            password_entry,
            confirm_box,
            confirm_entry,
            feedback_label,
            strength_box,
            strength_bar,
            strength_label,
            choice_check,
            cancel_btn,
            confirm_btn,
            slot: Rc::new(RefCell::new(None)),
        });

        dialog.wire_signals();
        dialog
    }

    fn wire_signals(self: &Rc<Self>) {
        // Validation updates on entry changes
        let d_pw = Rc::clone(self);
        self.password_entry.connect_changed(move |_| {
            d_pw.refresh_validation();
        });

        let d_cf = Rc::clone(self);
        self.confirm_entry.connect_changed(move |_| {
            d_cf.refresh_validation();
        });

        // Enter key submits (or moves focus from password -> confirm when creating new password)
        let d_act_pw = Rc::clone(self);
        self.password_entry.connect_activate(move |_| {
            let needs_confirm = d_act_pw
                .slot
                .borrow()
                .as_ref()
                .is_some_and(|s| s.password_new);
            if needs_confirm
                && !d_act_pw.password_entry.text().is_empty()
                && d_act_pw.confirm_entry.text().is_empty()
            {
                d_act_pw.confirm_entry.grab_focus();
            } else {
                d_act_pw.try_submit();
            }
        });

        let d_act_cf = Rc::clone(self);
        self.confirm_entry.connect_activate(move |_| {
            d_act_cf.try_submit();
        });

        let d_ok = Rc::clone(self);
        self.confirm_btn.connect_clicked(move |_| {
            d_ok.try_submit();
        });

        let d_cancel = Rc::clone(self);
        self.cancel_btn.connect_clicked(move |_| {
            d_cancel.cancel_active();
        });

        // Escape cancels cleanly
        let d_key = Rc::clone(self);
        self.window.connect_key_press_event(move |_, ev| {
            if ev.keyval() == keys::Escape {
                d_key.cancel_active();
                Propagation::Stop
            } else {
                Propagation::Proceed
            }
        });

        // Window close button (X / Alt+F4) cancels instead of destroying the reusable window
        let d_del = Rc::clone(self);
        self.window.connect_delete_event(move |_, _| {
            d_del.cancel_active();
            Propagation::Stop
        });
    }

    fn show_or_update(
        &self,
        prompt_type: PromptType,
        properties: PromptProperties,
        response_tx: oneshot::Sender<UiResponse>,
    ) {
        // Cancel any superseded slot so no oneshot leaks
        if let Some(mut prev) = self.slot.borrow_mut().take() {
            if let Some(tx) = prev.response_tx.take() {
                let _ = tx.send(UiResponse::Cancelled);
            }
        }

        // Reload Kanso Acrylic tokens so Dark/Light & accent changes apply immediately
        self.provider.reload();

        self.window.set_title(properties.effective_title());

        let msg_text = properties
            .message
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| properties.effective_title());
        self.message_label.set_text(msg_text);

        if let Some(desc) = properties.description.as_deref().filter(|s| !s.is_empty()) {
            self.description_label.set_text(desc);
            self.description_label.show();
        } else {
            self.description_label.hide();
        }

        if let Some(warn) = properties.warning.as_deref().filter(|s| !s.is_empty()) {
            self.warning_label.set_text(warn);
            self.warning_box.show_all();
        } else {
            self.warning_box.hide();
        }

        // Clear any prior secret input before presenting
        self.clear_entries();

        if prompt_type == PromptType::Password {
            self.password_label.set_text(if properties.password_new {
                "New password"
            } else {
                "Password"
            });
            self.password_section.show_all();
            if properties.password_new {
                self.confirm_box.show_all();
            } else {
                self.confirm_box.hide();
                self.strength_box.hide();
                self.feedback_label.hide();
            }
        } else {
            self.password_section.hide();
        }

        if let Some(choice) = properties.choice_label.as_deref().filter(|s| !s.is_empty()) {
            self.choice_check.set_label(choice);
            self.choice_check.set_active(properties.choice_chosen);
            self.choice_check.show();
        } else {
            self.choice_check.set_active(false);
            self.choice_check.hide();
        }

        self.cancel_btn
            .set_label(properties.effective_cancel_label());
        self.confirm_btn
            .set_label(properties.effective_continue_label(prompt_type));

        *self.slot.borrow_mut() = Some(ActivePromptSlot {
            prompt_type,
            password_new: properties.password_new,
            response_tx: Some(response_tx),
        });

        self.refresh_validation();
        self.window.set_sensitive(true);
        self.window.resize(430, 1);
        self.window.show();
        self.window.present();

        if prompt_type == PromptType::Password {
            self.password_entry.grab_focus();
        } else {
            self.confirm_btn.grab_focus();
        }
    }

    fn refresh_validation(&self) {
        let (prompt_type, password_new) = match self.slot.borrow().as_ref() {
            Some(s) => (s.prompt_type, s.password_new),
            None => return,
        };

        let pw = self.password_entry.text();
        let cf = self.confirm_entry.text();
        let validation = validate_password_input(prompt_type, password_new, &pw, &cf);

        let fb_ctx = self.feedback_label.style_context();
        fb_ctx.remove_class("ku-muted");
        fb_ctx.remove_class("ku-error");

        self.confirm_entry.style_context().remove_class("error");
        match validation {
            PasswordValidation::Mismatch => {
                self.confirm_btn.set_sensitive(false);
                self.confirm_entry.style_context().add_class("error");
                self.feedback_label.set_text("Passwords do not match.");
                fb_ctx.add_class("ku-error");
                self.feedback_label.show();
            }
            PasswordValidation::Valid { hint } => {
                self.confirm_btn.set_sensitive(true);
                if let Some(text) = hint {
                    self.feedback_label.set_text(text);
                    fb_ctx.add_class("ku-muted");
                    self.feedback_label.show();
                } else {
                    self.feedback_label.hide();
                }
            }
        }

        if prompt_type == PromptType::Password && password_new && !pw.is_empty() {
            let score = password_strength_score(&pw);
            self.strength_bar
                .set_fraction((f64::from(score) / 4.0).clamp(0.0, 1.0));
            let label = match score {
                0..=1 => "Weak",
                2 => "Fair",
                3 => "Good",
                _ => "Strong",
            };
            self.strength_label.set_text(label);
            self.strength_box.show_all();
        } else {
            self.strength_bar.set_fraction(0.0);
            self.strength_box.hide();
        }
    }

    fn try_submit(&self) {
        let (prompt_type, password_new) = match self.slot.borrow().as_ref() {
            Some(s) => (s.prompt_type, s.password_new),
            None => return,
        };

        let pw = Zeroizing::new(self.password_entry.text().to_string());
        let cf = Zeroizing::new(self.confirm_entry.text().to_string());
        if validate_password_input(prompt_type, password_new, &pw, &cf)
            == PasswordValidation::Mismatch
        {
            self.refresh_validation();
            self.confirm_entry.grab_focus();
            return;
        }

        let choice_chosen = self.choice_check.is_visible() && self.choice_check.is_active();
        let tx = self
            .slot
            .borrow_mut()
            .as_mut()
            .and_then(|s| s.response_tx.take());

        self.clear_entries();
        // Temporarily disable controls while oo7-daemon verifies the password
        // (avoids double-submit while keeping the window in place for fast retry).
        self.window.set_sensitive(false);

        if let Some(tx) = tx {
            let secret = (prompt_type == PromptType::Password).then_some(pw);
            let _ = tx.send(UiResponse::Accepted {
                secret,
                choice_chosen,
            });
        }
    }

    fn cancel_active(&self) {
        let tx = self
            .slot
            .borrow_mut()
            .take()
            .and_then(|mut s| s.response_tx.take());
        self.clear_entries();
        self.window.hide();
        if let Some(tx) = tx {
            let _ = tx.send(UiResponse::Cancelled);
        }
    }

    fn close_window(&self) {
        if let Some(mut slot) = self.slot.borrow_mut().take() {
            if let Some(tx) = slot.response_tx.take() {
                let _ = tx.send(UiResponse::Cancelled);
            }
        }
        self.clear_entries();
        self.window.hide();
    }

    fn clear_entries(&self) {
        self.password_entry.set_text("");
        self.confirm_entry.set_text("");
        set_password_visibility(&self.password_entry, false);
        set_password_visibility(&self.confirm_entry, false);
    }
}

fn set_password_visibility(entry: &Entry, visible: bool) {
    entry.set_visibility(visible);
    let (icon, tooltip) = if visible {
        ("view-conceal-symbolic", "Hide password")
    } else {
        ("view-reveal-symbolic", "Show password")
    };
    entry.set_icon_from_icon_name(EntryIconPosition::Secondary, Some(icon));
    entry.set_icon_tooltip_text(EntryIconPosition::Secondary, Some(tooltip));
}

fn make_password_entry(placeholder: &str) -> Entry {
    let entry = ui::entry();
    entry.set_input_purpose(InputPurpose::Password);
    entry.set_placeholder_text(Some(placeholder));
    entry.set_activates_default(false);
    entry.set_icon_activatable(EntryIconPosition::Secondary, true);
    set_password_visibility(&entry, false);

    entry.connect_icon_press(|e, pos, _| {
        if pos == EntryIconPosition::Secondary {
            let visible = !EntryExt::is_visible(e);
            set_password_visibility(e, visible);
        }
    });

    entry
}

/// Runs the lazy GTK3 main-thread event loop.
///
/// Does **not** initialize GTK until an interactive `UiCommand::ShowOrUpdate` arrives,
/// so silent blank-password unlock and idle shutdown complete with zero Wayland/GTK setup.
pub fn run_ui_loop(rx: Receiver<UiCommand>, paths: KansoPrompterPaths) {
    glib::set_prgname(Some("kanso-prompter"));
    glib::set_application_name("Kanso Keyring Prompter");

    // Phase 1: Pure Rust wait before touching GTK
    let first_prompt = loop {
        match rx.recv() {
            Ok(UiCommand::Close) => continue,
            Ok(UiCommand::Shutdown) | Err(_) => return,
            Ok(UiCommand::ShowOrUpdate {
                prompt_type,
                properties,
                response_tx,
            }) => break (prompt_type, properties, response_tx),
        }
    };

    // Phase 2: Initialize GTK3 lazily on first interactive prompt
    if let Err(err) = gtk::init() {
        eprintln!("kanso-prompter: failed to initialize GTK3 display: {err}");
        let _ = first_prompt.2.send(UiResponse::Cancelled);
        // Drain remaining commands cleanly so callers never hang
        while let Ok(cmd) = rx.recv() {
            match cmd {
                UiCommand::ShowOrUpdate { response_tx, .. } => {
                    let _ = response_tx.send(UiResponse::Cancelled);
                }
                UiCommand::Close => {}
                UiCommand::Shutdown => break,
            }
        }
        return;
    }

    let dialog = PromptDialog::new(paths);
    dialog.show_or_update(first_prompt.0, *first_prompt.1, first_prompt.2);

    let dialog_poll = Rc::clone(&dialog);
    glib::timeout_add_local(Duration::from_millis(16), move || loop {
        match rx.try_recv() {
            Ok(UiCommand::ShowOrUpdate {
                prompt_type,
                properties,
                response_tx,
            }) => {
                dialog_poll.show_or_update(prompt_type, *properties, response_tx);
            }
            Ok(UiCommand::Close) => {
                dialog_poll.close_window();
            }
            Ok(UiCommand::Shutdown) => {
                dialog_poll.close_window();
                gtk::main_quit();
                return ControlFlow::Break;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => return ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                dialog_poll.close_window();
                gtk::main_quit();
                return ControlFlow::Break;
            }
        }
    });

    gtk::main();
}

/// Interactive local preview (`kanso-prompter demo`) without D-Bus.
pub fn run_demo(mode: &str, paths: KansoPrompterPaths) -> Result<(), String> {
    glib::set_prgname(Some("kanso-prompter"));
    gtk::init().map_err(|e| format!("failed to initialize GTK3: {e}"))?;

    let (prompt_type, properties) = match mode {
        "create" => (
            PromptType::Password,
            PromptProperties {
                title: Some("New Keyring Password".into()),
                message: Some("Choose password for new keyring".into()),
                description: Some(
                    "An application wants to create a new keyring called “Login”. Choose the password you want to use for it."
                        .into(),
                ),
                password_new: true,
                continue_label: Some("Create".into()),
                cancel_label: Some("Cancel".into()),
                ..Default::default()
            },
        ),
        "confirm" => (
            PromptType::Confirm,
            PromptProperties {
                title: Some("Confirm Access".into()),
                message: Some("Allow access to keyring?".into()),
                description: Some("Desktop Plus wants permission to read saved credentials.".into()),
                choice_label: Some("Remember this decision for this session".into()),
                continue_label: Some("Allow".into()),
                cancel_label: Some("Cancel".into()),
                ..Default::default()
            },
        ),
        _ => (
            PromptType::Password,
            PromptProperties {
                title: Some("Unlock Keyring".into()),
                message: Some("Authentication required".into()),
                description: Some(
                    "An application wants access to the keyring “Login”, but it is locked.".into(),
                ),
                continue_label: Some("Unlock".into()),
                cancel_label: Some("Cancel".into()),
                ..Default::default()
            },
        ),
    };

    let (tx, mut rx) = oneshot::channel();
    let dialog = PromptDialog::new(paths);
    dialog.show_or_update(prompt_type, properties, tx);

    let dialog_done = Rc::clone(&dialog);
    glib::timeout_add_local(Duration::from_millis(20), move || match rx.try_recv() {
        Ok(UiResponse::Accepted {
            secret,
            choice_chosen,
        }) => {
            println!(
                "demo: accepted (password_len={}, choice_chosen={choice_chosen})",
                secret.as_ref().map_or(0, |s| s.len())
            );
            dialog_done.window.hide();
            gtk::main_quit();
            ControlFlow::Break
        }
        Ok(UiResponse::Cancelled) | Err(oneshot::error::TryRecvError::Closed) => {
            println!("demo: cancelled");
            dialog_done.window.hide();
            gtk::main_quit();
            ControlFlow::Break
        }
        Err(oneshot::error::TryRecvError::Empty) => ControlFlow::Continue,
    });

    gtk::main();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn shared_fields_preserve_password_validation_and_masking() {
        kanso_ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let dialog = PromptDialog::new(KansoPrompterPaths::from_env());
        let (tx, mut rx) = oneshot::channel();
        dialog.show_or_update(
            PromptType::Password,
            PromptProperties {
                password_new: true,
                ..Default::default()
            },
            tx,
        );
        assert!(dialog.confirm_btn.is_sensitive());
        assert!(dialog.confirm_btn.style_context().has_class("ku-primary"));
        assert_eq!(
            dialog.window.default_widget(),
            Some(dialog.confirm_btn.clone().upcast())
        );
        assert!(dialog.password_entry.style_context().has_class("ku-entry"));
        assert!(dialog.strength_bar.style_context().has_class("ku-progress"));
        assert!(!EntryExt::is_visible(&dialog.password_entry));
        assert_eq!(
            dialog
                .password_entry
                .icon_tooltip_text(EntryIconPosition::Secondary)
                .as_deref(),
            Some("Show password")
        );
        set_password_visibility(&dialog.password_entry, true);
        assert_eq!(
            dialog
                .password_entry
                .icon_tooltip_text(EntryIconPosition::Secondary)
                .as_deref(),
            Some("Hide password")
        );
        dialog.password_entry.set_text("sample");
        assert!(dialog.strength_bar.fraction() > 0.0);
        dialog.confirm_entry.set_text("different");
        assert!(!dialog.confirm_btn.is_sensitive());
        assert!(dialog.confirm_entry.style_context().has_class("error"));
        assert!(dialog.feedback_label.style_context().has_class("ku-error"));
        dialog.confirm_entry.set_text("sample");
        assert!(dialog.confirm_btn.is_sensitive());
        assert!(!dialog.confirm_entry.style_context().has_class("error"));
        dialog.cancel_btn.emit_clicked();
        assert!(matches!(rx.try_recv(), Ok(UiResponse::Cancelled)));
        assert!(dialog.password_entry.text().is_empty());
        assert!(dialog.confirm_entry.text().is_empty());
        assert_eq!(
            dialog
                .password_entry
                .icon_tooltip_text(EntryIconPosition::Secondary)
                .as_deref(),
            Some("Show password")
        );
    }
}
