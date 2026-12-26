use super::{app, render, shortcuts, Media, Request};
use gtk::{
    gdk_pixbuf::{InterpType, PixbufLoader},
    glib,
    prelude::*,
    Orientation,
};
use kanso_media_core::{
    capture::Timeline,
    encoding,
    export::{self, Clip},
    library, Sound,
};
use kanso_ui::{self as ui, Action};
use std::{cell::Cell, rc::Rc, time::Duration};

fn surface(content: &gtk::Box) -> gtk::Box {
    let frame = ui::styled(ui::column(0), "kanso-extruded floating media-panel");
    frame.set_valign(gtk::Align::Start);
    content.set_margin(16);
    frame.add(content);
    frame
}

fn tile(name: &str, symbol: &str, action: fn(&Media)) -> gtk::Button {
    let b = button(name, "", Action::Secondary, action);
    let glyph = ui::icon(symbol);
    glyph.set_pixel_size(32);
    b.set_image(Some(&glyph));
    b.set_image_position(gtk::PositionType::Top);
    b.set_always_show_image(true);
    b.set_size_request(150, 100);
    b
}

fn split_row(left: &gtk::Button, right: &gtk::Button) -> gtk::Box {
    let row = gtk::Box::new(Orientation::Horizontal, 0);
    row.set_homogeneous(true);
    for button in [left, right] {
        button.style_context().add_class("ku-compact");
        button.set_height_request(50);
        row.add(button);
    }
    row
}

fn button(title: &str, icon: &str, role: Action, f: impl Fn(&Media) + 'static) -> gtk::Button {
    let b = ui::button(title, role);
    if !icon.is_empty() {
        b.set_image(Some(&ui::icon(icon)));
        b.set_always_show_image(true)
    }
    b.connect_clicked(move |_| app(&f));
    b
}

fn icon(name: &str, hint: &str, f: impl Fn(&Media) + 'static) -> gtk::Button {
    let b = ui::icon_button(name, hint);
    b.connect_clicked(move |_| app(&f));
    b
}

fn compact_icon(name: &str, hint: &str, f: impl Fn(&Media) + 'static) -> gtk::Button {
    let b = icon(name, hint, f);
    b.style_context().add_class("ku-compact");
    b
}

pub(super) fn capture_actions(path: &std::path::Path) -> [gtk::Button; 2] {
    let png = path.extension().is_some_and(|e| e == "png");
    let copy_file = path.to_owned();
    let copy = compact_icon("edit-copy-symbolic", "Copy", move |a| {
        if png {
            let file = copy_file.clone();
            a.job(move || {
                export::clipboard("image/png", &std::fs::read(file)?)?;
                Ok(Some(export::Feedback::message("Copied capture")))
            });
            return;
        }
        // Wayfire can attribute a native wl_data_source to this client and
        // export the file on paste into a Flatpak. Data-control cannot.
        let uri = gtk::gio::File::for_path(&copy_file).uri();
        let target = gtk::TargetEntry::new("text/uri-list", gtk::TargetFlags::empty(), 0);
        let clipboard = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
        if clipboard.set_with_data(&[target], move |_, data, _| {
            data.set_uris(&[uri.as_str()]);
        }) {
            a.message("Copied capture");
        } else {
            a.message("Clipboard unavailable");
        }
    });
    let path = path.to_owned();
    let reveal = compact_icon("folder-open-symbolic", "Show in folder", move |a| {
        a.send(Request::Close);
        let path = path.clone();
        a.job(move || {
            super::reveal_capture(&path)?;
            Ok(None)
        });
    });
    [copy, reveal]
}

fn check(name: &str, active: bool, set: impl Fn(&Media, bool) + 'static) -> gtk::CheckButton {
    let b = ui::checkbox(name);
    b.set_active(active);
    b.connect_toggled(move |b| app(|a| set(a, b.is_active())));
    b
}

fn dropdown(
    values: &[&str],
    selected: usize,
    set: impl Fn(&Media, usize) + 'static,
) -> ui::Dropdown {
    let d = ui::Dropdown::new(values, values.get(selected).unwrap_or(&""));
    d.connect_selected(move |i, _| app(|a| set(a, i)));
    d
}

fn choice(
    title: &str,
    values: &[&str],
    selected: usize,
    set: impl Fn(&Media, usize) + 'static,
) -> gtk::Box {
    let d = dropdown(values, selected, set);
    d.set_width(240);
    ui::setting(title, &d.button)
}

fn heading(title: &str) -> gtk::Label {
    ui::label(title, "kanso-heading")
}

fn section_label(title: &str) -> gtk::Label {
    let l = ui::label(title, "kanso-caption ku-muted");
    l.set_margin_bottom(4);
    l
}

fn separator() -> gtk::Separator {
    gtk::Separator::new(Orientation::Horizontal)
}

pub(super) fn time(seconds: f64) -> String {
    let s = seconds.round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn human_size(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{} KB", bytes / 1024)
    } else {
        format!("{bytes} B")
    }
}

/// Constrain form subpages to a comfortable reading width (~640px) left-aligned.
fn form_column() -> gtk::Box {
    let col = ui::column(24);
    col.set_halign(gtk::Align::Start);
    col.set_width_request(624);
    col
}

const DURATIONS: [u32; 3] = [15, 30, 60];

impl Media {
    fn viewport_size(&self) -> (i32, i32) {
        let display = self.window.display();
        let area = display
            .primary_monitor()
            .or_else(|| display.monitor(0))
            .map(|m| m.geometry());
        area.map_or((848, 412), |r| {
            (
                (r.width() - 144).clamp(560, 848),
                (r.height() - 244).clamp(280, 412),
            )
        })
    }

    fn scrolled(&self) -> (gtk::ScrolledWindow, gtk::Box) {
        let content = ui::column(16);
        content.set_margin_top(4);
        content.set_margin_bottom(4);
        let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
        let (width, height) = self.viewport_size();
        scroll.set_size_request(width, height);
        ui::style_scroll(&scroll);
        scroll.add(&content);
        (scroll, content)
    }

