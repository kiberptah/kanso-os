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
    Background, Options, Sound,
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

fn icon_well(symbol: &str, small: bool) -> (gtk::Box, gtk::Image) {
    let well = ui::styled(
        gtk::Box::new(Orientation::Horizontal, 0),
        if small {
            "media-icon-well-sm"
        } else {
            "media-icon-well"
        },
    );
    well.set_halign(gtk::Align::Center);
    well.set_valign(gtk::Align::Center);
    let image = ui::icon(symbol);
    image.set_pixel_size(if small { 18 } else { 24 });
    image.set_halign(gtk::Align::Center);
    image.set_valign(gtk::Align::Center);
    well.pack_start(&image, true, true, 0);
    (well, image)
}

struct HeroCard {
    card: gtk::Box,
    button: gtk::Button,
    image: gtk::Image,
    title: gtk::Label,
    subtitle: gtk::Label,
}

fn hero_card(
    title_text: &str,
    subtitle_text: &str,
    symbol: &str,
    urgent: bool,
    action: fn(&Media),
    footer_label: &str,
    footer_action: impl Fn(&Media) + 'static,
) -> HeroCard {
    let card = ui::styled(
        ui::column(0),
        if urgent {
            "media-hero-card media-hero-urgent"
        } else {
            "media-hero-card"
        },
    );
    let tile = ui::styled(gtk::Button::new(), "ku-choice ku-pointer media-hero-btn");
    let contents = ui::column(8);
    contents.set_valign(gtk::Align::Center);
    let (well, image) = icon_well(symbol, false);
    let title = ui::label(title_text, "kanso-heading");
    title.set_xalign(0.5);
    let subtitle = ui::label(subtitle_text, "kanso-caption ku-muted");
    subtitle.set_xalign(0.5);
    subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);
    contents.add(&well);
    contents.add(&title);
    contents.add(&subtitle);
    tile.add(&contents);
    tile.set_height_request(156);
    tile.connect_clicked(move |_| app(action));
    if let Some(a) = tile.accessible() {
        a.set_name(title_text);
    }
    card.pack_start(&tile, true, true, 0);

    let footer = button(footer_label, "", Action::Quiet, footer_action);
    footer.style_context().add_class("ku-compact");
    footer.style_context().add_class("media-hero-footer");
    card.add(&footer);

    HeroCard {
        card,
        button: tile,
        image,
        title,
        subtitle,
    }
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

fn record_summary(opts: &Options) -> String {
    let quality = match opts.quality {
        1 => "1080p 30",
        2 => "1080p 60",
        _ => "720p 30",
    };
    let target = if opts.record_desktop {
        "Display"
    } else {
        "Window"
    };
    format!("{target} · {quality}")
}

