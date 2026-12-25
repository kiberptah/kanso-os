//! Folder previews share the Media surface. The grid stays mounted in the
//! stack so returning to it preserves the scroll position and thumbnails.
use super::{app, Request};
use anyhow::{Context, Result};
use gst::prelude::*;
use gtk::{
    gdk_pixbuf::{Pixbuf, PixbufLoader},
    gio, glib,
    prelude::*,
};
use kanso_media_core::{
    export,
    trash::{self, Restore, Trashed},
};
use kanso_ui as ui;
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

// Cards are newest first. Run one frame clock for the entire reverse sweep.
fn badge_delay_ms(count: usize) -> i64 {
    90.min(720 / count.saturating_sub(1).max(1) as i64)
}

pub fn animate_badges(grid: &gtk::Grid, badges: Vec<gtk::Label>) {
    if badges.is_empty()
        || grid
            .settings()
            .is_some_and(|s| !s.is_gtk_enable_animations())
    {
        return;
    }
    let step = badge_delay_ms(badges.len());
    for badge in &badges {
        badge.set_opacity(0.);
    }
    let start = Cell::new(None);
    grid.add_tick_callback(move |_, clock| {
        let now = clock.frame_time();
        let first = start.get().unwrap_or(now);
        start.set(Some(first));
        let elapsed = (now - first) / 1000;
        for (index, badge) in badges.iter().rev().enumerate() {
            let age = (elapsed - index as i64 * step).clamp(0, 280);
            let t = age as f64 / 280.;
            // Settle into place with a single small bounce, without moving the card.
            badge.set_opacity((t * 2.5).min(1.));
            badge.set_margin_top(
                8 + (10. * (1. - t).powi(2) * (t * std::f64::consts::TAU).cos()).round() as i32,
            );
        }
        if elapsed >= (badges.len() as i64 - 1) * step + 280 {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

#[test]
fn badge_sweep_finishes_within_one_second() {
    for count in 1..=100 {
        assert!(badge_delay_ms(count) * (count as i64 - 1) + 280 <= 1000);
    }
}

async fn frame(path: PathBuf, width: i32, height: i32) -> Option<Pixbuf> {
    let bytes = gio::spawn_blocking(move || export::gallery_frame(&path, width, height))
        .await
        .ok()?
        .ok()?;
    let loader = PixbufLoader::new();
    loader.write(&bytes).ok()?;
    loader.close().ok()?;
    loader.pixbuf()
}

pub struct Thumbnail {
    pub image: glib::WeakRef<gtk::Image>,
    pub path: PathBuf,
    pub duration: Option<glib::WeakRef<gtk::Label>>,
}

pub fn thumbnails(items: Vec<Thumbnail>) {
    // Serialize extraction so a full grid never launches twelve decoders at once.
    glib::MainContext::default().spawn_local(async move {
        for Thumbnail {
            image,
            path,
            duration,
        } in items
        {
            if image.upgrade().is_none() {
                break;
            }
            if let Some(clock) = duration {
                let file = path.clone();
                let seconds = gio::spawn_blocking(move || export::video_duration(&file)).await;
                if let (Some(label), Ok(Some(seconds))) = (clock.upgrade(), seconds) {
                    label.set_text(&super::pages::time(seconds));
                }
            }
            if let Some(pixels) = frame(path, 240, 120).await {
                if let Some(image) = image.upgrade() {
                    image.set_from_pixbuf(Some(&pixels));
                }
            }
        }
    });
}

impl super::Media {
    fn offer_restore(&self, entry: Trashed, ext: &'static str, candidate: Option<PathBuf>) {
        let (text, label) = if let Some(path) = &candidate {
            (
                format!(
                    "Name taken. Restore as “{}”?",
                    path.file_name().unwrap().to_string_lossy()
                ),
                "Save as New",
            )
        } else {
            ("Moved to Trash".to_owned(), "Undo")
        };
        self.message(&text);
        if !self.backdrop.is_visible() {
            return;
        }
        if candidate.is_some() {
            let cancel = ui::button("Cancel", ui::Action::Quiet);
            cancel.connect_clicked(|_| app(super::Media::dismiss_notice));
            self.notice_actions.add(&cancel);
            cancel.show();
        }
        let undo = ui::button(label, ui::Action::Primary);
        let pending = RefCell::new(Some((entry, candidate)));
        undo.connect_clicked(move |_| {
            let Some((entry, candidate)) = pending.take() else {
                return;
            };
            app(|a| {
                a.dismiss_notice();
                let origin = a.gallery.clone();
                glib::MainContext::default().spawn_local(async move {
                    let result = gio::spawn_blocking(move || entry.restore(candidate)).await;
                    app(|a| match result {
                        Ok(Ok(Restore::Done(path))) => {
                            if origin
                                .upgrade()
                                .is_some_and(|stack| Some(stack) == a.gallery.upgrade())
                            {
                                a.open_gallery(ext);
                            }
                            a.message(&format!(
                                "Restored {}",
                                path.file_name().unwrap().to_string_lossy()
                            ));
                        }
                        Ok(Ok(Restore::Conflict(entry, path))) => {
                            a.offer_restore(entry, ext, Some(path))
                        }
                        Ok(Err(error)) => a.message(&error.to_string()),
                        Err(_) => a.message("Could not restore capture"),
                    });
                });
            });
        });
        self.notice_actions.add(&undo);
        undo.show();
        self.notice_actions.show();
    }
}

pub fn with_menu(child: &impl IsA<gtk::Widget>, path: &Path) -> gtk::EventBox {
    let events = gtk::EventBox::new();
    // The preview stack owns a GDK window. Intercept its clicks, but leave
    // grid buttons above the event box so primary clicks still open files.
    events.set_above_child(child.is::<gtk::Stack>());
    events.add(child);
    events.add_events(gtk::gdk::EventMask::BUTTON_PRESS_MASK);
    let menu = ui::context_menu();
    let path = path.to_owned();
    ui::append_command(&menu, "Move to Trash", move || {
        let file = path.clone();
        app(|a| {
            let path_ext = if file.extension().is_some_and(|e| e == "png") {
                "png"
            } else {
                "mp4"
            };
            let origin = a.gallery.clone();
            glib::MainContext::default().spawn_local(async move {
                let result = gio::spawn_blocking(move || trash::trash(file)).await;
                app(|a| match result {
                    Ok(Ok(entry)) => {
                        if origin
                            .upgrade()
                            .is_some_and(|stack| Some(stack) == a.gallery.upgrade())
                        {
                            a.open_gallery(path_ext);
                        }
                        a.offer_restore(entry, path_ext, None);
                    }
                    Ok(Err(error)) => a.message(&error.to_string()),
                    Err(_) => a.message("Could not move capture to Trash"),
                });
            });
        });
    });
    events.connect_button_press_event(move |_, event| {
        if event.triggers_context_menu() {
            menu.popup_at_pointer(gtk::current_event().as_ref());
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    events
}

pub fn show(stack: &gtk::Stack, files: Rc<Vec<PathBuf>>, index: usize, size: (i32, i32)) {
    if let Some(previous) = stack.child_by_name("viewer") {
        stack.remove(&previous);
    }
    let file = files[index].clone();
    let video = file.extension().is_some_and(|ext| ext == "mp4");
    let viewer = ui::column(12);
    let area = gtk::Stack::new();
    let (width, height) = (size.0 & !1, (size.1 - 50) & !1);
    area.set_size_request(width, height);
    let picture = gtk::Image::new();
    let status = ui::label("Loading preview…", "kanso-body ku-muted");
    status.set_xalign(0.5);
    area.add_named(&status, "status");
    area.add_named(&picture, "frame");
    viewer.add(&with_menu(&area, &file));
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    for (symbol, description, next) in [
        (
            "go-previous-symbolic",
            "Previous capture",
            index.checked_sub(1),
        ),
        (
            "go-next-symbolic",
            "Next capture",
            (index + 1 < files.len()).then_some(index + 1),
        ),
    ] {
        let button = ui::icon_button(symbol, description);
        button.set_sensitive(next.is_some());
        let weak = stack.downgrade();
        let files = files.clone();
        button.connect_clicked(move |_| {
            if let (Some(stack), Some(i)) = (weak.upgrade(), next) {
                show(&stack, files.clone(), i, size);
            }
        });
        bar.add(&button);
    }
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let title = ui::label(&name, "kanso-caption");
    title.set_tooltip_text(Some(&name));
    title.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    title.set_max_width_chars(if video { 16 } else { 48 });
    if let Some(at) = file
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .filter(|_| video)
    {
        let info = ui::column(0);
        info.set_valign(gtk::Align::Center);
        info.add(&title);
        let stamp = kanso_media_core::library::exact(at);
        info.add(&ui::label(&stamp, "kanso-caption ku-muted"));
        bar.add(&info);
    } else {
        bar.pack_start(&title, !video, true, 0);
    }
    let external = ui::icon_button("document-open-symbolic", "Open in default app");
    let path = file.clone();
    external.connect_clicked(move |_| {
        app(|a| match export::launch("xdg-open", None, &path) {
            Ok(()) => a.send(Request::Close),
            Err(e) => a.message(&e.to_string()),
        })
    });
    bar.pack_end(&external, false, false, 0);
    for button in super::pages::capture_actions(&file) {
        bar.pack_end(&button, false, false, 0);
    }
    viewer.add(&bar);
    stack.add_named(&viewer, "viewer");
    viewer.show_all();
    stack.set_visible_child(&viewer);
    glib::MainContext::default().spawn_local(async move {
        if video {
            let result = gio::spawn_blocking(move || player(&file, width, height)).await;
            if !area.is_mapped() {
                return;
            }
            match result {
                Ok(Ok((pipeline, sink))) => {
                    if playback(&area, &bar, &picture, &status, pipeline, sink).is_ok() {
                        return;
                    }
                }
                Ok(Err(e)) => eprintln!("Video preview: {e}"),
                Err(_) => (),
            }
        } else if let Some(pixels) = frame(file, width, height).await {
            picture.set_from_pixbuf(Some(&pixels));
            area.set_visible_child(&picture);
            return;
        }
        status.set_text("Preview unavailable. Try opening the file in its default app.");
    });
}

fn player(file: &Path, width: i32, height: i32) -> Result<(gst::Element, gst::Element)> {
    gst::init()?;
    let description = format!(
        "videoscale add-borders=true ! video/x-raw,width={width},height={height},\
         pixel-aspect-ratio=1/1 ! gdkpixbufsink name=frames post-messages=false sync=true"
    );
    let output = gst::parse_bin_from_description(&description, true)?;
    let sink = output.by_name("frames").context("Missing frame sink")?;
    let pipeline = gst::ElementFactory::make("playbin")
        .property("uri", gio::File::for_path(file).uri().as_str())
        .property("video-sink", &output)
        .property("mute", true)
        .build()?;
    Ok((pipeline, sink))
}

fn action(button: &gtk::Button, image: &gtk::Image, symbol: &str, description: &str) {
    image.set_from_icon_name(Some(symbol), gtk::IconSize::Button);
    button.set_tooltip_text(Some(description));
    if let Some(a) = button.accessible() {
        a.set_name(description);
    }
}

fn stop(pipeline: &gst::Element) {
    let pipeline = pipeline.clone();
    std::thread::spawn(move || {
        let _ = pipeline.set_state(gst::State::Null);
    });
}

fn playback(
    area: &gtk::Stack,
    bar: &gtk::Box,
    picture: &gtk::Image,
    status: &gtk::Label,
    pipeline: gst::Element,
    sink: gst::Element,
) -> Result<()> {
    let bus = pipeline.bus().context("Missing playback bus")?;
    let (play, glyph) = ui::icon_button_with_image("media-playback-pause-symbolic", "Pause");
    let (sound, speaker) =
        ui::icon_button_with_image("audio-volume-muted-symbolic", "Unmute preview");
    let seek = ui::range(0., 1., 0.1, "Preview position");
    seek.set_sensitive(false);
    let clock = ui::label("0:00 / 0:00", "kanso-caption kanso-monospace");
    bar.add(&play);
    bar.pack_start(&seek, true, true, 0);
    bar.add(&clock);
    bar.add(&sound);
    bar.show_all();
    let ended = Rc::new(Cell::new(false));
    let updating = Rc::new(Cell::new(false));
    {
        let pipeline = pipeline.clone();
        let ended = ended.clone();
        let glyph = glyph.clone();
        play.connect_clicked(move |btn| {
            let resume = ended.get() || pipeline.current_state() != gst::State::Playing;
            if ended.replace(false) {
                let _ = pipeline.seek_simple(gst::SeekFlags::FLUSH, gst::ClockTime::ZERO);
            }
            if resume {
                let _ = pipeline.set_state(gst::State::Playing);
                action(btn, &glyph, "media-playback-pause-symbolic", "Pause");
            } else {
                let _ = pipeline.set_state(gst::State::Paused);
                action(btn, &glyph, "media-playback-start-symbolic", "Play");
            }
        });
    }
    {
        let pipeline = pipeline.clone();
        sound.connect_clicked(move |btn| {
            let muted = !pipeline.property::<bool>("mute");
            pipeline.set_property("mute", muted);
            if muted {
                action(
                    btn,
                    &speaker,
                    "audio-volume-muted-symbolic",
                    "Unmute preview",
                );
            } else {
                action(btn, &speaker, "audio-volume-high-symbolic", "Mute preview");
            }
        });
    }
    {
        let pipeline = pipeline.clone();
        let updating = updating.clone();
        let ended = ended.clone();
        seek.connect_value_changed(move |scale| {
            if !updating.get() {
                ended.set(false);
                let target = gst::ClockTime::from_mseconds((scale.value() * 1000.) as u64);
                let _ =
                    pipeline.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, target);
            }
        });
    }
    // No external window or audio stream may survive navigation or dismissal.
    area.connect_unmap(glib::clone!(@strong pipeline => move |_| stop(&pipeline)));
    if let Err(error) = pipeline.set_state(gst::State::Playing) {
        stop(&pipeline);
        return Err(error.into());
    }
    let area = area.downgrade();
    let picture = picture.clone();
    let status = status.clone();
    glib::timeout_add_local(Duration::from_millis(33), move || {
        let Some(area) = area.upgrade().filter(|area| area.is_mapped()) else {
            return glib::ControlFlow::Break;
        };
        for message in bus.iter() {
            match message.view() {
                gst::MessageView::Error(e) => {
                    stop(&pipeline);
                    eprintln!("Video preview: {}", e.error());
                    status.set_text("Cannot play this video.");
                    area.set_visible_child(&status);
                    for w in [&play, &sound] {
                        w.set_sensitive(false);
                    }
                    seek.set_sensitive(false);
                    return glib::ControlFlow::Break;
                }
                gst::MessageView::Eos(..) => {
                    ended.set(true);
                    let _ = pipeline.set_state(gst::State::Paused);
                    action(&play, &glyph, "media-playback-start-symbolic", "Replay");
                }
                _ => (),
            }
        }
        if let Some(frame) = sink.property::<Option<Pixbuf>>("last-pixbuf") {
            if picture.pixbuf().as_ref() != Some(&frame) {
                picture.set_from_pixbuf(Some(&frame));
                area.set_visible_child(&picture);
            }
        }
        if let (Some(position), Some(duration)) = (
            pipeline.query_position::<gst::ClockTime>(),
            pipeline.query_duration::<gst::ClockTime>(),
        ) {
            if duration > gst::ClockTime::ZERO {
                updating.set(true);
                seek.set_range(0., duration.mseconds() as f64 / 1000.);
                seek.set_value(position.mseconds() as f64 / 1000.);
                seek.set_sensitive(true);
                updating.set(false);
                clock.set_text(&format!(
                    "{} / {}",
                    super::pages::time(position.seconds() as f64),
                    super::pages::time(duration.seconds() as f64)
                ));
            }
        }
        glib::ControlFlow::Continue
    });
    Ok(())
}
