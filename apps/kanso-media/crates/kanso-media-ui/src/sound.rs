//! The media panel consumes the same device snapshot as the taskbar. Reads,
//! level changes and MPRIS queries stay off the GTK event path.
use gtk::{gio, glib, prelude::*};
use kanso_media_core::audio::{Change, Sound, Target};
use kanso_ui::{self as ui, Action, Dropdown};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::Rc,
    time::{Duration, Instant},
};

const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PATH: &str = "/org/mpris/MediaPlayer2";
const DBUS: &str = "org.freedesktop.DBus";
const NO_START: gio::DBusCallFlags = gio::DBusCallFlags::NO_AUTO_START;

#[derive(Default)]
struct Track {
    destination: String,
    title: String,
    artist: String,
    playing: bool,
}

async fn playing() -> Option<Track> {
    type Props = HashMap<String, glib::Variant>;
    let bus = gio::bus_get_future(gio::BusType::Session).await.ok()?;
    let (names,) = bus
        .call_future(
            Some(DBUS),
            "/org/freedesktop/DBus",
            DBUS,
            "ListNames",
            None,
            None,
            NO_START,
            500,
        )
        .await
        .ok()?
        .get::<(Vec<String>,)>()?;
    let mut paused = None;
    for name in names
        .into_iter()
        .filter(|n| n.starts_with("org.mpris.MediaPlayer2."))
    {
        let Ok(reply) = bus
            .call_future(
                Some(&name),
                PATH,
                "org.freedesktop.DBus.Properties",
                "GetAll",
                Some(&(PLAYER,).to_variant()),
                None,
                NO_START,
                350,
            )
            .await
        else {
            continue;
        };
        let Some((props,)) = reply.get::<(Props,)>() else {
            continue;
        };
        let status = props.get("PlaybackStatus").and_then(glib::Variant::str);
        let metadata = props
            .get("Metadata")
            .and_then(glib::Variant::get::<Props>)
            .unwrap_or_default();
        let artist = metadata
            .get("xesam:artist")
            .and_then(glib::Variant::get::<Vec<String>>)
            .unwrap_or_default()
            .join(", ");
        let title = metadata
            .get("xesam:title")
            .and_then(glib::Variant::str)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| name.trim_start_matches("org.mpris.MediaPlayer2."));
        let track = Track {
            playing: status == Some("Playing"),
            title: title.to_owned(),
            artist,
            destination: name,
        };
        if track.playing {
            return Some(track);
        }
        if paused.is_none() || status == Some("Paused") {
            paused = Some(track);
        }
    }
    paused
}

fn describe(button: &gtk::Button, text: &str) {
    button.set_tooltip_text(Some(text));
    if let Some(a) = button.accessible() {
        a.set_name(text);
    }
}

fn clipped(style: &str, max_chars: i32) -> gtk::Label {
    let label = ui::label("", style);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(max_chars);
    label.set_single_line_mode(true);
    label
}

fn dropdown(description: &str) -> Dropdown {
    let d = Dropdown::new(&[], "");
    d.button.set_halign(gtk::Align::Fill);
    d.button.set_sensitive(false);
    if let Some(a) = d.button.accessible() {
        a.set_name(description);
    }
    d
}

struct Player {
    title: gtk::Label,
    artist: gtk::Label,
    play: gtk::Button,
    symbol: gtk::Image,
    controls: gtk::Box,
    destination: RefCell<String>,
    pending: Cell<bool>,
}

impl Player {
    fn attach(panel: &gtk::Box) -> Rc<Self> {
        let group = ui::column(8);
        group.add(&ui::label("Now playing", "kanso-heading"));
        let title = clipped("kanso-body-medium", 32);
        let artist = clipped("kanso-caption ku-muted", 32);
        let text = ui::column(4);
        text.add(&title);
        text.add(&artist);
        let controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        controls.set_halign(gtk::Align::Start);
        let prev = ui::icon_button("media-skip-backward-symbolic", "Previous track");
        let (play, symbol) = ui::icon_button_with_image("media-playback-start-symbolic", "Play");
        let next = ui::icon_button("media-skip-forward-symbolic", "Next track");
        controls.add(&prev);
        controls.add(&play);
        controls.add(&next);
        group.add(&text);
        group.add(&controls);
        panel.add(&group);
        let player = Rc::new(Self {
            title,
            artist,
            play: play.clone(),
            symbol,
            controls,
            destination: RefCell::default(),
            pending: Cell::default(),
        });
        player.update(None);
        for (button, method) in [(prev, "Previous"), (play, "PlayPause"), (next, "Next")] {
            let p = Rc::downgrade(&player);
            button.connect_clicked(move |_| {
                let Some(p) = p.upgrade() else { return };
                let destination = p.destination.borrow().clone();
                glib::MainContext::default().spawn_local(async move {
                    if let Ok(bus) = gio::bus_get_future(gio::BusType::Session).await {
                        if bus
                            .call_future(
                                Some(&destination),
                                PATH,
                                PLAYER,
                                method,
                                None,
                                None,
                                NO_START,
                                800,
                            )
                            .await
                            .is_err()
                        {
                            p.artist.set_text("Control unavailable");
                            return;
                        }
                        p.refresh();
                    }
                });
            });
        }
        player
    }