fn shot_summary(opts: &Options) -> String {
    let target = match opts.shot {
        1 => "Window",
        2 => "Region",
        3 => "All displays",
        _ => "Display",
    };
    let after = match opts.after {
        1 => "Copy",
        2 => "Satty",
        _ => "Save & copy",
    };
    if opts.delay > 0 {
        format!("{target} · {}s · {after}", opts.delay)
    } else {
        format!("{target} · {after}")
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
        let content = ui::column(14);
        content.set_margin_top(6);
        content.set_margin_bottom(6);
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
            row.pack_start(&heading(title), true, true, 0);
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
                page.add(&shortcuts::panel());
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

        // Top context row: clickable source pill + live status badge
        let top = ui::row();
        let source_btn = ui::styled(gtk::Button::new(), "ku-choice ku-pointer media-source-pill");
        let pill_box = gtk::Box::new(Orientation::Horizontal, 8);
        let disp_icon = ui::icon("video-display-symbolic");
        disp_icon.set_pixel_size(16);
        let source = ui::label("", "kanso-caption");
        source.set_ellipsize(gtk::pango::EllipsizeMode::End);
        source.set_max_width_chars(44);
        self.source_label.set(Some(&source));
        self.update_source_label();
        let chevron = ui::icon("pan-down-symbolic");
        chevron.set_pixel_size(14);
        pill_box.add(&disp_icon);
        pill_box.add(&source);
        pill_box.add(&chevron);
        source_btn.add(&pill_box);
        source_btn.set_tooltip_text(Some("Change capture source and settings"));
        source_btn.connect_clicked(|_| app(|a| a.with_sources(Self::settings)));
        top.pack_start(&source_btn, false, false, 0);

        let spacer = gtk::Box::new(Orientation::Horizontal, 0);
        top.pack_start(&spacer, true, true, 0);

        if let Some((secs, paused)) = recording {
            let text = if paused {
                format!("Paused · {}", time(secs as f64))
            } else {
                format!("Recording · {}", time(secs as f64))
            };
            let badge = ui::label(&text, "kanso-caption media-badge media-badge-urgent");
            badge.set_valign(gtk::Align::Center);
            top.add(&badge);
        } else if replay {
            let text = if available > 0. {
                format!("Replay held · {}", time(available))
            } else {
                "Replay armed".into()
            };
            let badge = ui::label(&text, "kanso-caption media-badge media-badge-accent");
            badge.set_valign(gtk::Align::Center);
            top.add(&badge);
        }
        content.add(&top);

        // Hero action cards
        let actions = gtk::Box::new(Orientation::Horizontal, 16);
        actions.set_homogeneous(true);
        actions.set_valign(gtk::Align::Center);

        let (rec_title, rec_sub, rec_icon, rec_footer) = if let Some((secs, paused)) = recording {
            (
                "Stop recording",
                if paused {
                    format!("Paused at {}", time(secs as f64))
                } else {
                    format!("Recording · {}", time(secs as f64))
                },
                "media-playback-stop-symbolic",
                if paused { "Resume" } else { "Pause" },
            )
        } else {
            (
                "Record",
                record_summary(&opts),
                "media-record-symbolic",
                "Recording options",
            )
        };
        let is_rec = recording.is_some();
        let rec_card = hero_card(
            rec_title,
            &rec_sub,
            rec_icon,
            is_rec,
            Self::record,
            rec_footer,
            move |a| {
                if is_rec {
                    a.send(Request::Pause);
                } else {
                    a.with_sources(Self::record_options);
                }
            },
        );
        actions.add(&rec_card.card);

        let shot_card = hero_card(
            "Screenshot",
            &shot_summary(&opts),
            "camera-photo-symbolic",
            false,
            |a| a.with_sources(Self::shoot),
            "Screenshot options",
            |a| a.with_sources(Self::shot_options),
        );
        actions.add(&shot_card.card);

        let mic_card = hero_card(
            "Microphone",
            "Checking…",
            "microphone-sensitivity-high-symbolic",
            false,
            |a| {
                a.job(|| {
                    kanso_media_core::audio::Change::Microphone.apply()?;
                    Ok(None)
                })
            },
            "Sound settings",
            |a| {
                a.category.set(2);
                a.home();
            },
        );
        super::sound::watch_mic(
            &mic_card.card,
            &mic_card.button,
            mic_card.image,
            mic_card.title,
            mic_card.subtitle,
        );
        actions.add(&mic_card.card);

        content.pack_start(&actions, true, true, 0);

        // Secondary Instant Replay strip
        let strip = ui::styled(ui::row(), "media-strip");
        let (rep_well, _) = icon_well("media-playlist-repeat-symbolic", true);
        strip.add(&rep_well);
        let text = ui::column(2);
        text.set_valign(gtk::Align::Center);
        text.add(&ui::label("Instant replay", "kanso-body-medium"));
        text.add(&ui::label(
            if replay {
                "Buffering pauses while Media is open. Save or trim your last minute."
            } else {
                "Keep a rolling 60-second buffer of an app or your desktop."
            },
            "kanso-caption ku-muted",
        ));
        strip.pack_start(&text, true, true, 0);

        if replay && available > 0. {
            strip.add(&button(
                "Save clip",
                "document-save-symbolic",
                Action::Primary,
                |a| a.send(Request::QuickSave),
            ));
        }
        strip.add(&button(
            if replay {
                "Review replay"
            } else {
                "Set up replay"
            },
            "",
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
        content.add(&strip);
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

        let split = gtk::Box::new(Orientation::Horizontal, 16);

        // Left column: 16:9 preview frame
        let preview_col = ui::styled(ui::column(10), "media-preview-frame");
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
            let trim = button("Trim", "edit-cut-symbolic", Action::Secondary, Self::review);
            trim.style_context().add_class("ku-compact");
            info.add(&trim);
            preview_col.add(&info);
        } else {
            let center = ui::column(10);
            center.set_valign(gtk::Align::Center);
            let (well, _) = icon_well("media-playlist-repeat-symbolic", false);
            center.add(&well);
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
                let turn = button("Set up replay", "", Action::Secondary, |a| {
                    a.with_sources(Self::enable)
                });
                turn.set_halign(gtk::Align::Center);
                center.add(&turn);
            }
            preview_col.pack_start(&center, true, true, 0);
        }
        split.pack_start(&preview_col, true, true, 0);

        // Right column: inline controls card
        let controls = ui::styled(ui::column(12), "media-card");
        controls.set_width_request(308);

        let header = ui::row();
        header.pack_start(&ui::label("Instant replay", "kanso-heading"), true, true, 0);
        let status_text = if available > 0. {
            format!("{} ready", time(available))
        } else if active {
            "Armed".into()
        } else {
            "Off".into()
        };
        let status_cls = if available > 0. {
            "kanso-caption media-badge media-badge-accent"
        } else {
            "kanso-caption media-badge"
        };
        let status = ui::label(&status_text, status_cls);
        status.set_valign(gtk::Align::Center);
        header.add(&status);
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
        controls.add(&header);

        let source = ui::label("", "kanso-caption ku-muted");
        source.set_ellipsize(gtk::pango::EllipsizeMode::End);
        source.set_max_width_chars(34);
        self.source_label.set(Some(&source));
        self.update_source_label();
        controls.add(&source);

        // Inline duration selector (15s | 30s | 60s)
        let dur_col = ui::column(6);
        dur_col.add(&ui::label("Clip length", "kanso-caption ku-muted"));
        let dur_idx = DURATIONS
            .iter()
            .position(|&d| d == opts.duration)
            .unwrap_or(2);
        let dur_seg = ui::Segmented::new(&["15s", "30s", "60s"], dur_idx).compact();
        dur_col.add(dur_seg.widget());
        controls.add(&dur_col);

        // Inline audio selector
        let audio_col = ui::column(6);
        audio_col.add(&ui::label("Audio track", "kanso-caption ku-muted"));
        let audio_dd = dropdown(
            &SOUNDS.map(sound),
            SOUNDS.iter().position(|x| *x == opts.sound).unwrap_or(0),
            |a, i| a.persist(|o| o.sound = SOUNDS[i]),
        );
        audio_dd.button.set_halign(gtk::Align::Fill);
        audio_col.add(&audio_dd.button);
        controls.add(&audio_col);

        // Inline checkboxes
        let checks = ui::column(6);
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

        // Push Save CTA to bottom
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
        let card = ui::styled(ui::column(10), "media-card");
        for row in [
            windows,
            display,
            ui::setting("App audio stream", &stream.button),
        ] {
            row.set_sensitive(!locked);
            card.add(&row);
        }
        if locked {
            card.add(&ui::supporting(
                "Stop recording and replay to switch sources.",
            ));
        }
        container.add(&card);
    }

    fn enable(&self) {
        let page = self.begin_subpage("Enable instant replay");
        page.add(&ui::supporting("Buffer the selected display, window, system sound and chosen app audio for up to a minute. Opening Media holds the replay. Locking clears it."));
        self.sources(&page);
        let mic = ui::checkbox("Also buffer my microphone");
        page.add(&mic);
        let enable = button(
            "Enable and close",
            "media-record-symbolic",
            Action::Primary,
            move |a| a.send(Request::Enable(mic.is_active())),
        );
        self.finish_subpage(&[button("Cancel", "", Action::Secondary, Self::home), enable]);
    }

    fn settings(&self) {
        let page = self.begin_subpage("Capture settings");
        self.sources(&page);
        let s = self.state.borrow();
        let opts = self.options.borrow();
        let card = ui::styled(ui::column(12), "media-card");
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
        card.add(&ui::setting("Overlay background", &effects));
        let quality = choice(
            "Video quality",
            &["720p · 30 fps", "1080p · 30 fps", "1080p · 60 fps"],
            opts.quality,
            |a, i| a.persist(|o| o.quality = i),
        );
        quality.set_sensitive(!s.replay && s.recording.is_none());
        card.add(&quality);
        card.add(&check(
            "Include pointer on display captures",
            opts.pointer,
            |a, v| a.persist(|o| o.pointer = v),
        ));
        page.add(&card);
        page.add(&ui::supporting("Recordings pause while Media is open. The pinned widget hides during desktop capture. Videos go to Videos/Captures."));
        self.finish_subpage(&[button("Done", "", Action::Primary, Self::home)]);
    }

    fn audio_choice(&self, container: &gtk::Box, record: bool) {
        let opts = self.options.borrow();
        let chosen = if record {
            opts.record_sound
        } else {
            opts.sound
        };
        container.add(&choice(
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
            container.add(&ui::supporting("App audio records only the selected stream. With no stream selected, it stays silent."));
        }
    }

    fn record_options(&self) {
        let page = self.begin_subpage("Record video");
        self.sources(&page);
        let opts = self.options.borrow();
        let card = ui::styled(ui::column(10), "media-card");
        card.add(&choice(
            "Capture",
            &["Window only", "Full display"],
            usize::from(opts.record_desktop),
            |a, i| a.persist(|o| o.record_desktop = i == 1),
        ));
        self.audio_choice(&card, true);
        card.add(&check("Record microphone", opts.record_mic, |a, v| {
            a.persist(|o| o.record_mic = v)
        }));
        card.add(&check(
            "Silence notifications while recording",
            opts.quiet,
            |a, v| a.persist(|o| o.quiet = v),
        ));
        page.add(&card);
        self.finish_subpage(&[
            button("Cancel", "", Action::Secondary, Self::home),
            button(
                "Start recording",
                "media-record-symbolic",
                Action::Primary,
                Self::record,
            ),
        ]);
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
        let page = self.begin_subpage("Screenshot");
        self.sources(&page);
        let opts = self.options.borrow();
        let card = ui::styled(ui::column(10), "media-card");
        card.add(&choice(
            "Capture",
            &["Display", "Window", "Region", "All displays"],
            opts.shot,
            |a, i| a.persist(|o| o.shot = i),
        ));
        let delays = [0, 3, 5, 10];
        card.add(&choice(
            "Delay",
            &["None", "3 seconds", "5 seconds", "10 seconds"],
            delays.iter().position(|&d| d == opts.delay).unwrap_or(0),
            move |a, i| a.persist(|o| o.delay = delays[i]),
        ));
        card.add(&choice(
            "After capture",
            &["Save and copy", "Clipboard only", "Open in Satty"],
            opts.after,
            |a, i| a.persist(|o| o.after = i),
        ));
        card.add(&check(
            "Include pointer on display captures",
            opts.pointer,
            |a, v| a.persist(|o| o.pointer = v),
        ));
        page.add(&card);
        self.finish_subpage(&[
            button("Cancel", "", Action::Secondary, Self::home),
            button(
                "Take screenshot",
                "camera-photo-symbolic",
                Action::Primary,
                |a| a.with_sources(Self::shoot),
            ),
        ]);
    }

    fn gallery(&self, content: &gtk::Box) {
        let items = export::recent();
        if items.is_empty() {
            let empty = ui::column(10);
            empty.set_valign(gtk::Align::Center);
            let (well, _) = icon_well("folder-pictures-symbolic", false);
            empty.add(&well);
            let title = ui::label("No captures yet", "kanso-heading");
            title.set_xalign(0.5);
            empty.add(&title);
            let text = ui::label(
                "Screenshots and recordings will appear here.",
                "kanso-caption ku-muted",
            );
            text.set_xalign(0.5);
            empty.add(&text);
            content.pack_start(&empty, true, true, 0);
            return;
        }

        let grid = gtk::Grid::new();
        grid.set_column_homogeneous(true);
        grid.set_column_spacing(12);
        grid.set_row_spacing(12);

        for (index, path) in items.into_iter().enumerate() {
            let png = path.extension().is_some_and(|e| e == "png");
            let card = ui::styled(ui::column(0), "media-thumb-card");

            // Clickable visual preview well
            let well = ui::styled(gtk::Box::new(Orientation::Vertical, 0), "media-thumb-well");
            let open_btn = ui::styled(gtk::Button::new(), "ku-choice ku-pointer media-thumb-open");
            open_btn.set_tooltip_text(Some("Open capture"));
            if png {
                let thumb = ui::icon("image-x-generic-symbolic");
                thumb.set_pixel_size(32);
                thumb.set_size_request(236, 124);
                open_btn.add(&thumb);
                load_thumbnail(&thumb, path.clone(), 236, 124);
            } else {
                let video_box = ui::column(6);
                video_box.set_valign(gtk::Align::Center);
                video_box.set_size_request(236, 124);
                let play_icon = ui::icon("media-playback-start-symbolic");
                play_icon.set_pixel_size(28);
                let tag = ui::label("VIDEO", "kanso-micro-heading media-badge");
                tag.set_halign(gtk::Align::Center);
                video_box.add(&play_icon);
                video_box.add(&tag);
                open_btn.add(&video_box);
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

            // Metadata & quick actions footer
            let meta = ui::styled(
                gtk::Box::new(Orientation::Horizontal, 4),
                "media-thumb-meta",
            );
            let text_col = ui::column(1);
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
                text_col.add(&ui::label(&size, "kanso-micro ku-muted"));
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
        let preview_frame = ui::styled(ui::column(0), "media-preview-frame");
        let picture = gtk::Image::new();
        picture.set_size_request(480, 270);
        preview_frame.add(&picture);
        page.add(&preview_frame);

        let sliders_card = ui::styled(ui::column(8), "media-card");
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
            sliders_card.add(&row);
            scale.connect_value_changed(move |s| {
                value.set_text(&format!("−{}", time(max - s.value())))
            });
            ranges.push(scale);
        }
        page.add(&sliders_card);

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
