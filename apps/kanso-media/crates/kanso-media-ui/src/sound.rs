//! The media panel consumes the same device snapshot as the taskbar. Reads,
//! level changes and MPRIS queries stay off the GTK event path.
use gtk::{gio, glib, prelude::*};
use kanso_media_core::audio::{Change, Sound, Target};
use kanso_ui::{self as ui, Action, Dropdown};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::Rc,
    time::Duration,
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
        let card = ui::styled(ui::column(10), "media-card");
        card.add(&ui::label("Now playing", "kanso-caption ku-muted"));
        let title = clipped("kanso-body-medium", 32);
        let artist = clipped("kanso-caption ku-muted", 32);
        let text = ui::column(2);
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
        card.add(&text);
        card.add(&controls);
        panel.pack_start(&card, true, true, 0);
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

struct Volume {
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

    fn update(&self, snap: Sound) {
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
                        v.error.set_visible(result.is_err());
                        if let Err(e) = result {
                            v.error.set_text("Could not change sound");
                            v.error.set_tooltip_text(Some(&e.to_string()));
                        }
                    }
                    continue;
                }
                // Avoid reading a stale daemon echo while the thumb is held.
                if !v.scale.is_mapped() || v.scale.has_grab() {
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

pub fn panel() -> gtk::Box {
    let split = gtk::Box::new(gtk::Orientation::Horizontal, 16);

    // Left column: Output & Mixer card
    let left = ui::styled(ui::column(14), "media-card");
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

    // Right column: Microphone card + Now playing card
    let right = ui::column(14);
    right.set_width_request(336);
    let mic_card = ui::styled(ui::row(), "media-card");
    let mic_well = ui::styled(
        gtk::Box::new(gtk::Orientation::Horizontal, 0),
        "media-icon-well-sm",
    );
    mic_well.set_valign(gtk::Align::Center);
    let mic_icon = ui::icon("microphone-sensitivity-high-symbolic");
    mic_icon.set_pixel_size(18);
    mic_icon.set_halign(gtk::Align::Center);
    mic_icon.set_valign(gtk::Align::Center);
    mic_well.pack_start(&mic_icon, true, true, 0);
    mic_card.add(&mic_well);
    let mic_text = ui::column(2);
    mic_text.set_valign(gtk::Align::Center);
    mic_text.add(&ui::label("Microphone", "kanso-body-medium"));
    let mic_detail = clipped("kanso-caption ku-muted", 22);
    mic_text.add(&mic_detail);
    mic_card.pack_start(&mic_text, true, true, 0);
    let microphone = ui::button("Mute", Action::Secondary);
    microphone.set_valign(gtk::Align::Center);
    mic_card.add(&microphone);
    right.add(&mic_card);
    let player = Player::attach(&right);
    split.add(&right);

    let panel = ui::column(0);
    panel.pack_start(&split, true, true, 0);

    let v = Rc::new(Volume {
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
        player.refresh();
        let v = v.clone();
        let player = player.clone();
        active.replace(Some(glib::timeout_add_local(
            Duration::from_millis(900),
            move || {
                v.refresh();
                player.refresh();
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

pub fn watch_mic(
    card: &gtk::Box,
    button: &gtk::Button,
    image: gtk::Image,
    label: gtk::Label,
    subtitle: gtk::Label,
) {
    button.set_sensitive(false);
    let timer = Rc::new(RefCell::new(None));
    let active = timer.clone();
    let card_weak = card.downgrade();
    button.connect_map(move |b| {
        if b.toplevel().is_some_and(|w| w.is::<gtk::OffscreenWindow>()) {
            return;
        }
        let weak = b.downgrade();
        let card_weak = card_weak.clone();
        let image = image.clone();
        let label = label.clone();
        let subtitle = subtitle.clone();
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
                image.set_opacity(if available { 1.0 } else { 0.45 });
                let (text, sub) = if !available {
                    ("Microphone", "Unavailable")
                } else if mic.muted {
                    ("Unmute mic", "Muted")
                } else {
                    ("Mute mic", "Active")
                };
                label.set_text(text);
                subtitle.set_text(sub);
                if let Some(a) = b.accessible() {
                    a.set_name(text);
                }
                if let Some(card) = card_weak.upgrade() {
                    let style = card.style_context();
                    if available && mic.muted {
                        style.add_class("media-hero-urgent");
                    } else {
                        style.remove_class("media-hero-urgent");
                    }
                }
                image.set_from_icon_name(
                    Some(if mic.muted {
                        "microphone-sensitivity-muted-symbolic"
                    } else {
                        "microphone-sensitivity-high-symbolic"
                    }),
                    gtk::IconSize::Button,
                );
                image.set_pixel_size(24);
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