    fn update(&self, track: Option<Track>) {
        let track = track.unwrap_or_else(|| Track {
            title: "Nothing playing".into(),
            ..Default::default()
        });
        let enabled = !track.destination.is_empty();
        self.title.set_text(&track.title);
        self.title.set_tooltip_text(enabled.then_some(&track.title));
        self.artist.set_text(&track.artist);
        self.controls.set_sensitive(enabled);
        self.symbol.set_from_icon_name(
            Some(if track.playing {
                "media-playback-pause-symbolic"
            } else {
                "media-playback-start-symbolic"
            }),
            gtk::IconSize::Button,
        );
        describe(&self.play, if track.playing { "Pause" } else { "Play" });
        self.destination.replace(track.destination);
    }

    fn refresh(self: &Rc<Self>) {
        if self.pending.replace(true) {
            return;
        }
        let p = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let track = playing().await;
            p.pending.set(false);
            if p.controls.is_mapped() {
                p.update(track)
            }
        });
    }
}

struct StreamRow {
    id: u32,
    label: gtk::Label,
    scale: gtk::Scale,
    mute: gtk::Button,
    speaker: gtk::Image,
    percent: gtk::Label,
}

struct Volume {
    streams: Option<gtk::Box>,
    rows: RefCell<Vec<StreamRow>>,
    output: Dropdown,
    app: Dropdown,
    microphone: gtk::Button,
    mic_icon: gtk::Image,
    mic_detail: gtk::Label,
    mute: gtk::Button,
    speaker: gtk::Image,
    scale: gtk::Scale,
    percent: gtk::Label,
    error: gtk::Label,
    mixer: ui::Toggle,
    snapshot: RefCell<Sound>,
    updating: Cell<bool>,
    busy: Cell<bool>,
    changes: RefCell<VecDeque<Change>>,
    last_level: Cell<Option<Instant>>,
}

fn unique_labels(items: &[(u32, &str)]) -> Vec<String> {
    items
        .iter()
        .map(|(id, name)| {
            if items.iter().any(|(i, n)| i != id && n == name) {
                format!("{name} · {id}")
            } else {
                name.to_string()
            }
        })
        .collect()
}

impl Volume {
    fn target(&self) -> Option<(Target, u32, bool)> {
        let snap = self.snapshot.borrow();
        if !snap.connected {
            return None;
        }
        if self.mixer.is_active() {
            let app = snap.apps.get(self.app.button.active()? as usize)?;
            Some((Target::App(app.index), app.volume_percent, app.muted))
        } else {
            let m = &snap.master;
            Some((Target::Output(m.sink_index?), m.volume_percent, m.muted))
        }
    }

    fn sync_level(&self) {
        self.updating.set(true);
        let level = self.target();
        let (value, muted) = level.map(|(_, v, m)| (v, m)).unwrap_or((0, false));
        let max = if !self.mixer.is_active() && self.snapshot.borrow().boost {
            150.
        } else {
            100.
        };
        self.scale.set_range(0., max);
        self.scale.set_value(f64::from(value));
        self.scale.set_sensitive(level.is_some());
        self.percent.set_text(&format!("{value}%"));
        self.mute.set_sensitive(level.is_some());
        self.speaker.set_from_icon_name(
            Some(if muted || value == 0 {
                "audio-volume-muted-symbolic"
            } else {
                "audio-volume-high-symbolic"
            }),
            gtk::IconSize::Button,
        );
        let action = if muted { "Unmute" } else { "Mute" };
        let target = if self.mixer.is_active() {
            "application"
        } else {
            "output"
        };
        describe(&self.mute, &format!("{action} {target}"));
        if let Some(a) = self.scale.accessible() {
            a.set_name(&format!("Volume for {target}"))
        }
        if muted {
            self.scale.style_context().add_class("ku-muted")
        } else {
            self.scale.style_context().remove_class("ku-muted")
        }
        self.updating.set(false);
    }