    pub(super) fn hold_for(&self, action: fn(&Media)) {
        if self.watching.get() && self.after_hold.get().is_none() {
            self.after_hold.set(Some(action));
            self.send(Request::HoldReplay);
        } else if self.after_hold.get().is_none() {
            action(self);
        }
    }

    pub(super) fn back(&self) {
        if let Some(stack) = self.gallery.upgrade() {
            if let Some(viewer) = stack.child_by_name("viewer") {
                stack.set_visible_child_name("grid");
                stack.remove(&viewer);
                if self.videos_dirty.replace(false) {
                    self.refresh_videos();
                }
                self.notice.set_reveal_child(false);
                return;
            }
        }
        self.home();
    }

    fn begin(&self, title: &str) {
        self.replay_save.set(None);
        self.replay_image.set(None);
        self.replay_section.set(None);
        if self.trimming.replace(false) || self.after_hold.take().is_some() {
            self.send(Request::WatchReplay);
        }
        self.deferred.take();
        shortcuts::cancel();
        // Rebuilding the home controls from Stop to Record is not navigation.
        if !self.main_page.get() || !title.is_empty() {
            self.dismiss_notice();
        }
        self.main_page.set(title.is_empty());
        let frame = self.body.parent().unwrap();
        for class in ["kanso-extruded", "floating", "media-panel"] {
            if title.is_empty() {
                frame.style_context().remove_class(class)
            } else {
                frame.style_context().add_class(class)
            }
        }
        self.body.set_margin(if title.is_empty() { 0 } else { 20 });
        self.clear();
        if !title.is_empty() {
            let row = ui::row();
            row.add(&icon("go-previous-symbolic", "Back", Self::back));
            row.pack_start(&ui::label(title, "kanso-subtitle"), true, true, 0);
            row.add(&icon("window-close-symbolic", "Close", |a| {
                a.send(Request::Close)
            }));
            self.body.add(&row);
        }
    }

    fn begin_subpage(&self, title: &str) -> gtk::Box {
        self.begin(title);
        let (scroll, content) = self.scrolled();
        self.body.add(&scroll);
        content
    }

    fn finish_subpage(&self, actions: &[gtk::Button]) {
        self.body.add(&separator());
        let footer = ui::row();
        footer.pack_start(&gtk::Box::new(Orientation::Horizontal, 0), true, true, 0);
        for action in actions {
            footer.add(action);
        }
        self.body.add(&footer);
        self.finish();
    }

    fn finish(&self) {
        self.body.show_all();
    }

    pub fn record(&self) {
        if self.state.borrow().recording.is_some() {
            self.send(Request::Record);
        } else {
            self.with_sources(|a| a.send(Request::Record));
        }
    }

    pub fn update_source_label(&self) {
        let Some(label) = self.source_label.upgrade() else {
            return;
        };
        let state = self.state.borrow();
        let selected = self.selection.borrow();
        let target = state.ended.as_ref().unwrap_or(&selected);
        let window = target
            .window
            .as_ref()
            .map_or("No window", |w| w.app_id.as_str());
        let display = target.display.as_deref().unwrap_or("No display");
        let description = if state.region.is_some() {
            format!("Region · {display}")
        } else if state.ended.is_some() {
            format!("Source closed · {window} · {display}")
        } else if self.watching.get() {
            format!("Buffering · {window} · {display}")
        } else if state.replay && state.visible {
            format!("Held · {window} · {display}")
        } else if !state.visible || self.discovering.get() {
            "Finding capture sources…".into()
        } else {
            format!("{window} · {display}")
        };
        label.set_text(&description);
        label.set_tooltip_text(Some(&description));
    }

