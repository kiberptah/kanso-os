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
    Background, Sound,
};
use kanso_ui::{self as ui, Action};
use std::{cell::Cell, rc::Rc, time::Duration};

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
    d.set_width(225);
    ui::setting(title, &d.button)
}
fn tile(title: &str, symbol: &str, action: fn(&Media)) -> (gtk::Button, gtk::Image, gtk::Label) {
    let tile = ui::action_button(gtk::Button::new(), Action::Secondary);
    let contents = ui::column(16);
    contents.set_valign(gtk::Align::Center);
    let image = ui::icon(symbol);
    image.set_pixel_size(64);
    let label = ui::label(title, "kanso-title-2");
    label.set_xalign(0.5);
    contents.add(&image);
    contents.add(&label);
    tile.add(&contents);
    tile.set_height_request(186);
    tile.connect_clicked(move |_| app(action));
    if let Some(a) = tile.accessible() {
        a.set_name(title);
    }
    (tile, image, label)
}

fn heading(title: &str) -> gtk::Label {
    ui::label(title, "kanso-subtitle")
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
const SOUNDS: [Sound; 3] = [Sound::App, Sound::System, Sound::Silent];

impl Media {
    fn begin(&self, title: &str) {
        self.deferred.take();
        shortcuts::cancel();
        if let Some(parent) = self
            .hint
            .parent()
            .and_then(|p| p.downcast::<gtk::Box>().ok())
        {
            parent.remove(&self.hint)
        }
        self.main_page.set(title.is_empty());
        self.clear();
        self.notice.hide();
        if !title.is_empty() {
            let row = ui::row();
            row.add(&icon("go-previous-symbolic", "Back", Self::home));
            row.pack_start(&heading(title), true, true, 0);
            row.add(&icon("window-close-symbolic", "Close", |a| {
                a.send(Request::Close)
            }));
            self.body.add(&row);
            self.body.add(&separator());
        }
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
            format!("Source closed · Save before closing · {window} and {display}")
        } else if state.replay && state.visible {
            format!("Held  ·  {window} and {display}")
        } else if !state.visible || self.discovering.get() {
            "Finding capture sources…".into()
        } else {
            format!("Window  ·  {window}      Display  ·  {display}")
        };
        label.set_text(&description);
        label.set_tooltip_text(Some(&description));
    }
    pub fn home(&self) {
        self.begin("");
        let nav = ui::Segmented::with_icons(
            &[
                ("camera-photo-symbolic", "Capture"),
                ("media-playlist-repeat-symbolic", "Replay"),
                ("audio-volume-high-symbolic", "Sound"),
                ("utilities-system-monitor-symbolic", "Performance"),
                ("folder-pictures-symbolic", "Captures"),
            ],
            self.category.get(),
        );
        let bar = ui::row();
        bar.pack_start(nav.widget(), true, true, 0);
        bar.add(&icon("emblem-system-symbolic", "Capture settings", |a| {
            a.with_sources(Self::settings)
        }));
        bar.add(&icon("window-close-symbolic", "Close Media", |a| {
            a.send(Request::Close)
        }));
        self.body.add(&bar);
        let content = ui::column(16);
        content.set_margin(12);
        let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
        let display = self.window.display();
        let area = display
            .primary_monitor()
            .or_else(|| display.monitor(0))
            .map(|m| m.geometry());
        let (width, height) = area.map_or((848, 396), |r| {
            (
                (r.width() - 144).clamp(540, 848),
                (r.height() - 244).clamp(220, 396),
            )
        });
        scroll.set_size_request(width, height);
        ui::style_scroll(&scroll);
        scroll.add(&content);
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
        self.hint.set_tooltip_text(None);
        footer.pack_start(&self.hint, true, true, 0);
        footer.add(&button(
            "Shortcuts",
            "input-keyboard-symbolic",
            Action::Quiet,
            |a| {
                a.begin("Keyboard shortcuts");
                a.body.add(&shortcuts::panel());
                a.finish()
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
        let recording = self.state.borrow().recording;
        let top = ui::row();
        top.pack_start(&ui::label("Capture", "kanso-page-title"), true, true, 0);
        let source = ui::label("", "kanso-body-lg ku-muted");
        source.set_ellipsize(gtk::pango::EllipsizeMode::End);
        source.set_max_width_chars(55);
        self.source_label.set(Some(&source));
        self.update_source_label();
        top.add(&source);
        content.add(&top);
        let actions = gtk::Box::new(Orientation::Horizontal, 20);
        actions.set_homogeneous(true);
        let record = ui::column(8);
        let (title, symbol) = if recording.is_some() {
            ("Stop recording", "media-playback-stop-symbolic")
        } else {
            ("Record", "media-record-symbolic")
        };
        let (rec, _, _) = tile(title, symbol, Self::record);
        record.add(&rec);
        if let Some((_, paused)) = recording {
            record.add(&button(
                if paused { "Resume" } else { "Pause" },
                "",
                Action::Quiet,
                |a| a.send(Request::Pause),
            ));
        } else {
            record.add(&button(
                "Recording options",
                "pan-down-symbolic",
                Action::Quiet,
                |a| a.with_sources(Self::record_options),
            ));
        }
        actions.add(&record);
        let shot = ui::column(8);
        let (take, _, _) = tile("Screenshot", "camera-photo-symbolic", |a| {
            a.with_sources(Self::shoot)
        });
        shot.add(&take);
        shot.add(&button(
            "Screenshot options",
            "pan-down-symbolic",
            Action::Quiet,
            |a| a.with_sources(Self::shot_options),
        ));
        actions.add(&shot);
        let mic = ui::column(8);
        let (mute, image, label) =
            tile("Microphone", "microphone-sensitivity-high-symbolic", |a| {
                a.job(|| {
                    kanso_media_core::audio::Change::Microphone.apply()?;
                    Ok(None)
                })
            });
        super::sound::watch_mic(&mute, image, label);
        mic.add(&mute);
        mic.add(&button(
            "Sound settings",
            "audio-volume-high-symbolic",
            Action::Quiet,
            |a| {
                a.category.set(2);
                a.home();
            },
        ));
        actions.add(&mic);
        content.add(&actions);
        let replay = self.state.borrow().replay;
        let row = ui::row();
        row.set_margin_top(4);
        row.pack_start(
            &ui::label(
                if replay {
                    "Instant replay is on"
                } else {
                    "Instant replay is off"
                },
                "kanso-body-lg",
            ),
            true,
            true,
            0,
        );
        row.add(&button(
            if replay {
                "Review replay"
            } else {
                "Set up instant replay"
            },
            "media-playlist-repeat-symbolic",
            Action::Secondary,
            move |a| {
                a.category.set(1);
                if replay {
                    a.home();
                } else {
                    a.with_sources(Self::enable);
                }
            },
        ));
        content.add(&row);
    }

    fn replay(&self, left: &gtk::Box) {
        let s = self.state.borrow();
        let header = ui::row();
        header.pack_start(
            &ui::label("Instant replay", "kanso-page-title"),
            true,
            true,
            0,
        );
        let opts = self.options.borrow().clone();
        let active = s.replay;
        let available = s.frozen.available(export::visual(opts.desktop));
        let label = if available > 0. {
            format!("{} ready", time(available))
        } else if active {
            "Waiting".into()
        } else {
            "Off".into()
        };
        header.add(&ui::label(&label, "kanso-caption ku-muted"));
        let toggle = ui::settings::toggle(active);
        toggle.connect_state_set(|_, on| {
            app(|a| {
                if on {
                    a.with_sources(Self::enable)
                } else {
                    a.send(Request::Disable)
                }
            });
            glib::Propagation::Stop
        });
        header.add(&toggle);
        left.add(&header);
        left.set_spacing(8);
        let selected = self.selection.borrow();
        let target = s.ended.as_ref().unwrap_or(&selected);
        let window = target
            .window
            .as_ref()
            .map_or("No window", |w| w.app_id.as_str());
        let display = target.display.as_deref().unwrap_or("No display");
        let dest = if opts.desktop { display } else { window };
        let source = ui::label("", "kanso-body-lg ku-muted");
        source.set_ellipsize(gtk::pango::EllipsizeMode::End);
        source.set_max_width_chars(62);
        self.source_label.set(Some(&source));
        self.update_source_label();
        left.add(&source);
        if available > 0. {
            let image = gtk::Image::new();
            image.set_size_request(312, 176);
            preview(&image, s.frozen.clone(), opts.desktop, 0., 312);
            let review = ui::action_button(gtk::Button::new(), Action::Quiet);
            review.add(&image);
            review.set_tooltip_text(Some("Trim replay or save a frame"));
            review.connect_clicked(|_| app(Media::review));
            left.pack_start(&review, true, true, 0);
            let info = ui::row();
            let name = ui::body(&format!(
                "{} · {dest}",
                if opts.desktop {
                    "Full desktop"
                } else {
                    "Window only"
                }
            ));
            name.set_max_width_chars(22);
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);
            info.pack_start(&name, true, true, 0);
            info.add(&button(
                "Trim",
                "edit-cut-symbolic",
                Action::Quiet,
                Self::review,
            ));
            left.add(&info);
        } else {
            let center = ui::column(12);
            let image = ui::icon("media-playlist-repeat-symbolic");
            image.set_pixel_size(48);
            center.add(&image);
            center.set_valign(gtk::Align::Center);
            let explanation = if s.ended.is_some() {
                "Capture stopped. Check the other source for remaining footage before closing Media."
            } else if active && target.window.is_none() && !opts.desktop {
                "No window was chosen. Select Include desktop to review the full display."
            } else if active {
                "This source has no frames yet. Close Media to resume buffering."
            } else {
                "Keep the last minute of a window and your display. Choose which one to save after it happens."
            };
            let hint = ui::label(explanation, "kanso-body-lg ku-muted");
            hint.set_line_wrap(true);
            hint.set_max_width_chars(52);
            hint.set_justify(gtk::Justification::Center);
            hint.set_halign(gtk::Align::Center);
            center.add(&hint);
            if !active {
                let turn = button(
                    "Set up instant replay",
                    "media-playlist-repeat-symbolic",
                    Action::Secondary,
                    |a| a.with_sources(Self::enable),
                );
                turn.set_halign(gtk::Align::Center);
                center.add(&turn);
            }
            left.pack_start(&center, true, true, 0);
        }
        let row = ui::row();
        row.add(&check("Include desktop", opts.desktop, |a, v| {
            a.persist(|o| o.desktop = v);
            a.home()
        }));
        let mut audio = match opts.sound {
            Sound::App if active && !s.frozen.has(Track::App) => "No app sound",
            Sound::System if active && !s.frozen.has(Track::System) => "No system sound",
            _ => sound(opts.sound),
        }
        .to_owned();
        if opts.mic && s.frozen.has(Track::Mic) {
            audio.push_str(" + mic")
        }
        let audio = button(&audio, "pan-down-symbolic", Action::Quiet, Self::clip_audio);
        audio.set_halign(gtk::Align::End);
        row.pack_start(&audio, true, true, 0);
        left.add(&row);
        let row = gtk::Box::new(Orientation::Horizontal, 5);
        let seconds = available.min(opts.duration.into());
        let title = if seconds < 0.01 || seconds >= 59.95 {
            "Save last minute".into()
        } else {
            format!("Save last {}", time(seconds))
        };
        let save = button(&title, "document-save-symbolic", Action::Primary, |a| {
            a.send(Request::QuickSave)
        });
        save.set_sensitive(available > 0.);
        row.pack_start(&save, true, true, 0);
        row.add(&icon("pan-down-symbolic", "Replay length", Self::length));
        left.add(&row);
    }
    fn sources(&self) {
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

        stream.set_width(225);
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
        for row in [
            windows,
            display,
            ui::setting("App audio stream", &stream.button),
        ] {
            row.set_sensitive(!locked);
            self.body.add(&row)
        }
        if locked {
            self.body.add(&ui::supporting(
                "Stop recording and replay to switch sources.",
            ));
        }
    }
    fn enable(&self) {
        self.begin("Enable instant replay?");
        self.body.add(&ui::supporting("Buffer the selected display, window, system sound and chosen app audio for up to a minute. Opening Media holds the replay. Locking clears it."));
        self.sources();
        let mic = ui::checkbox("Also buffer my microphone");
        self.body.add(&mic);
        self.body.add(&button(
            "Enable and close",
            "media-record-symbolic",
            Action::Primary,
            move |a| a.send(Request::Enable(mic.is_active())),
        ));
        self.finish()
    }
    fn settings(&self) {
        self.begin("Capture settings");
        self.sources();
        let s = self.state.borrow();
        let opts = self.options.borrow();
        let effect = |label, active, set: fn(&mut Background, bool)| {
            let toggle = ui::settings::toggle(active);
            toggle.connect_active_notify(move |toggle| {
                app(|a| {
                    a.persist(|o| set(&mut o.background, toggle.is_active()));
                    a.set_background(a.options.borrow().background);
                });
            });
            ui::setting(label, &toggle)
        };
        let effects = gtk::Box::new(Orientation::Horizontal, 20);
        effects.add(&effect("Tint", opts.background.tint, |b, on| b.tint = on));
        effects.add(&effect("Blur", opts.background.blur, |b, on| b.blur = on));
        self.body.add(&ui::setting("Overlay background", &effects));
        let quality = choice(
            "Video quality",
            &["720p · 30 fps", "1080p · 30 fps", "1080p · 60 fps"],
            opts.quality,
            |a, i| a.persist(|o| o.quality = i),
        );
        quality.set_sensitive(!s.replay && s.recording.is_none());
        self.body.add(&quality);
        self.body.add(&check(
            "Include pointer on display captures",
            opts.pointer,
            |a, v| a.persist(|o| o.pointer = v),
        ));
        self.body.add(&ui::supporting("Recordings pause while Media is open. The pinned widget hides during desktop capture. Videos go to Videos/Captures."));
        self.body
            .add(&button("Done", "", Action::Primary, Self::home));
        self.finish()
    }
    fn length(&self) {
        self.begin("Replay length");
        let duration = self.options.borrow().duration;
        for seconds in [15, 30, 60] {
            let role = if seconds == duration {
                Action::Primary
            } else {
                Action::Secondary
            };
            self.body.add(&button(
                &format!("Last {seconds} seconds"),
                "",
                role,
                move |a| {
                    a.persist(|o| o.duration = seconds);
                    a.home()
                },
            ));
        }
        self.finish()
    }
    fn audio_choice(&self, record: bool) {
        let opts = self.options.borrow();
        let chosen = if record {
            opts.record_sound
        } else {
            opts.sound
        };
        self.body.add(&choice(
            "Playback",
            &SOUNDS.map(sound),
            SOUNDS.iter().position(|s| *s == chosen).unwrap(),
            move |a, i| {
                a.persist(|o| {
                    if record {
                        o.record_sound = SOUNDS[i]
                    } else {
                        o.sound = SOUNDS[i]
                    }
                })
            },
        ));
        if record {
            self.body.add(&ui::supporting("App audio records only the selected stream. With no stream selected, it stays silent."));
            return;
        }
        let state = self.state.borrow();
        let selected = self.selection.borrow();
        let source = state.ended.as_ref().unwrap_or(&selected);
        let label = if state.frozen.has(Track::App) {
            self.sources
                .borrow()
                .streams
                .iter()
                .find(|(index, _)| Some(*index) == source.stream)
                .map(|(_, name)| format!("App audio · {name}"))
                .unwrap_or_else(|| "App audio captured before the stream closed.".into())
        } else {
            "No app audio captured. App audio will be silent.".into()
        };
        self.body.add(&ui::supporting(&label));
    }
    fn clip_audio(&self) {
        self.begin("Replay audio");
        self.audio_choice(false);
        let has = self.state.borrow().frozen.has(Track::Mic);
        let mic = check(
            "Include microphone",
            has && self.options.borrow().mic,
            |a, v| a.persist(|o| o.mic = v),
        );
        mic.set_sensitive(has);
        self.body.add(&mic);
        if !has {
            self.body.add(&ui::supporting("No microphone audio in this replay. To include your voice in future clips, enable microphone buffering when starting replay."));
        }
        self.body
            .add(&button("Done", "", Action::Primary, Self::home));
        self.finish()
    }
    fn record_options(&self) {
        self.begin("Record video");
        self.sources();
        let opts = self.options.borrow();
        self.body.add(&choice(
            "Capture",
            &["Window only", "Full display"],
            usize::from(opts.record_desktop),
            |a, i| a.persist(|o| o.record_desktop = i == 1),
        ));
        self.audio_choice(true);
        self.body
            .add(&check("Record microphone", opts.record_mic, |a, v| {
                a.persist(|o| o.record_mic = v)
            }));
        self.body.add(&check(
            "Silence notifications while recording",
            opts.quiet,
            |a, v| a.persist(|o| o.quiet = v),
        ));
        self.body.add(&button(
            "Start recording",
            "media-record-symbolic",
            Action::Primary,
            Self::record,
        ));
        self.finish()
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
    fn shot_options(&self) {
        self.begin("Screenshot");
        self.sources();
        let opts = self.options.borrow();
        self.body.add(&choice(
            "Capture",
            &["Display", "Window", "Region", "All displays"],
            opts.shot,
            |a, i| a.persist(|o| o.shot = i),
        ));
        let delays = [0, 3, 5, 10];
        self.body.add(&choice(
            "Delay",
            &["None", "3 seconds", "5 seconds", "10 seconds"],
            delays.iter().position(|&d| d == opts.delay).unwrap_or(0),
            move |a, i| a.persist(|o| o.delay = delays[i]),
        ));
        self.body.add(&choice(
            "After capture",
            &["Save and copy", "Clipboard only", "Open in Satty"],
            opts.after,
            |a, i| a.persist(|o| o.after = i),
        ));
        self.body.add(&check(
            "Include pointer on display captures",
            opts.pointer,
            |a, v| a.persist(|o| o.pointer = v),
        ));
        self.body.add(&button(
            "Take screenshot",
            "camera-photo-symbolic",
            Action::Primary,
            |a| a.with_sources(Self::shoot),
        ));
        self.finish()
    }
    fn gallery(&self, content: &gtk::Box) {
        content.add(&ui::label("Recent captures", "kanso-page-title"));
        let items = export::recent();
        if items.is_empty() {
            let empty = ui::column(16);
            empty.set_valign(gtk::Align::Center);
            let image = ui::icon("folder-pictures-symbolic");
            image.set_pixel_size(64);
            empty.add(&image);
            let text = ui::label(
                "Screenshots and recordings will appear here.",
                "kanso-body-lg ku-muted",
            );
            text.set_xalign(0.5);
            empty.add(&text);
            content.pack_start(&empty, true, true, 0);
            return;
        }
        let list = ui::column(5);
        for path in items {
            let row = gtk::Box::new(Orientation::Horizontal, 4);
            let png = path.extension().is_some_and(|e| e == "png");
            let file = path.clone();
            let open = button(
                &path.file_name().unwrap().to_string_lossy(),
                if png {
                    "image-x-generic-symbolic"
                } else {
                    "video-x-generic-symbolic"
                },
                Action::Quiet,
                move |a| {
                    a.send(Request::Close);
                    if let Err(e) = export::launch("xdg-open", None, &file) {
                        a.message(&e.to_string())
                    }
                },
            );
            row.pack_start(&open, true, true, 0);
            if png {
                let file = path.clone();
                row.add(&icon(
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
            let file = path.clone();
            row.add(&icon("edit-copy-symbolic", "Copy", move |a| {
                let file = file.clone();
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
            row.add(&icon("folder-open-symbolic", "Show in folder", move |a| {
                a.send(Request::Close);
                if let Err(e) = export::launch("thunar", Some("--select"), &path) {
                    a.message(&e.to_string())
                }
            }));
            list.add(&row);
        }
        content.add(&list);
    }
    fn review(&self) {
        self.begin("Review replay");
        let opts = self.options.borrow();
        let timeline = self.state.borrow().frozen.clone();
        let desktop = opts.desktop;
        let max = timeline.available(export::visual(desktop));
        let picture = gtk::Image::new();
        picture.set_size_request(480, 270);
        self.body.add(&picture);
        let mut ranges = vec![];
        for (name, initial) in [
            ("Start", (max - opts.duration as f64).max(0.)),
            ("End", max),
        ] {
            let row = ui::row();
            let scale = ui::range(0., max, 0.05, name);
            scale.set_value(initial);
            let value = ui::label(&time(max - initial), "kanso-caption");
            value.set_width_chars(6);
            let title = ui::body(name);
            title.set_width_chars(6);
            row.add(&title);
            row.pack_start(&scale, true, true, 0);
            row.add(&value);
            self.body.add(&row);
            scale.connect_value_changed(move |s| {
                value.set_text(&format!("−{}", time(max - s.value())))
            });
            ranges.push(scale);
        }
        let frame = Rc::new(Cell::new(0.));
        let latest = Rc::new(Cell::new(0_u64));
        let actions = ui::row();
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
        actions.add(&still);
        actions.pack_start(&save, true, true, 0);
        self.body.add(&actions);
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
        self.finish()
    }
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