    fn sync_streams(self: &Rc<Self>, snap: &Sound, names: &[String]) {
        let Some(list) = &self.streams else { return };
        let mut rows = self.rows.borrow_mut();
        if rows
            .iter()
            .map(|r| r.id)
            .ne(snap.apps.iter().map(|a| a.index))
            || rows.is_empty()
        {
            for child in list.children() {
                list.remove(&child);
            }
            rows.clear();
            if snap.apps.is_empty() {
                list.add(&ui::supporting(if snap.connected {
                    "No applications playing"
                } else {
                    "Sound unavailable"
                }));
            }
            for stream in &snap.apps {
                let id = stream.index;
                let label = clipped("kanso-body-medium", 24);
                let line = ui::row();
                let (mute, speaker) =
                    ui::icon_button_with_image("audio-volume-high-symbolic", "Mute");
                let scale = ui::slider(0., &stream.name);
                stream_wheel(&scale);
                let percent = ui::label("", "kanso-caption kanso-monospace");
                percent.set_width_chars(5);
                percent.set_xalign(1.);
                line.add(&mute);
                line.pack_start(&scale, true, true, 0);
                line.add(&percent);
                let group = ui::column(2);
                group.add(&label);
                group.add(&line);
                list.add(&group);
                let weak = Rc::downgrade(self);
                mute.connect_clicked(move |_| {
                    if let Some(v) = weak.upgrade() {
                        v.send(Change::Mute(Target::App(id)))
                    }
                });
                let weak = Rc::downgrade(self);
                let readout = percent.clone();
                scale.connect_value_changed(move |s| {
                    if let Some(v) = weak.upgrade() {
                        if !v.updating.get() {
                            let value = s.value().round() as u32;
                            readout.set_text(&format!("{value}%"));
                            v.send(Change::Level(Target::App(id), value));
                        }
                    }
                });
                rows.push(StreamRow {
                    id,
                    label,
                    scale,
                    mute,
                    speaker,
                    percent,
                });
            }
            list.show_all();
        }
        self.updating.set(true);
        for ((row, stream), name) in rows.iter().zip(&snap.apps).zip(names) {
            row.label.set_text(name);
            row.label.set_tooltip_text(Some(name));
            if row.scale.has_grab() {
                continue;
            }
            row.scale.set_value(stream.volume_percent.into());
            row.percent.set_text(&format!("{}%", stream.volume_percent));
            let action = if stream.muted { "Unmute" } else { "Mute" };
            describe(&row.mute, &format!("{action} {name}"));
            row.speaker.set_from_icon_name(
                Some(if stream.muted || stream.volume_percent == 0 {
                    "audio-volume-muted-symbolic"
                } else {
                    "audio-volume-high-symbolic"
                }),
                gtk::IconSize::Button,
            );
            if stream.muted {
                row.scale.style_context().add_class("ku-muted")
            } else {
                row.scale.style_context().remove_class("ku-muted")
            }
        }
        self.updating.set(false);
    }