    pub fn home(&self) {
        self.begin("");
        let pair = gtk::Box::new(Orientation::Horizontal, 16);
        let capture = ui::column(12);
        let bar = ui::row();
        bar.pack_start(&ui::label("Capture", "kanso-subtitle"), true, true, 0);
        bar.add(&icon("emblem-system-symbolic", "Media settings", |a| {
            a.with_sources(Self::advanced)
        }));
        bar.add(&icon("window-close-symbolic", "Close Media", |a| {
            a.send(Request::Close)
        }));
        capture.add(&bar);

        let grid = gtk::Grid::new();
        grid.set_column_homogeneous(true);
        grid.set_column_spacing(8);
        grid.set_row_spacing(10);
        let recording = self.state.borrow().recording;
        let record = ui::styled(ui::column(0), "media-split");
        let (name, symbol) = if recording.is_some() {
            ("Stop", "media-playback-stop-symbolic")
        } else {
            ("Record", "media-record-symbolic")
        };
        let primary = tile(name, symbol, Self::record);
        if recording.is_some() {
            ui::set_action(&primary, Action::Destructive);
        }
        record.add(&primary);
        let options = self.options.borrow().clone();
        let save = button("Replay", "document-save-symbolic", Action::Secondary, |a| {
            if a.options.borrow().replay_enabled {
                a.send(Request::QuickSave);
            } else {
                a.with_sources(Self::advanced);
            }
        });
        save.set_image_position(gtk::PositionType::Top);
        if options.replay_enabled {
            save.set_tooltip_text(Some("Save replay"));
        } else {
            if let Some(content) = save.child() {
                content.style_context().add_class("ku-muted");
            }
            save.set_tooltip_text(Some("Replay is off. Open settings to turn it on."));
        }
        let capturing_region = self.state.borrow().region.is_some();
        let area = button("Region", "media-record-symbolic", Action::Secondary, |a| {
            a.with_sources(|a| a.pick_region(false))
        });
        area.set_image_position(gtk::PositionType::Top);
        area.set_tooltip_text(Some("Select an area to record as MP4"));
        area.set_sensitive(recording.is_none());
        if capturing_region {
            save.set_sensitive(false);
            save.set_tooltip_text(Some("Replay resumes after region recording"));
        }
        record.add(&split_row(&save, &area));
        grid.attach(&record, 0, 0, 1, 1);
        let shot = ui::styled(ui::column(0), "media-split");
        shot.add(&tile("Full screen", "camera-photo-symbolic", |a| {
            a.with_sources(|a| a.shoot(0))
        }));
        let region = button(
            "Region",
            "edit-select-all-symbolic",
            Action::Secondary,
            |a| a.with_sources(|a| a.shoot(2)),
        );
        let gif = button("GIF", "", Action::Secondary, |a| {
            a.with_sources(|a| a.pick_region(true))
        });
        gif.set_tooltip_text(Some("Select an area to record as a silent animated GIF"));
        gif.set_sensitive(recording.is_none());
        shot.add(&split_row(&region, &gif));
        grid.attach(&shot, 1, 0, 1, 1);

        let mic = ui::action_button(gtk::Button::new(), Action::Secondary);
        let inner = ui::column(6);
        inner.set_valign(gtk::Align::Center);
        let image = ui::icon("microphone-sensitivity-high-symbolic");
        image.set_pixel_size(32);
        inner.add(&image);
        let status = ui::label("Checking…", "kanso-caption ku-muted");
        let title = ui::label("Microphone", "kanso-body-medium");
        for label in [&title, &status] {
            label.set_xalign(0.5);
            inner.add(label);
        }
        mic.add(&inner);
        mic.connect_clicked(|_| {
            app(|a| {
                a.job(|| {
                    kanso_media_core::audio::Change::Microphone.apply()?;
                    Ok(None)
                })
            })
        });
        super::sound::watch_mic(&mic, image, status);
        grid.attach(&mic, 2, 0, 1, 1);

        let switches = gtk::Grid::new();
        switches.set_margin(6);
        switches.set_halign(gtk::Align::Start);
        switches.set_column_spacing(16);
        switches.set_row_spacing(6);
        switches.attach(&ui::label("Video:", "kanso-caption"), 0, 0, 1, 1);
        switches.attach(&ui::label("Audio:", "kanso-caption"), 0, 1, 1, 1);
        let scope = ui::segmented(&["Screen", "App"], usize::from(!options.desktop)).compact();
        let desktop = scope.widget();
        desktop.set_halign(gtk::Align::Start);
        switches.attach(desktop, 1, 0, 1, 1);
        scope.buttons()[1].set_tooltip_text(Some("Keep only this window, including earlier footage. Gaps freeze or start black. System audio still includes all playback."));

        let audio = gtk::Box::new(Orientation::Horizontal, 12);
        audio.set_halign(gtk::Align::Start);
        switches.attach(&audio, 1, 1, 1, 1);
        let preference = |name: &str, symbol: &str, description: &str, active: bool| {
            let row = gtk::Box::new(Orientation::Horizontal, 6);
            let image = ui::icon(symbol);
            image.set_pixel_size(16);
            row.add(&image);
            row.add(&ui::label(name, "kanso-caption"));
            let toggle = ui::settings::toggle(active);
            if let Some(a) = toggle.accessible() {
                a.set_name(description);
            }
            row.add(&toggle);
            if !audio.children().is_empty() {
                let divider = gtk::Separator::new(Orientation::Vertical);
                divider.set_margin_top(4);
                divider.set_margin_bottom(4);
                audio.add(&divider);
            }
            audio.add(&row);
            toggle
        };
        let application = preference(
            "App",
            "application-x-executable-symbolic",
            "Include app audio",
            options.sound != Sound::Silent,
        );
        let system = preference(
            "System",
            "audio-volume-high-symbolic",
            "Include system sounds",
            options.sound == Sound::System,
        );
        let voice = preference(
            "Mic",
            "microphone-sensitivity-high-symbolic",
            "Include microphone audio",
            options.mic,
        );
        voice.set_tooltip_text(Some(
            "Remember this choice across logins for recordings and replay. System mute still applies.",
        ));
        voice.connect_active_notify(|s| {
            app(|a| {
                a.persist(|o| o.mic = s.is_active());
                if a.watching.get() {
                    a.send(Request::WatchReplay);
                }
            })
        });
        system.set_tooltip_text(Some(
            "The system mix includes the selected app and all other playback",
        ));
        application.set_tooltip_text(Some("With System off, capture the selected window’s matching audio stream. Shared streams can include other windows. Turning App off also turns System off."));
        let can_restrict = self
            .state
            .borrow()
            .fixed
            .as_ref()
            .is_some_and(|s| s.window.is_some());
        desktop.set_sensitive(
            !capturing_region && (recording.is_none() || (options.desktop && can_restrict)),
        );
        if recording.is_some() && options.desktop && !can_restrict {
            desktop.set_tooltip_text(Some(
                "Focus a uniquely identifiable window and reopen Media to restrict this recording.",
            ));
        }
        let selector = desktop.downgrade();
        scope.connect_changed(move |index| {
            let window = index == 1;
            app(|a| {
                a.persist(|o| o.desktop = !window);
                if window && a.state.borrow().recording.is_some() {
                    if let Some(selector) = selector.upgrade() {
                        selector.set_sensitive(false);
                    }
                    a.send(Request::Restrict);
                }
            })
        });
        let other = system.downgrade();
        application.connect_active_notify(move |s| {
            if let Some(system) = other.upgrade() {
                if !s.is_active() {
                    system.set_active(false);
                }
                app(|a| {
                    a.persist(|o| o.sound = Sound::playback(s.is_active(), system.is_active()))
                });
            }
        });
        system.connect_active_notify(move |s| {
            if !s.is_sensitive() {
                return;
            }
            if s.is_active() {
                application.set_active(true);
            }
            app(|a| {
                a.persist(|o| o.sound = Sound::playback(application.is_active(), s.is_active()))
            });
        });
        grid.attach(&switches, 0, 1, 3, 1);
        if let Some((_, paused)) = recording {
            let control = button(
                if paused { "Resume" } else { "Pause" },
                "",
                Action::Quiet,
                |a| a.send(Request::Pause),
            );
            control.set_valign(gtk::Align::Center);
            grid.attach(&control, 2, 3, 1, 1);
        }
        grid.attach(&separator(), 0, 2, 3, 1);
        for (col, title, ext) in [(0, "Captures", "mp4"), (1, "Screenshots", "png")] {
            let folder = ui::action_button(gtk::Button::new(), Action::Quiet);
            let line = gtk::Box::new(Orientation::Horizontal, 6);
            line.add(&ui::icon("folder-symbolic"));
            line.add(&ui::label(title, "kanso-body"));
            folder.add(&line);
            folder.connect_clicked(move |_| {
                app(|a| {
                    a.visit.replace(library::Visit::open(ext == "png"));
                    a.open_gallery(ext);
                })
            });
            grid.attach(&folder, col, 3, 1, 1);
        }
        capture.add(&grid);

        let performance = surface(&self.performance);
        let sound = surface(&self.mixer);
        let sides = gtk::SizeGroup::new(gtk::SizeGroupMode::Both);
        sides.add_widget(&performance);
        sides.add_widget(&sound);
        let center = surface(&capture);
        let display = self.window.display();
        let monitor = self
            .window
            .window()
            .and_then(|w| display.monitor_at_window(&w))
            .or_else(|| display.primary_monitor())
            .or_else(|| display.monitor(0));
        if let Some(area) = monitor.map(|m| m.geometry()).filter(|r| r.width() < 1170) {
            // Keep Capture reachable at smaller logical resolutions.
            let stack = ui::column(16);
            center.set_halign(gtk::Align::Center);
            stack.add(&center);
            pair.add(&performance);
            pair.add(&sound);
            stack.add(&pair);
            let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
            scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
            // Leave room beneath the centered panel for multi-line feedback.
            scroll.set_size_request(
                (area.width() - 32).min(660),
                (area.height() - 208).clamp(200, 810),
            );
            ui::style_scroll(&scroll);
            scroll.add(&stack);
            self.body.add(&scroll);
        } else {
            pair.add(&performance);
            pair.add(&center);
            pair.add(&sound);
            self.body.add(&pair);
        }
        self.finish();
    }

