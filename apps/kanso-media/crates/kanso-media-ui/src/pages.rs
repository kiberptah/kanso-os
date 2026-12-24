use super::{app, render, shortcuts, Media, Request};
use gtk::{
    gdk_pixbuf::{InterpType, PixbufLoader},
    glib,
    prelude::*,
    Orientation,
};
use kanso_media_core::{
    capture::{Timeline, Track},
    export::{self, Clip},
    Sound,
};
use kanso_ui::{self as ui, Action};
use std::{cell::Cell, path::PathBuf, rc::Rc, time::Duration};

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

fn time(seconds: f64) -> String {
    let s = seconds.round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn sound(s: Sound) -> &'static str {
    match s {
        Sound::App => "App audio",
        Sound::System => "System audio",
        Sound::Silent => "No playback",
    }
}

fn sound_short(s: Sound) -> &'static str {
    match s {
        Sound::App => "App audio",
        Sound::System => "System audio",
        Sound::Silent => "Silent",
    }
}

fn human_size(path: &PathBuf) -> String {
    let Ok(meta) = std::fs::metadata(path) else {
        return String::new();
    };
    let bytes = meta.len();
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

const SOUNDS: [Sound; 3] = [Sound::App, Sound::System, Sound::Silent];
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

    fn begin(&self, title: &str) {
        self.deferred.take();
        shortcuts::cancel();
        for widget in [
            self.hint.upcast_ref::<gtk::Widget>(),
            self.toast.upcast_ref::<gtk::Widget>(),
        ] {
            if let Some(parent) = widget.parent().and_then(|p| p.downcast::<gtk::Box>().ok()) {
                parent.remove(widget)
            }
        }
        self.main_page.set(title.is_empty());
        self.clear();
        self.notice.hide();
        if !title.is_empty() {
            let row = ui::row();
            row.add(&icon("go-previous-symbolic", "Back", Self::home));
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
        let description = if state.ended.is_some() {
            format!("Source closed · {window} · {display}")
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
        let nav = ui::Segmented::new(
            &["Capture", "Replay", "Sound", "Performance", "Library"],
            self.category.get(),
        );
        let bar = ui::row();
        let title = ui::label("Media", "kanso-page-title");
        title.set_width_request(84);
        bar.add(&title);
        bar.pack_start(nav.widget(), true, true, 0);
        bar.add(&icon("emblem-system-symbolic", "Capture settings", |a| {
            a.with_sources(Self::settings)
        }));
        bar.add(&icon("window-close-symbolic", "Close Media", |a| {
            a.send(Request::Close)
        }));
        self.body.add(&bar);

        let (scroll, content) = self.scrolled();
        self.body.add(&scroll);
        self.section(&content);
        nav.connect_changed(move |index| {
            app(|a| {
                a.category.set(index);
                a.section(&content);
                scroll.vadjustment().set_value(0.);
            })
        });

        self.body.add(&separator());
        let footer = ui::row();
        let left_slot = gtk::Box::new(Orientation::Horizontal, 8);
        left_slot.set_valign(gtk::Align::Center);
        left_slot.add(&self.hint);
        left_slot.add(&self.toast);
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

    fn section(&self, content: &gtk::Box) {
        self.deferred.take();
        for child in content.children() {
            content.remove(&child);
        }
        match self.category.get() {
            0 => self.capture(content),
            1 => self.replay(content),
            2 => content.add(&self.sound),
            3 => content.add(&self.performance),
            _ => self.gallery(content),
        }
        content.show_all();
    }

    fn capture(&self, content: &gtk::Box) {
        let state = self.state.borrow();
        let recording = state.recording;
        let replay = state.replay;
        let available = state
            .frozen
            .available(export::visual(self.options.borrow().desktop));
        drop(state);
        let opts = self.options.borrow().clone();

        // Asymmetric split: left primary capture workflow, right instant replay panel.
        let split = gtk::Box::new(Orientation::Horizontal, 24);

        // Left column: target + primary Record CTA + secondary Screenshot + Microphone utility
        let left = ui::column(16);

        // Target selector line (left-aligned, quiet)
        let target_row = gtk::Box::new(Orientation::Horizontal, 8);
        target_row.set_valign(gtk::Align::Center);
        target_row.add(&ui::label("Target", "kanso-caption ku-muted"));
        let source_btn = ui::styled(gtk::Button::new(), "ku-choice ku-pointer media-source-btn");
        let src_box = gtk::Box::new(Orientation::Horizontal, 8);
        let source = ui::label("", "kanso-body-medium");
        source.set_ellipsize(gtk::pango::EllipsizeMode::End);
        source.set_max_width_chars(36);
        self.source_label.set(Some(&source));
        self.update_source_label();
        let chevron = ui::icon("pan-down-symbolic");
        chevron.set_pixel_size(14);
        src_box.add(&source);
        src_box.add(&chevron);
        source_btn.add(&src_box);
        source_btn.set_tooltip_text(Some("Change capture window, display, or audio stream"));
        source_btn.connect_clicked(|_| app(|a| a.with_sources(Self::settings)));
        target_row.add(&source_btn);
        left.add(&target_row);

        // 1. Screen recording — THE single Primary CTA + inline quick options (no submenu)
        let rec_block = ui::column(8);
        let rec_row = gtk::Box::new(Orientation::Horizontal, 12);
        rec_row.set_valign(gtk::Align::Center);
        let rec_info = ui::column(4);
        rec_info.add(&heading("Screen recording"));
        if let Some((secs, paused)) = recording {
            let status = if paused {
                format!("Paused at {}", time(secs as f64))
            } else {
                format!("Recording · {}", time(secs as f64))
            };
            rec_info.add(&ui::label(
                &status,
                "kanso-caption kanso-monospace media-urgent-text",
            ));
        }
        rec_row.pack_start(&rec_info, true, true, 0);

        let is_rec = recording.is_some();
        if let Some((_, paused)) = recording {
            rec_row.add(&button(
                if paused { "Resume" } else { "Pause" },
                "",
                Action::Secondary,
                |a| a.send(Request::Pause),
            ));
        }
        let (rec_cta, rec_icon, rec_role) = if is_rec {
            ("Stop", "media-playback-stop-symbolic", Action::Destructive)
        } else {
            ("Record", "media-record-symbolic", Action::Primary)
        };
        let rec_btn = button(rec_cta, rec_icon, rec_role, Self::record);
        rec_btn.set_width_request(120);
        rec_row.add(&rec_btn);
        rec_block.add(&rec_row);

        let rec_opts = gtk::Box::new(Orientation::Horizontal, 8);
        rec_opts.set_valign(gtk::Align::Center);
        let rec_target =
            ui::Segmented::new(&["Window", "Display"], usize::from(opts.record_desktop)).compact();
        rec_target.connect_changed(|idx| app(|a| a.persist(|o| o.record_desktop = idx == 1)));
        rec_opts.add(rec_target.widget());

        let rec_audio = dropdown(
            &SOUNDS.map(sound_short),
            SOUNDS
                .iter()
                .position(|s| *s == opts.record_sound)
                .unwrap_or(0),
            |a, i| a.persist(|o| o.record_sound = SOUNDS[i]),
        );
        rec_audio.set_width(132);
        rec_opts.add(&rec_audio.button);

        rec_opts.add(&check("Mic", opts.record_mic, |a, v| {
            a.persist(|o| o.record_mic = v)
        }));
        rec_opts.set_sensitive(!is_rec);
        rec_block.add(&rec_opts);
        left.add(&rec_block);

        left.add(&separator());

        // 2. Screenshot — Secondary action + inline quick options (no submenu)
        let shot_block = ui::column(8);
        let shot_row = gtk::Box::new(Orientation::Horizontal, 12);
        shot_row.set_valign(gtk::Align::Center);
        shot_row.pack_start(&heading("Screenshot"), true, true, 0);
        let shot_btn = button("Capture", "camera-photo-symbolic", Action::Secondary, |a| {
            a.with_sources(Self::shoot)
        });
        shot_btn.set_width_request(120);
        shot_row.add(&shot_btn);
        shot_block.add(&shot_row);

        let shot_opts = gtk::Box::new(Orientation::Horizontal, 8);
        shot_opts.set_valign(gtk::Align::Center);
        let shot_mode =
            ui::Segmented::new(&["Display", "Window", "Region"], opts.shot.min(2)).compact();
        shot_mode.connect_changed(|idx| app(|a| a.persist(|o| o.shot = idx)));
        shot_opts.add(shot_mode.widget());

        let shot_after = dropdown(
            &["Save & copy", "Clipboard", "Satty"],
            opts.after,
            |a, i| a.persist(|o| o.after = i),
        );
        shot_after.set_width(132);
        shot_opts.add(&shot_after.button);
        shot_block.add(&shot_opts);
        left.add(&shot_block);

        left.add(&separator());

        // 3. Microphone — Utility toggle row
        let mic_row = gtk::Box::new(Orientation::Horizontal, 12);
        mic_row.set_valign(gtk::Align::Center);
        let mic_info = ui::column(4);
        mic_info.add(&heading("Microphone"));
        let mic_status = ui::label("Checking…", "kanso-caption ku-muted");
        mic_info.add(&mic_status);
        mic_row.pack_start(&mic_info, true, true, 0);
        mic_row.add(&button("Sound", "", Action::Quiet, |a| {
            a.category.set(2);
            a.home();
        }));
        let mic_btn = ui::button("Mute", Action::Secondary);
        let mic_icon = ui::icon("microphone-sensitivity-high-symbolic");
        mic_btn.set_image(Some(&mic_icon));
        mic_btn.set_always_show_image(true);
        mic_btn.set_width_request(120);
        mic_btn.connect_clicked(|_| {
            app(|a| {
                a.job(|| {
                    kanso_media_core::audio::Change::Microphone.apply()?;
                    Ok(None)
                })
            })
        });
        super::sound::watch_mic(&mic_btn, mic_icon, mic_status);
        mic_row.add(&mic_btn);
        left.add(&mic_row);

        split.pack_start(&left, true, true, 0);

        // Right column: Instant replay status & 1-click enable (no submenu)
        let right = ui::styled(ui::column(12), "media-surface");
        right.set_width_request(288);
        let rep_head = ui::row();
        rep_head.pack_start(&heading("Instant replay"), true, true, 0);
        let rep_state = if available > 0. {
            format!("{} ready", time(available))
        } else if replay {
            "Armed".into()
        } else {
            "Off".into()
        };
        rep_head.add(&ui::label(
            &rep_state,
            "kanso-caption kanso-monospace ku-muted",
        ));
        right.add(&rep_head);

        let rep_desc = ui::label(
            if replay {
                "Buffering pauses while Media is open. Save the last minute or trim a clip on the Replay tab."
            } else {
                "Buffer the last 60 seconds of the selected window and display, then save after it happens."
            },
            "kanso-caption ku-muted",
        );
        rep_desc.set_line_wrap(true);
        rep_desc.set_max_width_chars(34);
        right.add(&rep_desc);

        let spacer = gtk::Box::new(Orientation::Vertical, 0);
        right.pack_start(&spacer, true, true, 0);

        let rep_actions = ui::column(8);
        if replay {
            if available > 0. {
                rep_actions.add(&button(
                    "Save clip",
                    "document-save-symbolic",
                    Action::Secondary,
                    |a| a.send(Request::QuickSave),
                ));
            }
            rep_actions.add(&button(
                "Open replay",
                "",
                if available > 0. {
                    Action::Quiet
                } else {
                    Action::Secondary
                },
                |a| {
                    a.category.set(1);
                    a.home();
                },
            ));
        } else {
            let rep_mic = check("Buffer microphone", opts.mic, |a, v| {
                a.persist(|o| o.mic = v)
            });
            rep_actions.add(&rep_mic);
            rep_actions.add(&button(
                "Enable replay",
                "media-playlist-repeat-symbolic",
                Action::Secondary,
                move |a| a.with_sources(Self::enable_replay),
            ));
        }
        right.add(&rep_actions);

        split.add(&right);
        content.pack_start(&split, true, true, 0);
    }

    fn replay(&self, content: &gtk::Box) {
        let s = self.state.borrow();
        let opts = self.options.borrow().clone();
        let active = s.replay;
        let available = s.frozen.available(export::visual(opts.desktop));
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
        if available > 0. {
            let image = gtk::Image::new();
            image.set_size_request(432, 243);
            preview(&image, s.frozen.clone(), opts.desktop, 0., 432);
            let review = ui::action_button(gtk::Button::new(), Action::Quiet);
            review.style_context().add_class("media-preview-btn");
            review.add(&image);
            review.set_tooltip_text(Some("Trim replay or save a frame"));
            review.connect_clicked(|_| app(Media::review));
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
            let trim = button("Trim", "edit-cut-symbolic", Action::Quiet, Self::review);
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
                "Instant replay is off"
            };
            let title = ui::label(title_text, "kanso-heading");
            title.set_xalign(0.5);
            center.add(&title);
            let explanation = if s.ended.is_some() {
                "Check the other source for remaining footage before closing Media."
            } else if active && target.window.is_none() && !opts.desktop {
                "No window selected. Enable Include desktop to review the display."
            } else if active {
                "Close Media to resume buffering."
            } else {
                "Keep the last minute of a window and your display, then save after it happens."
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

        let audio_col = ui::column(8);
        audio_col.add(&ui::label("Audio track", "kanso-caption ku-muted"));
        let audio_dd = dropdown(
            &SOUNDS.map(sound),
            SOUNDS.iter().position(|x| *x == opts.sound).unwrap_or(0),
            |a, i| a.persist(|o| o.sound = SOUNDS[i]),
        );
        audio_dd.button.set_halign(gtk::Align::Fill);
        audio_col.add(&audio_dd.button);
        controls.add(&audio_col);

        let checks = ui::column(8);
        checks.add(&check("Include desktop", opts.desktop, |a, v| {
            a.persist(|o| o.desktop = v);
            a.home()
        }));
        let has_mic = s.frozen.has(Track::Mic);
        let mic_check = check("Include microphone", has_mic && opts.mic, |a, v| {
            a.persist(|o| o.mic = v)
        });
        mic_check.set_sensitive(has_mic);
        if !has_mic {
            mic_check.set_tooltip_text(Some(
                "Enable microphone buffering when setting up replay to include voice.",
            ));
        }
        checks.add(&mic_check);
        controls.add(&checks);

        let spacer = gtk::Box::new(Orientation::Vertical, 0);
        controls.pack_start(&spacer, true, true, 0);

        let save_label = |dur: u32| {
            let seconds = available.min(dur.into());
            if seconds < 0.01 || seconds >= 59.95 {
                "Save last minute".into()
            } else {
                format!("Save last {}", time(seconds))
            }
        };
        let save = button(
            &save_label(opts.duration),
            "document-save-symbolic",
            Action::Primary,
            |a| a.send(Request::QuickSave),
        );
        save.set_sensitive(available > 0.);
        let save_weak = save.downgrade();
        dur_seg.connect_changed(move |idx| {
            let secs = DURATIONS[idx];
            app(|a| a.persist(|o| o.duration = secs));
            if let Some(btn) = save_weak.upgrade() {
                let seconds = available.min(secs.into());
                let text = if seconds < 0.01 || seconds >= 59.95 {
                    "Save last minute".into()
                } else {
                    format!("Save last {}", time(seconds))
                };
                btn.set_label(&text);
            }
        });
        controls.add(&save);

        split.add(&controls);
        content.pack_start(&split, true, true, 0);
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
        let mic = self.options.borrow().mic;
        self.send(Request::Enable(mic));
    }

    fn settings(&self) {
        let page = self.begin_subpage("Capture settings");
        let form = form_column();
        self.sources(&form);
        let s = self.state.borrow();
        let opts = self.options.borrow();
        let group = ui::column(12);
        group.add(&section_label("Output & defaults"));
        let quality = choice(
            "Video quality",
            &["720p · 30 fps", "1080p · 30 fps", "1080p · 60 fps"],
            opts.quality,
            |a, i| a.persist(|o| o.quality = i),
        );
        quality.set_sensitive(!s.replay && s.recording.is_none());
        group.add(&quality);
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
            "Silence notifications while recording",
            opts.quiet,
            |a, v| a.persist(|o| o.quiet = v),
        ));
        form.add(&group);
        form.add(&ui::supporting("Recordings pause while Media is open. The pinned widget hides during desktop capture. Videos go to Videos/Captures."));
        page.add(&form);
        self.finish_subpage(&[button("Done", "", Action::Primary, Self::home)]);
    }

    fn shoot(&self) {
        let opts = self.options.borrow().clone();
        let target = self.selection.borrow().clone();
        self.cancel_shot();
        let cancelled = std::sync::Arc::default();
        self.shot.replace(Some(std::sync::Arc::clone(&cancelled)));
        super::performance::suppress(true);
        self.send(Request::Close);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = export::screenshot(&opts, &target, &cancelled)
                .unwrap_or_else(|e| Some(e.to_string()));
            let _ = tx.send_blocking(super::Event::Screenshot(cancelled, result));
        });
    }

    fn gallery(&self, content: &gtk::Box) {
        let items = export::recent();
        if items.is_empty() {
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
                a.category.set(0);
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

        for (index, path) in items.into_iter().enumerate() {
            let png = path.extension().is_some_and(|e| e == "png");
            let card = ui::styled(ui::column(0), "media-thumb-card");

            let well = ui::styled(gtk::Box::new(Orientation::Vertical, 0), "media-thumb-well");
            let open_btn = ui::styled(gtk::Button::new(), "ku-choice ku-pointer media-thumb-open");
            open_btn.set_tooltip_text(Some("Open capture"));
            if png {
                let thumb = ui::icon("image-x-generic-symbolic");
                thumb.set_pixel_size(24);
                thumb.set_size_request(240, 120);
                open_btn.add(&thumb);
                load_thumbnail(&thumb, path.clone(), 240, 120);
            } else {
                let play_icon = ui::icon("media-playback-start-symbolic");
                play_icon.set_pixel_size(28);
                play_icon.set_size_request(240, 120);
                open_btn.add(&play_icon);
            }
            let open_file = path.clone();
            open_btn.connect_clicked(move |_| {
                let file = open_file.clone();
                app(|a| {
                    a.send(Request::Close);
                    if let Err(e) = export::launch("xdg-open", None, &file) {
                        a.message(&e.to_string())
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
            let size = human_size(&path);
            if !size.is_empty() {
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
            let copy_file = path.clone();
            meta.add(&compact_icon("edit-copy-symbolic", "Copy", move |a| {
                let file = copy_file.clone();
                a.job(move || {
                    if png {
                        export::clipboard("image/png", &std::fs::read(file)?)?
                    } else {
                        let uri = gtk::gio::File::for_path(file).uri();
                        export::clipboard("text/uri-list", format!("{uri}\r\n").as_bytes())?
                    }
                    Ok(Some("Copied capture".into()))
                })
            }));
            meta.add(&compact_icon(
                "folder-open-symbolic",
                "Show in folder",
                move |a| {
                    a.send(Request::Close);
                    if let Err(e) = export::launch("thunar", Some("--select"), &path) {
                        a.message(&e.to_string())
                    }
                },
            ));
            card.add(&meta);

            grid.attach(&card, (index % 3) as i32, (index / 3) as i32, 1, 1);
        }
        content.add(&grid);
    }

    fn review(&self) {
        let page = self.begin_subpage("Review replay");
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

fn load_thumbnail(image: &gtk::Image, path: PathBuf, width: i32, height: i32) {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send_blocking(std::fs::read(path));
    });
    let weak = image.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let Ok(Ok(bytes)) = rx.recv().await else {
            return;
        };
        let Some(image) = weak.upgrade() else { return };
        let decoder = PixbufLoader::new();
        if decoder.write(&bytes).is_ok() && decoder.close().is_ok() {
            if let Some(src) = decoder.pixbuf() {
                let sw = src.width().max(1) as f64;
                let sh = src.height().max(1) as f64;
                let scale = (width as f64 / sw).min(height as f64 / sh);
                let dw = (sw * scale).round().max(1.0) as i32;
                let dh = (sh * scale).round().max(1.0) as i32;
                if let Some(buf) = src.scale_simple(dw, dh, InterpType::Bilinear) {
                    image.set_from_pixbuf(Some(&buf));
                }
            }
        }
    });
}

fn preview(image: &gtk::Image, data: Timeline, desktop: bool, at: f64, width: i32) {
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