    fn update(self: &Rc<Self>, snap: Sound) {
        let selected_app = self.app.button.active().and_then(|idx| {
            self.snapshot
                .borrow()
                .apps
                .get(idx as usize)
                .map(|app| app.index)
        });
        let outputs = unique_labels(
            &snap
                .outputs
                .iter()
                .map(|o| (o.index, o.description.as_str()))
                .collect::<Vec<_>>(),
        );
        let current = snap
            .outputs
            .iter()
            .position(|o| Some(o.index) == snap.master.sink_index)
            .and_then(|i| outputs.get(i))
            .map(String::as_str)
            .unwrap_or(if snap.connected {
                "Select output"
            } else {
                "Sound unavailable"
            });
        self.output.set_options(&outputs, current);
        self.output.button.set_tooltip_text(Some(current));
        self.output
            .button
            .set_sensitive(snap.connected && !outputs.is_empty());
        let apps = unique_labels(
            &snap
                .apps
                .iter()
                .map(|a| (a.index, a.name.as_str()))
                .collect::<Vec<_>>(),
        );
        self.sync_streams(&snap, &apps);
        let selected = snap
            .apps
            .iter()
            .position(|a| Some(a.index) == selected_app)
            .unwrap_or(0);
        let current = apps
            .get(selected)
            .map(String::as_str)
            .unwrap_or("No applications playing");
        self.app.set_options(&apps, current);
        self.app.button.set_tooltip_text(Some(current));
        self.app
            .button
            .set_sensitive(snap.connected && !apps.is_empty());
        let mic = &snap.default_mic;
        self.microphone
            .set_sensitive(snap.connected && mic.available);
        self.microphone
            .set_label(if mic.muted { "Unmute" } else { "Mute" });
        self.mic_icon.set_from_icon_name(
            Some(if mic.muted {
                "microphone-sensitivity-muted-symbolic"
            } else {
                "microphone-sensitivity-high-symbolic"
            }),
            gtk::IconSize::Button,
        );
        self.mic_icon.set_pixel_size(18);
        self.mic_detail.set_text(if !mic.available {
            "No microphone available"
        } else if mic.muted {
            "Muted"
        } else {
            mic.description.as_str()
        });
        self.mic_detail.set_tooltip_text(if mic.available {
            Some(mic.description.as_str())
        } else {
            None
        });
        ui::set_action(
            &self.microphone,
            if mic.muted {
                Action::Destructive
            } else {
                Action::Secondary
            },
        );
        describe(
            &self.microphone,
            &if mic.available {
                format!(
                    "{} microphone · {}",
                    self.microphone.label().unwrap_or_default(),
                    mic.description
                )
            } else {
                "No microphone available".to_string()
            },
        );
        self.snapshot.replace(snap);
        self.sync_level();
    }

    fn send(self: &Rc<Self>, action: Change) {
        // Keep only the newest pending position for a dragged slider. Mutes
        // and output changes stay ordered relative to level writes.
        let mut queue = self.changes.borrow_mut();
        if let (Some(Change::Level(previous, _)), Change::Level(next, _)) = (queue.back(), action) {
            if *previous == next {
                queue.pop_back();
            }
        }
        queue.push_back(action);
        drop(queue);
        self.refresh();
    }

    fn refresh(self: &Rc<Self>) {
        if self.busy.replace(true) {
            return;
        }
        let v = self.clone();
        glib::MainContext::default().spawn_local(async move {
            loop {
                let next = v.changes.borrow_mut().pop_front();
                if let Some(change) = next {
                    if let Ok(result) = gio::spawn_blocking(move || change.apply()).await {
                        if matches!(change, Change::Level(..)) && result.is_ok() {
                            v.last_level.set(Some(Instant::now()));
                        }
                        v.error.set_visible(result.is_err());
                        if let Err(e) = result {
                            v.error.set_text("Could not change sound");
                            v.error.set_tooltip_text(Some(&e.to_string()));
                        }
                    }
                    continue;
                }
                // Avoid reading a stale daemon echo while the thumb is held.
                if !v.scale.is_mapped()
                    || v.scale.has_grab()
                    || v.last_level
                        .get()
                        .is_some_and(|t| t.elapsed() < Duration::from_millis(300))
                {
                    break;
                }
                let snap = gio::spawn_blocking(Sound::read)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or_default();
                if v.changes.borrow().is_empty() {
                    if v.scale.is_mapped() && !v.scale.has_grab() {
                        v.update(snap)
                    }
                    break;
                }
            }
            v.busy.set(false);
        });
    }
}