    pub(super) fn sound_controls(&self) {
        let content = self.begin_subpage("Audio controls");
        content.add(&self.sound);
        self.finish();
    }

    pub(super) fn advanced(&self) {
        let content = self.begin_subpage("Capture and replay");
        let replay = ui::column(0);
        self.replay_section.set(Some(&replay));
        content.add(&replay);
        self.refresh_replay();
        content.add(&separator());
        self.settings(&content);

        self.body.add(&separator());
        let footer = ui::row();
        let left_slot = gtk::Box::new(Orientation::Horizontal, 8);
        left_slot.set_valign(gtk::Align::Center);
        left_slot.add(&self.hint);
        footer.pack_start(&left_slot, true, true, 0);
        footer.add(&button(
            "Shortcuts",
            "input-keyboard-symbolic",
            Action::Quiet,
            |a| {
                let page = a.begin_subpage("Keyboard shortcuts");
                let form = form_column();
                form.add(&shortcuts::panel());
                page.add(&form);
                a.finish_subpage(&[button("Done", "", Action::Primary, Self::home)]);
            },
        ));
        self.body.add(&footer);
        self.finish();
    }

    // A first video frame must not reset the scroll position or rebuild
    // device selectors while the user is editing the capture options.
    pub(super) fn refresh_replay(&self) {
        let Some(content) = self.replay_section.upgrade() else {
            return;
        };
        for child in content.children() {
            content.remove(&child);
        }
        let s = self.state.borrow();
        let opts = self.options.borrow().clone();
        let active = opts.replay_enabled;
        let available = s.progress.map_or_else(
            || s.frozen.available(export::visual(opts.desktop)),
            |(display, window)| if opts.desktop { display } else { window },
        );
        let selected = self.selection.borrow();
        let target = s.ended.as_ref().unwrap_or(&selected);
        let window = target
            .window
            .as_ref()
            .map_or("No window", |w| w.app_id.as_str());
        let display = target.display.as_deref().unwrap_or("No display");
        let dest = if opts.desktop { display } else { window };
        let split = gtk::Box::new(Orientation::Horizontal, 24);

        // Left column: recessed preview viewport (no border)
        let preview_col = ui::styled(ui::column(12), "media-surface");
        preview_col.set_height_request(332);
        if available > 0. {
            let image = gtk::Image::new();
            image.set_size_request(432, 243);
            self.replay_image.set(Some(&image));
            if s.frozen.has(export::visual(opts.desktop)) {
                preview(&image, s.frozen.clone(), opts.desktop, 0., 432);
            }
            if s.progress.is_some() {
                self.send(Request::Preview);
            }
            let review = ui::action_button(gtk::Button::new(), Action::Quiet);
            review.style_context().add_class("media-preview-btn");
            review.add(&image);
            review.set_tooltip_text(Some("Trim replay or save a frame"));
            review.connect_clicked(|_| app(|a| a.hold_for(Media::review)));
            preview_col.pack_start(&review, true, true, 0);

            let info = ui::row();
            let name = ui::label(
                &format!(
                    "{} · {dest}",
                    if opts.desktop {
                        "Full desktop"
                    } else {
                        "Window only"
                    }
                ),
                "kanso-caption ku-muted",
            );
            name.set_max_width_chars(30);
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);
            info.pack_start(&name, true, true, 0);
            let trim = button("Trim", "edit-cut-symbolic", Action::Quiet, |a| {
                a.hold_for(Self::review)
            });
            trim.style_context().add_class("ku-compact");
            info.add(&trim);
            preview_col.add(&info);
        } else {
            let center = ui::column(12);
            center.set_valign(gtk::Align::Center);
            let title_text = if s.ended.is_some() {
                "Capture source closed"
            } else if active {
                "Waiting for frames"
            } else {
                "Replay is off"
            };
            let title = ui::label(title_text, "kanso-heading");
            title.set_xalign(0.5);
            center.add(&title);
            let explanation = if s.ended.is_some() {
                "Check the other source for remaining footage before closing Media."
            } else if active && target.window.is_none() && !opts.desktop {
                "No window selected. Select Screen to review the display."
            } else if self.watching.get() {
                "Buffering replay in the background."
            } else if active {
                "Close Media to resume buffering."
            } else {
                "Turn on replay for all apps and the desktop."
            };
            let hint = ui::label(explanation, "kanso-caption ku-muted");
            hint.set_line_wrap(true);
            hint.set_max_width_chars(38);
            hint.set_justify(gtk::Justification::Center);
            hint.set_halign(gtk::Align::Center);
            center.add(&hint);
            if !active {
                let turn = button("Enable replay", "", Action::Secondary, |a| {
                    a.with_sources(Self::enable_replay)
                });
                turn.set_halign(gtk::Align::Center);
                center.add(&turn);
            }
            preview_col.pack_start(&center, true, true, 0);
        }
        split.pack_start(&preview_col, true, true, 0);

        // Right column: borderless left-aligned controls + single Primary CTA
        let controls = ui::column(16);
        controls.set_width_request(288);

        let header = ui::row();
        let head_text = ui::column(4);
        head_text.add(&heading("Instant replay"));
        let source = ui::label("", "kanso-caption ku-muted");
        source.set_ellipsize(gtk::pango::EllipsizeMode::End);
        source.set_max_width_chars(28);
        self.source_label.set(Some(&source));
        self.update_source_label();
        head_text.add(&source);
        header.pack_start(&head_text, true, true, 0);
        let toggle = ui::settings::toggle(active);
        toggle.set_valign(gtk::Align::Center);
        toggle.connect_state_set(|_, on| {
            app(|a| {
                if on {
                    a.with_sources(Self::enable_replay)
                } else {
                    a.send(Request::Disable)
                }
            });
            glib::Propagation::Stop
        });
        header.add(&toggle);
        controls.add(&header);

        let dur_col = ui::column(8);
        dur_col.add(&ui::label("Clip length", "kanso-caption ku-muted"));
        let dur_idx = DURATIONS
            .iter()
            .position(|&d| d == opts.duration)
            .unwrap_or(2);
        let dur_seg = ui::Segmented::new(&["15s", "30s", "60s"], dur_idx).compact();
        dur_col.add(dur_seg.widget());
        controls.add(&dur_col);

        let spacer = gtk::Box::new(Orientation::Vertical, 0);
        controls.pack_start(&spacer, true, true, 0);

        let save = button(
            "Save last 0:00",
            "document-save-symbolic",
            Action::Primary,
            |a| a.send(Request::QuickSave),
        );
        self.replay_save.set(Some(&save));
        self.update_replay_time(available);
        dur_seg.connect_changed(move |idx| {
            app(|a| {
                a.persist(|o| o.duration = DURATIONS[idx]);
                a.update_replay_time(a.replay_seconds.get());
            });
        });
        controls.add(&save);