pub fn panel(quick: bool) -> gtk::Box {
    let split = gtk::Box::new(gtk::Orientation::Horizontal, 24);

    // Left column: Output & Mixer (borderless, left-aligned)
    let left = ui::column(16);
    let title = ui::row();
    let mixer = ui::Toggle::new("Mixer", false).compact();
    title.pack_start(&ui::label("Audio output", "kanso-heading"), true, true, 0);
    title.add(mixer.widget());
    left.add(&title);
    let devices = gtk::Stack::new();
    let output = dropdown("Output device");
    let app = dropdown("Application volume");
    devices.add_named(&output.button, "output");
    devices.add_named(&app.button, "app");
    left.add(&devices);
    let level = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let (mute, speaker) = ui::icon_button_with_image("audio-volume-high-symbolic", "Mute output");
    let scale = ui::slider(0., "Output volume");
    let percent = ui::label("0%", "kanso-body-medium kanso-monospace");
    percent.set_width_chars(5);
    percent.set_xalign(1.);
    level.add(&mute);
    level.pack_start(&scale, true, true, 0);
    level.add(&percent);
    left.add(&level);
    let error = ui::label("", "ku-error kanso-caption");
    error.set_no_show_all(true);
    left.add(&error);
    split.pack_start(&left, true, true, 0);

    split.add(&gtk::Separator::new(gtk::Orientation::Vertical));

    // Right column: Microphone + Now playing (borderless, separated by a single divider)
    let right = ui::column(24);
    right.set_width_request(320);
    let mic_row = ui::row();
    let mic_text = ui::column(4);
    mic_text.set_valign(gtk::Align::Center);
    mic_text.add(&ui::label("Microphone", "kanso-heading"));
    let mic_detail = clipped("kanso-caption ku-muted", 24);
    mic_text.add(&mic_detail);
    mic_row.pack_start(&mic_text, true, true, 0);
    let microphone = ui::button("Mute", Action::Secondary);
    let mic_icon = ui::icon("microphone-sensitivity-high-symbolic");
    microphone.set_image(Some(&mic_icon));
    microphone.set_always_show_image(true);
    microphone.set_valign(gtk::Align::Center);
    mic_row.add(&microphone);
    right.add(&mic_row);
    right.add(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let player = Player::attach(&right);
    split.add(&right);

    let panel = ui::column(0);
    panel.pack_start(&split, true, true, 0);

    let streams = if quick {
        panel.remove(&split);
        left.remove(&devices);
        left.remove(&level);
        left.remove(&error);
        panel.set_spacing(8);
        panel.set_width_request(268);
        let header = ui::row();
        header.pack_start(&ui::label("Applications", "kanso-subtitle"), true, true, 0);
        let settings = ui::icon_button(
            "audio-volume-high-symbolic",
            "Microphone and playback controls",
        );
        settings.connect_clicked(|_| super::app(super::Media::sound_controls));
        header.add(&settings);
        panel.add(&header);
        let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_min_content_height(186);
        ui::style_scroll(&scroll);
        let list = ui::column(8);
        scroll.add(&list);
        panel.add(&scroll);
        panel.add(&gtk::Separator::new(gtk::Orientation::Horizontal));
        panel.add(&devices);
        panel.add(&level);
        panel.add(&error);
        Some(list)
    } else {
        None
    };
    let v = Rc::new(Volume {
        streams,
        rows: RefCell::default(),
        output,
        app,
        microphone,
        mic_icon,
        mic_detail,
        mute,
        speaker,
        scale,
        percent,
        error,
        mixer,
        snapshot: RefCell::default(),
        updating: Cell::default(),
        busy: Cell::default(),
        changes: RefCell::default(),
        last_level: Cell::default(),
    });
    v.update(Sound::default());
    v.output
        .connect_selected(glib::clone!(@weak v => move |i,_| {
            let index = v.snapshot.borrow().outputs.get(i).map(|d|d.index);
            if let Some(index)=index {v.send(Change::Output(index))}
        }));
    v.app
        .connect_selected(glib::clone!(@weak v => move |_,_| v.sync_level()));
    v.mixer
        .connect_toggled(glib::clone!(@weak v => move |open| {
            devices.set_visible_child_name(if open {"app"} else {"output"});
            v.sync_level()
        }));
    master_wheel(&v.scale);
    v.scale
        .connect_value_changed(glib::clone!(@weak v => move |s| {
            if v.updating.get() {return}
            if let Some((target,_,_))=v.target() {
                let pct=s.value().round() as u32;
                v.percent.set_text(&format!("{pct}%"));
                v.send(Change::Level(target,pct))
            }
        }));
    v.mute.connect_clicked(glib::clone!(@weak v => move |_| {
        if let Some((target,_,_))=v.target(){v.send(Change::Mute(target))}
    }));
    v.microphone
        .connect_clicked(glib::clone!(@weak v => move |_| v.send(Change::Microphone)));
    let source = Rc::new(RefCell::new(None));
    let active = source.clone();
    panel.connect_map(move |widget| {
        if widget
            .toplevel()
            .is_some_and(|w| w.is::<gtk::OffscreenWindow>())
        {
            return;
        }
        v.refresh();
        if !quick {
            player.refresh();
        }
        let v = v.clone();
        let player = player.clone();
        active.replace(Some(glib::timeout_add_local(
            Duration::from_millis(if quick { 500 } else { 900 }),
            move || {
                v.refresh();
                if !quick {
                    player.refresh();
                }
                glib::ControlFlow::Continue
            },
        )));
    });
    panel.connect_unmap(move |_| {
        if let Some(id) = source.take() {
            id.remove()
        }
    });
    panel
}

pub fn watch_mic(button: &gtk::Button, image: gtk::Image, status: gtk::Label) {
    button.set_sensitive(false);
    let timer = Rc::new(RefCell::new(None));
    let active = timer.clone();
    button.connect_map(move |b| {
        if b.toplevel().is_some_and(|w| w.is::<gtk::OffscreenWindow>()) {
            return;
        }
        let weak = b.downgrade();
        let image = image.clone();
        let status = status.clone();
        active.replace(Some(glib::MainContext::default().spawn_local(async move {
            loop {
                let snapshot = gio::spawn_blocking(Sound::read)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or_default();
                let Some(b) = weak.upgrade() else { break };
                let mic = snapshot.default_mic;
                let available = snapshot.connected && mic.available;
                b.set_sensitive(available);
                let (btn_text, sub_text) = if !available {
                    ("Mute", "Unavailable")
                } else if mic.muted {
                    ("Unmute", "Muted")
                } else {
                    ("Mute", "Active")
                };
                status.set_text(sub_text);
                if let Some(a) = b.accessible() {
                    a.set_name(&format!("{btn_text} microphone"));
                }
                image.set_from_icon_name(
                    Some(if mic.muted {
                        "microphone-sensitivity-muted-symbolic"
                    } else {
                        "microphone-sensitivity-high-symbolic"
                    }),
                    gtk::IconSize::Button,
                );
                glib::timeout_future(Duration::from_millis(700)).await;
            }
        })));
    });
    button.connect_unmap(move |_| {
        if let Some(task) = timer.take() {
            task.abort();
        }
    });
}

fn stream_wheel(scale: &gtk::Scale) {
    // Let the enclosing list scroll without editing the stream.
    scale.connect_scroll_event(|scale, _| {
        scale.stop_signal_emission_by_name("scroll-event");
        glib::Propagation::Proceed
    });
}

fn master_wheel(scale: &gtk::Scale) {
    let remainder = Cell::new(0.);
    scale.connect_scroll_event(move |scale, event| {
        use gtk::gdk::ScrollDirection::*;
        let rtl = scale.direction() == gtk::TextDirection::Rtl || scale.is_inverted();
        let sign = if rtl { -1. } else { 1. };
        let delta = match event.direction() {
            Smooth => {
                let (x, y) = event.delta();
                if event.is_scroll_stop_event() {
                    remainder.set(0.);
                }
                if x.abs() > y.abs() {
                    x * sign
                } else {
                    -y
                }
            }
            _ if event.is_pointer_emulated() => return glib::Propagation::Stop,
            Up => 1.,
            Down => -1.,
            Right => sign,
            Left => -sign,
            _ => 0.,
        };
        let sum = remainder.get() + delta;
        remainder.set(sum.fract());
        if sum.trunc() != 0. {
            scale.set_value(scale.value().round() + sum.trunc() * 5.);
        }
        glib::Propagation::Stop
    });
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn wheel_changes_only_the_master_once_per_step() {
    use gtk::{gdk, glib::translate::*};
    ui::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    let panel = ui::column(4);
    let master = ui::slider(50., "Output");
    let stream = ui::slider(50., "Stream");
    master_wheel(&master);
    stream_wheel(&stream);
    panel.add(&master);
    panel.add(&stream);
    window.add(&panel);
    window.show_all();
    let send = |scale: &gtk::Scale, dy: f64| {
        let target = scale.window().unwrap();
        let mut event = gdk::Event::new(gdk::EventType::Scroll);
        event.set_device(
            target
                .display()
                .default_seat()
                .and_then(|s| s.pointer())
                .as_ref(),
        );
        let scroll = event.downcast_mut::<gdk::EventScroll>().unwrap().as_mut();
        scroll.window = target.to_glib_full();
        scroll.direction = gdk::ScrollDirection::Smooth.into_glib();
        scroll.delta_y = dy;
        gtk::propagate_event(scale, &mut event);
    };
    send(&master, -0.5);
    assert_eq!(master.value(), 50.);
    send(&master, -0.5);
    assert_eq!(master.value(), 55.);
    send(&master, 1.);
    assert_eq!(master.value(), 50.);
    send(&stream, -1.);
    assert_eq!(stream.value(), 50.);
    window.close();
}