        split.add(&controls);
        content.pack_start(&split, true, true, 0);
        content.show_all();
    }

    pub(super) fn update_replay_time(&self, available: f64) {
        if let Some(save) = self.replay_save.upgrade() {
            self.replay_seconds.set(available);
            let seconds = available.min(self.options.borrow().duration.into());
            save.set_label(&format!("Save last {}", time(seconds)));
            save.set_sensitive(seconds > 0.);
        }
    }

    fn sources(&self, container: &gtk::Box) {
        let state = self.state.borrow();
        let s = self.sources.borrow();
        let target = self.selection.borrow();
        let locked = state.replay || state.recording.is_some();
        let mut names = vec!["None".into()];
        names.extend(s.streams.iter().map(|(id, name)| format!("{name} · {id}")));
        let stream = dropdown(
            &names.iter().map(String::as_str).collect::<Vec<_>>(),
            s.streams
                .iter()
                .position(|(id, _)| Some(*id) == target.stream)
                .map_or(0, |i| i + 1),
            |a, i| {
                a.source_pinned.set(true);
                a.selection.borrow_mut().stream = i
                    .checked_sub(1)
                    .and_then(|n| a.sources.borrow().streams.get(n).map(|(id, _)| *id));
            },
        );

        stream.set_width(240);
        let stream_selector = stream.clone();
        let mut names = vec!["Select window".into()];
        names.extend(
            s.windows
                .iter()
                .enumerate()
                .map(|(i, w)| format!("{} · {} — {}", i + 1, w.app_id, w.title)),
        );
        let index = s
            .windows
            .iter()
            .position(|w| target.window.as_ref().is_some_and(|v| v.id == w.id))
            .map_or(0, |i| i + 1);
        let windows = choice(
            "Window",
            &names.iter().map(String::as_str).collect::<Vec<_>>(),
            index,
            move |a, i| {
                let s = a.sources.borrow();
                let mut target = a.selection.borrow_mut();
                a.source_pinned.set(i != 0);
                target.window = i.checked_sub(1).and_then(|n| s.windows.get(n)).cloned();
                target.stream = target.window.as_ref().and_then(|w| s.match_stream(w));
                let label = target
                    .stream
                    .and_then(|id| s.streams.iter().find(|v| v.0 == id))
                    .map(|(id, name)| format!("{name} · {id}"))
                    .unwrap_or_else(|| "None".to_string());
                stream_selector.set_label_quiet(&label);
            },
        );
        let mut names = vec!["Select display"];
        names.extend(s.outputs.iter().map(|o| o.name.as_str()));
        let display = choice(
            "Display",
            &names,
            names
                .iter()
                .position(|v| Some(*v) == target.display.as_deref())
                .unwrap_or(0),
            |a, i| {
                a.selection.borrow_mut().display = i
                    .checked_sub(1)
                    .and_then(|n| a.sources.borrow().outputs.get(n).map(|d| d.name.clone()))
            },
        );
        let group = ui::column(12);
        group.add(&section_label("Sources"));
        for row in [
            windows,
            display,
            ui::setting("App audio stream", &stream.button),
        ] {
            row.set_sensitive(!locked);
            group.add(&row);
        }
        if locked {
            group.add(&ui::supporting(
                "Stop recording and replay to switch sources.",
            ));
        }
        container.add(&group);
    }

    fn enable_replay(&self) {
        self.send(Request::Enable {
            automatic: !self.source_pinned.get(),
        });
    }

    fn settings(&self, page: &gtk::Box) {
        let form = ui::column(24);
        let s = self.state.borrow();
        let opts = self.options.borrow();
        let video = ui::column(12);
        video.add(&section_label("Video"));
        let qualities = [
            "720p 30 fps · Performance",
            "1080p 30 fps · Balanced",
            "1080p 60 fps · High quality",
        ];
        video.add(&choice(
            "Replay quality",
            &qualities,
            opts.quality,
            |a, i| a.persist(|o| o.quality = i),
        ));
        video.add(&choice(
            "Recording quality",
            &qualities,
            opts.record_quality,
            |a, i| a.persist(|o| o.record_quality = i),
        ));
        video.add(&choice(
            "GIF quality",
            &[
                "Half size · 10 fps",
                "Original size · 10 fps",
                "Original size · 20 fps",
            ],
            opts.gif_quality,
            |a, i| a.persist(|o| o.gif_quality = i),
        ));
        let devices = ui::Dropdown::new(&[], "Checking devices…");
        devices.set_width(240);
        devices.button.set_sensitive(false);
        video.add(&ui::setting("Encoding device", &devices.button));
        let selected = opts.encoder.clone();
        video.set_sensitive(s.recording.is_none());
        glib::MainContext::default().spawn_local(async move {
            let Ok(list) = gtk::gio::spawn_blocking(encoding::devices).await else {
                return;
            };
            // Leaving settings can destroy the combo while the driver opens.
            if devices.button.model().is_none() || devices.button.parent().is_none() {
                return;
            }
            let names: Vec<_> = list.iter().map(|(_, label)| label.clone()).collect();
            let active = list
                .iter()
                .find(|(id, _)| *id == selected)
                .map_or("Unavailable · using automatic", |(_, label)| {
                    label.as_str()
                });
            devices.set_options(&names, active);
            devices.connect_selected(move |i, _| {
                if let Some((id, _)) = list.get(i) {
                    app(|a| a.persist(|o| o.encoder.clone_from(id)))
                }
            });
            devices.button.set_sensitive(true);
        });
        video.add(&ui::supporting("Automatic prefers the capture GPU. CPU or battery power limits capture to 720p at 30 fps."));
        for profile in &s.profiles {
            video.add(&ui::supporting(profile));
        }
        form.add(&video);
        self.sources(&form);
        let group = ui::column(12);
        group.add(&section_label("Output & defaults"));
        group.add(&choice(
            "After screenshot",
            &["Save & copy", "Clipboard", "Satty"],
            opts.after,
            |a, i| a.persist(|o| o.after = i),
        ));
        group.add(&button(
            "Capture window",
            "camera-photo-symbolic",
            Action::Secondary,
            |a| a.with_sources(|a| a.shoot(1)),
        ));
        let delays = [0, 3, 5, 10];
        group.add(&choice(
            "Screenshot delay",
            &["None", "3 seconds", "5 seconds", "10 seconds"],
            delays.iter().position(|&d| d == opts.delay).unwrap_or(0),
            move |a, i| a.persist(|o| o.delay = delays[i]),
        ));
        group.add(&check(
            "Include pointer on display captures",
            opts.pointer,
            |a, v| a.persist(|o| o.pointer = v),
        ));
        group.add(&check(
            "Close overlay when recording starts",
            opts.close_on_record,
            |a, v| a.persist(|o| o.close_on_record = v),
        ));
        group.add(&check(
            "Silence notifications while recording",
            opts.quiet,
            |a, v| a.persist(|o| o.quiet = v),
        ));
        form.add(&group);
        form.add(&ui::supporting(
            "Reopening Media pauses an ongoing recording. Videos go to Videos/Captures.",
        ));
        page.add(&form);
    }

    fn pick_region(&self, gif: bool) {
        let target = Box::new(self.selection.borrow().clone());
        self.cancel_shot();
        let cancelled = std::sync::Arc::default();
        self.shot.replace(Some(std::sync::Arc::clone(&cancelled)));
        super::performance::suppress(true);
        self.send(Request::Close);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = kanso_media_core::region::Region::pick(gif, &cancelled);
            let _ = tx.send_blocking(super::Event::Region(cancelled, result, target));
        });
    }

    fn shoot(&self, mode: usize) {
        let mut opts = self.options.borrow().clone();
        opts.shot = mode;
        let target = self.selection.borrow().clone();
        self.cancel_shot();
        let cancelled = std::sync::Arc::default();
        self.shot.replace(Some(std::sync::Arc::clone(&cancelled)));
        super::performance::suppress(true);
        self.send(Request::Close);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = export::screenshot(&opts, &target, &cancelled)
                .unwrap_or_else(|e| Some(export::Feedback::message(e.to_string())));
            let _ = tx.send_blocking(super::Event::Screenshot(cancelled, result));
        });
    }

    pub(super) fn open_gallery(&self, ext: &str) {
        let title = if ext == "png" {
            "Screenshots"
        } else {
            "Captures"
        };
        self.begin(title);
        let stack = gtk::Stack::new();
        let (scroll, content) = self.scrolled();
        stack.add_named(&scroll, "grid");
        self.gallery.set(Some(&stack));
        self.body.add(&stack);
        if ext == "mp4" {
            self.videos.set(Some(&content));
        }
        self.gallery(&content, ext);
        self.finish();
    }

    pub(super) fn refresh_videos(&self) {
        if let Some(content) = self.videos.upgrade() {
            // A preview keeps its own navigation list. Do not mark new files
            // as seen until the user actually returns to the grid.
            if self
                .gallery
                .upgrade()
                .is_some_and(|s| s.child_by_name("viewer").is_some())
            {
                self.videos_dirty.set(true);
                return;
            }
            for child in content.children() {
                content.remove(&child);
            }
            self.gallery(&content, "mp4");
            content.show_all();
        }
    }

    fn gallery(&self, content: &gtk::Box, extension: &str) {
        let items = export::recent(extension);
        library::Visit::remember(extension == "png", &items);
        let pending = if extension == "mp4" {
            self.saving.get()
        } else {
            0
        };
        if items.is_empty() && pending == 0 {
            let empty = ui::column(8);
            empty.set_valign(gtk::Align::Center);
            let title = ui::label("No captures yet", "kanso-heading");
            title.set_xalign(0.5);
            empty.add(&title);
            let text = ui::label(
                "Screenshots and recordings will appear here.",
                "kanso-caption ku-muted",
            );
            text.set_xalign(0.5);
            empty.add(&text);
            let go = button("Go to Capture", "", Action::Secondary, |a| {
                a.home();
            });
            go.set_halign(gtk::Align::Center);
            go.set_margin_top(8);
            empty.add(&go);
            content.pack_start(&empty, true, true, 0);
            return;
        }

        let grid = gtk::Grid::new();
        grid.set_column_homogeneous(true);
        grid.set_column_spacing(16);
        grid.set_row_spacing(16);

        for slot in 0..pending {
            let card = ui::styled(ui::column(0), "media-thumb-card");
            let well = ui::styled(ui::column(0), "media-thumb-well");
            well.set_size_request(240, 120);
            let spinner = gtk::Spinner::new();
            spinner.set_size_request(24, 24);
            spinner.set_halign(gtk::Align::Center);
            spinner.set_valign(gtk::Align::Center);
            spinner.start();
            well.pack_start(&spinner, true, true, 0);
            card.add(&well);
            let meta = ui::styled(ui::column(2), "media-thumb-meta");
            meta.add(&ui::label("Saving video…", "kanso-caption"));
            meta.add(&ui::label("Processing", "kanso-caption ku-muted"));
            card.add(&meta);
            grid.attach(&card, (slot % 3) as i32, (slot / 3) as i32, 1, 1);
        }
        let mut badges = Vec::new();
        let mut thumbnails = Vec::new();
        let items = Rc::new(items);
        for (index, path) in items.iter().cloned().enumerate() {
            let png = path.extension().is_some_and(|e| e == "png");
            let card = ui::styled(ui::column(0), "media-thumb-card");

            let well = ui::styled(gtk::Box::new(Orientation::Vertical, 0), "media-thumb-well");
            let open_btn = ui::styled(gtk::Button::new(), "ku-choice ku-pointer media-thumb-open");
            let file = path.file_name().unwrap_or_default().to_string_lossy();
            let metadata = path.metadata().ok();
            let new = metadata
                .as_ref()
                .is_some_and(|m| self.visit.borrow().is_new(m));
            let hint = if new {
                format!("Preview {file} · New")
            } else {
                format!("Preview {file}")
            };
            open_btn.set_tooltip_text(Some(&hint));
            if let Some(accessible) = open_btn.accessible() {
                accessible.set_name(&hint);
            }
            let thumb = ui::icon(if png {
                "image-x-generic-symbolic"
            } else {
                "video-x-generic-symbolic"
            });
            thumb.set_pixel_size(24);
            thumb.set_size_request(240, 120);

            let tile = gtk::Overlay::new();
            tile.add(&thumb);
            if new {
                let badge = ui::label("New", "media-new-badge kanso-body-medium");
                badge.set_halign(gtk::Align::Start);
                badge.set_valign(gtk::Align::Start);
                badge.set_margin(8);
                tile.add_overlay(&badge);
                tile.set_overlay_pass_through(&badge, true);
                badges.push(badge);
            }
            let duration = (!png).then(|| {
                let clock = ui::label("—", "media-play-badge kanso-caption kanso-monospace");
                clock.set_halign(gtk::Align::End);
                clock.set_valign(gtk::Align::End);
                clock.set_margin(8);
                tile.add_overlay(&clock);
                tile.set_overlay_pass_through(&clock, true);
                clock.downgrade()
            });
            thumbnails.push(super::gallery::Thumbnail {
                image: thumb.downgrade(),
                path: path.clone(),
                duration,
            });
            if !png {
                let badge = ui::styled(
                    ui::icon("media-playback-start-symbolic"),
                    "media-play-badge",
                );
                badge.set_halign(gtk::Align::Start);
                badge.set_valign(gtk::Align::End);
                badge.set_margin(8);
                tile.add_overlay(&badge);
                tile.set_overlay_pass_through(&badge, true);
            }
            open_btn.add(&tile);
            let files = items.clone();
            open_btn.connect_clicked(move |_| {
                app(|a| {
                    if let Some(stack) = a.gallery.upgrade() {
                        super::gallery::show(&stack, files.clone(), index, a.viewport_size());
                    }
                });
            });
            well.pack_start(&open_btn, true, true, 0);
            card.add(&well);

            let meta = ui::styled(
                gtk::Box::new(Orientation::Horizontal, 4),
                "media-thumb-meta",
            );
            let text_col = ui::column(2);
            text_col.set_valign(gtk::Align::Center);
            let filename = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let name = ui::label(&filename, "kanso-caption");
            name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            name.set_max_width_chars(16);
            name.set_tooltip_text(Some(&filename));
            text_col.add(&name);
            let size = metadata
                .as_ref()
                .map(|m| human_size(m.len()))
                .unwrap_or_default();
            if let Some(at) = metadata.and_then(|m| m.modified().ok()).filter(|_| !png) {
                let details = ui::label("", "kanso-caption ku-muted");
                details.set_ellipsize(gtk::pango::EllipsizeMode::End);
                details.set_max_width_chars(22);
                details.set_tooltip_text(Some(&library::exact(at)));
                let update = move |label: &gtk::Label| {
                    let age = library::relative(at, std::time::SystemTime::now());
                    label.set_text(&format!("{age} · {size}"));
                };
                update(&details);
                glib::timeout_add_seconds_local(
                    30,
                    glib::clone!(@weak details => @default-return glib::ControlFlow::Break, move || {
                        update(&details);
                        glib::ControlFlow::Continue
                    }),
                );
                text_col.add(&details);
            } else if !size.is_empty() {
                text_col.add(&ui::label(&size, "kanso-caption ku-muted"));
            }
            meta.pack_start(&text_col, true, true, 0);

            if png {
                let file = path.clone();
                meta.add(&compact_icon(
                    "document-edit-symbolic",
                    "Annotate in Satty",
                    move |a| {
                        a.send(Request::Close);
                        if let Err(e) = export::launch("satty", Some("--filename"), &file) {
                            a.message(&e.to_string())
                        }
                    },
                ));
            }
            for button in capture_actions(&path) {
                meta.add(&button);
            }
            card.add(&meta);

            let card = super::gallery::with_menu(&card, &path);
            let slot = index + pending;
            grid.attach(&card, (slot % 3) as i32, (slot / 3) as i32, 1, 1);
        }
        content.add(&grid);
        super::gallery::animate_badges(&grid, badges);
        super::gallery::thumbnails(thumbnails);
    }

    fn review(&self) {
        let page = self.begin_subpage("Review replay");
        self.trimming.set(true);
        let opts = self.options.borrow();
        let timeline = self.state.borrow().frozen.clone();
        let desktop = opts.desktop;
        let max = timeline.available(export::visual(desktop));
        let preview_frame = ui::styled(ui::column(0), "media-surface");
        let picture = gtk::Image::new();
        picture.set_size_request(480, 270);
        preview_frame.add(&picture);
        page.add(&preview_frame);

        let sliders = ui::column(8);
        let mut ranges = vec![];
        for (name, initial) in [
            ("Start", (max - opts.duration as f64).max(0.)),
            ("End", max),
        ] {
            let row = ui::row();
            let scale = ui::range(0., max, 0.05, name);
            scale.set_value(initial);
            let value = ui::label(
                &format!("−{}", time(max - initial)),
                "kanso-caption kanso-monospace",
            );
            value.set_width_chars(7);
            value.set_xalign(1.);
            let title = ui::body(name);
            title.set_width_chars(6);
            row.add(&title);
            row.pack_start(&scale, true, true, 0);
            row.add(&value);
            sliders.add(&row);
            scale.connect_value_changed(move |s| {
                value.set_text(&format!("−{}", time(max - s.value())))
            });
            ranges.push(scale);
        }
        page.add(&sliders);

        let frame = Rc::new(Cell::new(0.));
        let latest = Rc::new(Cell::new(0_u64));
        let selected = frame.clone();
        let data = timeline.clone();
        let still = button(
            "Save frame",
            "camera-photo-symbolic",
            Action::Secondary,
            move |a| {
                let data = data.clone();
                let at = selected.get();
                a.job(move || export::image(&data.still(desktop, at, false)?, 0).map(Some))
            },
        );
        let pair = ranges.clone();
        let save = button(
            "Save clip",
            "document-save-symbolic",
            Action::Primary,
            move |a| {
                let mut clip = Clip::new(&a.options.borrow(), false);
                clip.from = max - pair[0].value();
                clip.to = max - pair[1].value();
                render((a.state.borrow().frozen.clone(), clip), a.tx.clone());
                a.message("Saving clip…")
            },
        );

        for (index, scale) in ranges.iter().enumerate() {
            let frame = frame.clone();
            let latest = latest.clone();
            let image = picture.clone();
            let timeline = timeline.clone();
            let save = save.downgrade();
            let other = ranges[1 - index].downgrade();
            scale.connect_value_changed(move |s| {
                let Some(other) = other.upgrade() else { return };
                let valid = if index == 0 {
                    s.value() < other.value()
                } else {
                    s.value() > other.value()
                };
                if let Some(b) = save.upgrade() {
                    b.set_sensitive(valid)
                }
                let value = max - s.value();
                frame.set(value);
                let generation = latest.get() + 1;
                latest.set(generation);
                let latest = latest.clone();
                let image = image.clone();
                let timeline = timeline.clone();
                glib::timeout_add_local_once(Duration::from_millis(100), move || {
                    if generation == latest.get() {
                        preview(&image, timeline, desktop, value, 480)
                    }
                });
            });
        }
        preview(&picture, timeline, desktop, 0., 480);
        self.finish_subpage(&[still, save]);
    }
}

pub(super) fn preview(image: &gtk::Image, data: Timeline, desktop: bool, at: f64, width: i32) {
    let (tx, rx) = async_channel::bounded(1);
    thread_local! {static SEQ:Cell<u64>=const{Cell::new(0)};}
    let seq = SEQ.with(|s| {
        s.set(s.get() + 1);
        s.get()
    });
    std::thread::spawn(move || {
        let _ = tx.send_blocking(data.still(desktop, at, true));
    });
    let weak = image.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let Ok(result) = rx.recv().await else { return };
        if SEQ.get() != seq {
            return;
        }
        let Some(image) = weak.upgrade() else { return };
        match result {
            Ok(bytes) => {
                let decoder = PixbufLoader::new();
                if decoder.write(&bytes).is_ok() && decoder.close().is_ok() {
                    if let Some(buf) = decoder
                        .pixbuf()
                        .and_then(|p| p.scale_simple(width, width * 9 / 16, InterpType::Bilinear))
                    {
                        image.set_from_pixbuf(Some(&buf));
                    }
                }
            }
            Err(e) => app(|a| a.message(&e.to_string())),
        }
    });
}
