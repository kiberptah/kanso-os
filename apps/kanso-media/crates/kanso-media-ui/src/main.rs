mod gallery;
mod layer_shell;
mod pages;
mod performance;
mod recording;
mod shortcuts;
mod sound;

use anyhow::{ensure, Result};
use gtk::{gdk, glib, prelude::*};
use kanso_media_core::{
    engine::{self, Engine, Job, Request, State},
    export::Feedback,
    runtime,
    sources::{Selection, Sources},
    Options,
};
use kanso_ui as ui;
use std::{
    cell::{Cell, OnceCell, RefCell},
    io::{Read, Write},
    os::unix::net::UnixStream,
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Duration,
};

enum Event {
    Command(String, UnixStream),
    Opening(u64),
    Progress(u64, f64, f64),
    Preview(u64, bool, kanso_media_core::capture::Timeline),
    Held(u64),
    Updated(u64, Box<State>, Option<String>),
    Timer(Option<(u64, bool)>, bool),
    Profiles(u64, Vec<String>),
    Region(
        Arc<AtomicBool>,
        Result<Option<kanso_media_core::region::Region>>,
        Box<Selection>,
    ),
    Screenshot(Arc<AtomicBool>, Option<Feedback>),
    Message(Feedback),
    Saving,
    Saved(Feedback),
}
type Task = (u64, Request, Options, Selection, Option<UnixStream>);
fn worker(receiver: mpsc::Receiver<Task>, events: async_channel::Sender<Event>) {
    let mut engine = Engine::default();
    let mut profiles = Vec::new();
    let mut epoch = 0;
    let mut deadline = std::time::Instant::now() + Duration::from_millis(500);
    loop {
        let mut holding = false;
        let (error, job, reply) = match receiver
            .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
        {
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                deadline = std::time::Instant::now() + Duration::from_millis(500);
                let (lost, job) = engine.check_sources();
                if !lost {
                    if let Some((display, window)) = engine.replay_progress() {
                        let _ = events.send_blocking(Event::Progress(epoch, display, window));
                    }
                    let next = engine.profiles();
                    if profiles != next {
                        profiles = next;
                        let _ = events.send_blocking(Event::Profiles(epoch, profiles.clone()));
                    }
                    let recording = engine.recording_state();
                    if recording.is_some() {
                        let _ = events
                            .send_blocking(Event::Timer(recording, engine.suppress_indicator()));
                    }
                    continue;
                }
                (
                    Some("Capture stopped. A source closed or the encoder failed.".into()),
                    job,
                    None,
                )
            }
            Ok((id, cmd, settings, source, socket)) => {
                if matches!(cmd, Request::Preview) {
                    if id == epoch {
                        if let Some(frame) = engine.preview(settings.desktop) {
                            let _ =
                                events.send_blocking(Event::Preview(id, settings.desktop, frame));
                        }
                    }
                    continue;
                }
                if matches!(cmd, Request::Focus) {
                    if id == epoch {
                        if let Err(e) = engine.focus(source) {
                            eprintln!("Media focus update: {e}");
                        }
                    }
                    continue;
                }
                holding = matches!(cmd, Request::HoldReplay);
                epoch = id;
                if matches!(cmd, Request::Open) {
                    engine.prepare_open();
                    let _ = events.send_blocking(Event::Opening(epoch));
                }
                match engine.handle(cmd, settings, source) {
                    Ok(job) => (None, job, socket),
                    Err(e) => (Some(e.to_string()), None, socket),
                }
            }
        };
        if let Some(mut ack) = reply {
            let _ = ack.write_all(b"ok");
        }
        profiles = engine.profiles();
        if events
            .send_blocking(Event::Updated(epoch, Box::new(engine.state()), error))
            .is_err()
        {
            break;
        }
        if holding {
            let _ = events.send_blocking(Event::Held(epoch));
        }
        if let Some(job) = job {
            render(job, events.clone());
        }
    }
}
fn render(job: Job, tx: async_channel::Sender<Event>) {
    let _ = tx.try_send(Event::Saving);
    thread::spawn(move || {
        let result = engine::render(job)
            .unwrap_or_else(|e| Feedback::message(format!("Could not save video. {e}")));
        let _ = tx.send_blocking(Event::Saved(result));
    });
}
const SAVING: &str = "Saving...";
const SAVING_RECORDING: &str = "Saving recording...";

fn notification_command(feedback: &Feedback) -> Command {
    let mut command = Command::new("notify-send");
    command.args(["-a", "Kanso Media", "-i", "media-record"]);
    if matches!(feedback.text.as_str(), SAVING | SAVING_RECORDING) {
        command.args(["--transient", "--expire-time=1200"]);
    }
    if feedback.file.is_some() {
        command.args(["-A", "default=Show in folder"]);
    }
    command.args(["Kanso Media", &feedback.text]);
    command
}

fn notify(feedback: Feedback) -> Result<()> {
    let output = notification_command(&feedback).output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    if let Some(path) = feedback.file {
        if output.stdout.trim_ascii() == b"default" {
            reveal_capture(&path)?;
        }
    }
    Ok(())
}

// Called on a worker because activating Thunar can block.
fn reveal_capture(path: &std::path::Path) -> Result<()> {
    use gtk::gio;
    let uri = gio::File::for_path(path).uri().to_string();
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    bus.call_sync(
        Some("org.freedesktop.FileManager1"),
        "/org/freedesktop/FileManager1",
        "org.freedesktop.FileManager1",
        "ShowItems",
        Some(&(vec![uri], "").to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        5000,
        gio::Cancellable::NONE,
    )?;
    Ok(())
}

struct Media {
    window: gtk::Window,
    backdrop: gtk::Window,
    body: gtk::Box,
    _popup: gtk::Window,
    notice: gtk::Revealer,
    hint: gtk::Box,
    toast: gtk::Label,
    notice_actions: gtk::Box,
    generation: Cell<u64>,
    epoch: Cell<u64>,
    automatic: Cell<bool>,
    source_pinned: Cell<bool>,
    locked: Cell<bool>,
    opening: Cell<bool>,
    discovering: Cell<bool>,
    deferred: Cell<Option<fn(&Media)>>,
    sources: RefCell<Sources>,
    source_label: glib::WeakRef<gtk::Label>,
    replay_save: glib::WeakRef<gtk::Button>,
    replay_image: glib::WeakRef<gtk::Image>,
    replay_section: glib::WeakRef<gtk::Box>,
    replay_seconds: Cell<f64>,
    watching: Cell<bool>,
    after_hold: Cell<Option<fn(&Media)>>,
    indicator: recording::Indicator,
    performance: gtk::Box,
    sound: gtk::Box,
    mixer: gtk::Box,
    gallery: glib::WeakRef<gtk::Stack>,
    videos: glib::WeakRef<gtk::Box>,
    visit: RefCell<kanso_media_core::library::Visit>,
    saving: Cell<usize>,
    videos_dirty: Cell<bool>,
    main_page: Cell<bool>,
    trimming: Cell<bool>,
    state: RefCell<State>,
    options: RefCell<Options>,
    shot: RefCell<Option<Arc<AtomicBool>>>,
    selection: RefCell<Selection>,
    worker: mpsc::Sender<Task>,
    tx: async_channel::Sender<Event>,
}
thread_local! {static MEDIA:OnceCell<Media>=const{OnceCell::new()};}
fn app(f: impl FnOnce(&Media)) {
    MEDIA.with(|m| f(m.get().unwrap()))
}
impl Media {
    fn persist(&self, f: impl FnOnce(&mut Options)) {
        let mut options = self.options.borrow_mut();
        f(&mut options);
        if let Err(e) = options.write() {
            self.message(&format!("Could not store preferences. {e}"))
        }
    }
    fn prepare(&self) {
        self.source_pinned.set(false);
        self.selection.replace(Selection::default());
        self.sources.replace(Sources::default());
        self.home();
        // Measure hidden children now, including theme icons and text. Never
        // map a layer, request focus or start capture during session startup.
        if let Some(content) = self.window.child() {
            content.show_all();
            let _ = content.preferred_size();
        }
    }
    // First paint resolves symbolic icons and rasterizes text. Use the actual
    // panel off screen once, without mapping either layer on the desktop.
    fn warm_first_frame(&self) {
        let Some(frame) = self.window.child() else {
            return;
        };
        let warm = gtk::OffscreenWindow::new();
        self.window.remove(&frame);
        warm.add(&frame);
        warm.show();
        let (_, size) = warm.preferred_size();
        warm.size_allocate(&gtk::Allocation::new(0, 0, size.width, size.height));
        if let Ok(context) =
            gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, size.width, size.height)
                .and_then(gtk::cairo::Context::new)
        {
            warm.draw(&context);
        }
        warm.remove(&frame);
        warm.close();
        self.window.add(&frame);
    }
    fn present(&self) {
        self.opening.set(false);
        self.discovering.set(true);
        let epoch = self.epoch.get();
        glib::MainContext::default().spawn_local(async move {
            let result = gtk::gio::spawn_blocking(Sources::load).await;
            app(|a| {
                if epoch != a.epoch.get() || !a.backdrop.is_visible() {
                    return;
                }
                a.discovering.set(false);
                let sources = match result {
                    Ok(Ok(sources)) => sources,
                    _ => {
                        a.message("Could not list capture sources");
                        Sources::default()
                    }
                };
                let target = a
                    .state
                    .borrow()
                    .fixed
                    .clone()
                    .unwrap_or_else(|| sources.selected.clone());
                a.selection.replace(target);
                a.sources.replace(sources);
                a.update_source_label();
                if let Some(run) = a.deferred.take() {
                    run(a);
                }
            });
        });
        self.backdrop.show();
    }
    // Keep the panel, shortcuts and audio responsive during enumeration.
    // Deliver an early capture click once the current selection is known.
    fn with_sources(&self, action: fn(&Media)) {
        if self.discovering.get() {
            self.deferred.set(Some(action));
        } else {
            action(self);
        }
    }
    fn hide(&self) {
        self.watching.set(false);
        self.trimming.set(false);
        self.replay_save.set(None);
        self.after_hold.take();
        self.opening.set(false);
        self.discovering.set(false);
        self.deferred.take();
        shortcuts::cancel();
        self.window.hide();
        self.backdrop.hide();
        self.window.display().flush();
        self.dismiss_notice();
        self.clear();
    }
    fn dismiss_notice(&self) {
        self.notice.hide();
        self.notice.set_reveal_child(false);
    }
    fn clear(&self) {
        self.gallery.set(None);
        self.videos.set(None);
        self.videos_dirty.set(false);
        for widget in [
            self.performance.upcast_ref::<gtk::Widget>(),
            self.mixer.upcast_ref::<gtk::Widget>(),
            self.sound.upcast_ref::<gtk::Widget>(),
            self.hint.upcast_ref::<gtk::Widget>(),
        ] {
            if let Some(parent) = widget.parent().and_then(|p| p.downcast::<gtk::Box>().ok()) {
                parent.remove(widget)
            }
        }
        for child in self.body.children() {
            self.body.remove(&child)
        }
    }
    fn cancel_shot(&self) {
        if let Some(cancelled) = self.shot.take() {
            cancelled.store(true, Ordering::Release);
        }
    }
    fn auto_replay(&self) {
        glib::MainContext::default().spawn_local(async {
            let mut last = None;
            let mut ticks = 0;
            loop {
                let mut probe = None;
                app(|a| {
                    let state = a.state.borrow();
                    let start = a.automatic.get() && !state.replay && state.recording.is_none();
                    let follow = state.recording.is_some()
                        || (state.recording.is_none() && state.replay && a.automatic.get());
                    if !a.locked.get()
                        && !a.opening.get()
                        && !a.backdrop.is_visible()
                        && !state.visible
                        && (start || follow)
                    {
                        probe = Some((a.epoch.get(), start));
                    }
                });
                if let Some((epoch, start)) = probe {
                    let key = gtk::gio::spawn_blocking(Sources::focus_key)
                        .await
                        .ok()
                        .flatten();
                    if last != key || ticks == 0 {
                        last = key;
                        if let Ok(Ok(sources)) = gtk::gio::spawn_blocking(Sources::load).await {
                            app(|a| {
                                if a.epoch.get() != epoch
                                    || a.locked.get()
                                    || a.backdrop.is_visible()
                                    || a.opening.get()
                                {
                                    return;
                                }
                                let cmd = if start {
                                    Request::AutoReplay
                                } else {
                                    Request::Focus
                                };
                                let _ = a.worker.send((
                                    epoch,
                                    cmd,
                                    a.options.borrow().clone(),
                                    sources.selected,
                                    None,
                                ));
                            });
                        }
                    }
                    ticks = (ticks + 1) % 10;
                } else {
                    ticks = 0;
                    last = None;
                }
                glib::timeout_future(Duration::from_millis(200)).await;
            }
        });
    }

    fn send(&self, cmd: Request) {
        if matches!(cmd, Request::Disable | Request::Enable { .. }) {
            self.automatic
                .set(matches!(cmd, Request::Enable { automatic: true }));
            self.persist(|o| o.replay_enabled = matches!(cmd, Request::Enable { .. }));
        }
        if matches!(cmd, Request::Open) {
            // Only a new user invocation arms replay after a lock.
            self.locked.set(false);
            self.cancel_shot();
            self.opening.set(true);
            self.epoch.set(self.epoch.get() + 1);
        }
        if matches!(cmd, Request::Close) {
            self.epoch.set(self.epoch.get() + 1);
        }
        let recording = self.state.borrow().recording;
        // Acknowledge Stop before the worker drains the recording producers.
        match cmd {
            Request::QuickSave => self.message(SAVING),
            Request::Record if recording.is_some() => self.message(SAVING_RECORDING),
            _ => {}
        }
        if matches!(cmd, Request::Close)
            || matches!(cmd, Request::Record)
                && recording.is_none()
                && self.options.borrow().close_on_record
            || matches!(cmd, Request::Pause) && recording.is_some_and(|(_, p)| p)
        {
            self.hide()
        }
        if matches!(
            cmd,
            Request::Enable { .. } | Request::Record | Request::Region(_)
        ) && !self.selection.borrow().clean_overlay
            && !self
                .state
                .borrow()
                .fixed
                .as_ref()
                .is_some_and(|s| s.clean_overlay)
        {
            performance::suppress(true)
        }
        let _ = self.worker.send((
            self.epoch.get(),
            cmd,
            self.options.borrow().clone(),
            self.selection.borrow().clone(),
            None,
        ));
    }
    fn toggle(&self) {
        self.send(if self.backdrop.is_visible() || self.opening.get() {
            Request::Close
        } else {
            Request::Open
        })
    }
    fn message(&self, text: &str) {
        self.feedback(Feedback::message(text))
    }
    fn feedback(&self, feedback: Feedback) {
        let text = feedback.text.as_str();
        if self.backdrop.is_visible() {
            let generation = self.generation.get() + 1;
            self.generation.set(generation);
            // Unmapping snaps the revealer to its target. Start each message
            // at zero, even if the previous one is still entering or leaving.
            self.dismiss_notice();
            self.toast.set_text(text);
            self.notice.show();
            self.notice.set_reveal_child(true);
            // Large recordings can take longer than the normal popup lifetime.
            if text == SAVING_RECORDING {
                return;
            }
            glib::timeout_add_local_once(Duration::from_secs(5), move || {
                app(|a| {
                    if a.generation.get() == generation {
                        a.notice.set_reveal_child(false);
                    }
                })
            });
        } else {
            thread::spawn(move || {
                if let Err(error) = notify(feedback) {
                    eprintln!("Kanso Media notification failed. {error}");
                }
            });
        }
    }
    fn job(&self, op: impl FnOnce() -> Result<Option<Feedback>> + Send + 'static) {
        let tx = self.tx.clone();
        thread::spawn(move || {
            let msg = match op() {
                Ok(Some(m)) => m,
                Ok(None) => return,
                Err(e) => Feedback::message(e.to_string()),
            };
            let _ = tx.send_blocking(Event::Message(msg));
        });
    }
    fn event(&self, event: Event) {
        match event {
            Event::Command(action, mut reply) => {
                let mut response = "ok".to_string();
                match action.as_str() {
                    "toggle" => self.toggle(),
                    "record" => self.record(),
                    "pause" => self.send(Request::Pause),
                    "save" => self.send(Request::QuickSave),
                    "status" => {
                        let s = self.state.borrow();
                        let options = self.options.borrow();
                        response = serde_json::json!({
                            "saving": self.saving.get(),
                            "running": true, "visible": self.window.is_visible(),
                            "replay": s.replay, "recording": s.recording,
                            "encoders": s.profiles, "replay_enabled": options.replay_enabled,
                            "voice": options.mic, "held_seconds": s.frozen.duration.min(60.),
                            "buffering": s.region.is_none() && s.replay && (!s.visible || s.progress.is_some()),
                            "buffered_seconds": s.progress.map(|(d,w)| d.max(w)),
                            "replay_seconds": self.replay_save.upgrade().map(|_| self.replay_seconds.get())
                        }).to_string();
                    }
                    "lock" => {
                        self.locked.set(true);
                        self.automatic.set(self.options.borrow().replay_enabled);
                        self.epoch.set(self.epoch.get() + 1);
                        self.cancel_shot();
                        self.hide();
                        self.state.replace(State::default());
                        self.indicator.update(None, false, None);
                        self.toast.set_text("");
                        let _ = self.worker.send((
                            self.epoch.get(),
                            Request::Lock,
                            Options::default(),
                            Selection::default(),
                            Some(reply),
                        ));
                        return;
                    }
                    _ => response = "unknown command".into(),
                }
                let _ = reply.write_all(response.as_bytes());
            }
            Event::Preview(id, desktop, data) => {
                if id == self.epoch.get() && desktop == self.options.borrow().desktop {
                    if let Some(image) = self.replay_image.upgrade() {
                        pages::preview(&image, data, desktop, 0., 432);
                    }
                }
            }
            Event::Progress(id, display, window) => {
                if self.epoch.get() == id && self.watching.get() && self.after_hold.get().is_none()
                {
                    self.state.borrow_mut().progress = Some((display, window));
                    let desktop = self.options.borrow().desktop;
                    let seconds = if desktop { display } else { window };
                    if seconds > 0.
                        && self.replay_save.upgrade().is_some()
                        && self.replay_image.upgrade().is_none()
                    {
                        self.refresh_replay();
                    } else {
                        self.update_replay_time(seconds);
                    }
                }
            }
            Event::Held(id) => {
                if self.epoch.get() == id {
                    if let Some(action) = self.after_hold.take() {
                        action(self);
                    }
                }
            }
            Event::Profiles(epoch, profiles) => {
                if self.epoch.get() == epoch {
                    self.state.borrow_mut().profiles = profiles;
                }
            }
            Event::Timer(recording, suppress_indicator) => {
                let visible = self.state.borrow().visible;
                self.indicator.update(
                    recording,
                    visible || suppress_indicator,
                    self.state.borrow().region,
                );
                self.state.borrow_mut().recording = recording;
            }
            Event::Opening(id) => {
                if self.epoch.get() == id && self.opening.get() {
                    self.indicator
                        .update(self.state.borrow().recording, true, None);
                    if self.body.children().is_empty() {
                        self.prepare();
                    }
                    self.present();
                }
            }
            Event::Updated(id, next, error) => {
                if self.epoch.get() != id {
                    return;
                }
                let visible = next.visible;
                self.indicator.update(
                    next.recording,
                    visible || next.suppress_indicator,
                    next.region,
                );
                performance::suppress(next.suppress_pin || self.shot.borrow().is_some());
                self.watching.set(next.progress.is_some());
                let replay_changed = self.state.borrow().replay != next.replay
                    || self.state.borrow().ended.is_some() != next.ended.is_some();
                let was_visible = self.state.borrow().visible;
                if let Some(fixed) = &next.fixed {
                    self.selection.replace(fixed.clone());
                }
                let redraw = replay_changed
                    || self.state.borrow().recording != next.recording
                    || (!was_visible && next.recording.is_some());
                self.state.replace(*next);
                if !visible {
                    self.hide();
                    self.prepare();
                } else if !self.backdrop.is_visible() {
                    self.prepare();
                    self.present();
                } else if (replay_changed || !was_visible) && self.replay_save.upgrade().is_some() {
                    self.advanced();
                } else if redraw && self.main_page.get() {
                    self.home();
                }
                self.update_source_label();
                if let Some(msg) = error {
                    self.message(&msg)
                }
            }
            Event::Region(cancelled, result, target) => {
                if !cancelled.load(Ordering::Acquire) {
                    self.shot.take();
                    performance::suppress(self.state.borrow().suppress_pin);
                    match result {
                        Ok(Some(region)) => {
                            self.selection.replace(*target);
                            self.send(Request::Region(region));
                        }
                        Ok(None) => (),
                        Err(e) => self.message(&e.to_string()),
                    }
                }
            }
            Event::Screenshot(cancelled, message) => {
                if !cancelled.load(Ordering::Acquire) {
                    self.shot.take();
                    let state = self.state.borrow();
                    performance::suppress(state.suppress_pin);
                    if let Some(text) = message {
                        self.feedback(text);
                    }
                }
            }
            Event::Saving => {
                self.saving.set(self.saving.get() + 1);
                self.refresh_videos();
            }
            Event::Saved(result) => {
                self.saving.set(self.saving.get() - 1);
                self.refresh_videos();
                self.feedback(result);
            }
            Event::Message(text) => self.feedback(text),
        }
    }
}
fn layer(name: &str, backdrop: bool) -> gtk::Window {
    use layer_shell::*;
    let w = ui::styled(
        gtk::Window::new(gtk::WindowType::Toplevel),
        "kanso-extruded-shell",
    );
    w.set_title("Kanso Media");
    w.set_decorated(false);
    w.set_resizable(false);
    if let Some(screen) = gtk::prelude::GtkWindowExt::screen(&w) {
        w.set_visual(screen.rgba_visual().as_ref());
    }
    init_for_window(&w);
    set_layer(&w, Layer::Overlay);
    set_namespace(&w, name);
    set_exclusive_zone(&w, -1);
    set_keyboard_mode(
        &w,
        if backdrop {
            KeyboardMode::None
        } else {
            KeyboardMode::Exclusive
        },
    );
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        set_anchor(&w, edge, backdrop);
    }
    w
}
fn main() -> Result<()> {
    let (_guard, listener) = kanso_ipc::bind(&runtime()?.join("kanso-media.sock"))?;
    gtk::init()?;
    ensure!(
        layer_shell::is_supported(),
        "Wayland layer shell is required"
    );
    let (tx, events) = async_channel::unbounded();
    let (tasks, rx) = mpsc::channel();
    let send = tx.clone();
    thread::spawn(move || worker(rx, send));
    let send = tx.clone();
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            let mut cmd = String::new();
            if Read::by_ref(&mut stream)
                .take(64)
                .read_to_string(&mut cmd)
                .is_ok()
                && send.send_blocking(Event::Command(cmd, stream)).is_err()
            {
                break;
            }
        }
    });
    let window = layer("kanso-media", false);
    let _style = ui::foundation::initialize(&window, include_str!("style.css"));
    let backdrop = layer("kanso-media-backdrop", true);
    backdrop.style_context().add_class("media-tint");
    backdrop.set_accept_focus(false);
    backdrop.add_events(gdk::EventMask::BUTTON_PRESS_MASK);
    backdrop.connect_button_press_event(|_, _| {
        app(|a| a.send(Request::Close));
        glib::Propagation::Stop
    });
    // Wayfire stacks overlay surfaces by their first buffer commit. GTK
    // schedules each toplevel independently, so show order alone can invert
    // them. Let GDK submit the backdrop before mapping the panel, without
    // waiting for a compositor round trip or a second refresh.
    backdrop.connect_draw(|_, _| {
        app(|a| {
            if !a.window.is_visible() {
                let epoch = a.epoch.get();
                glib::idle_add_local_once(move || {
                    app(|a| {
                        if a.epoch.get() == epoch && a.backdrop.is_mapped() {
                            a.window.show();
                        }
                    });
                });
            }
        });
        glib::Propagation::Proceed
    });
    let frame = ui::column(0);
    let body = ui::column(16);
    let hint = shortcuts::hint_strip();
    frame.add(&body);
    window.add(&frame);

    // Wayfire raises a clicked layer. Give feedback its own transparent
    // surface so Undo never raises the tint over Media. Reuse the namespace
    // excluded by both the capture renderer and the compositor blur rules.
    let popup = layer("kanso-media-backdrop", true);
    popup.set_accept_focus(false);
    popup.connect_realize(|w| w.input_shape_combine_region(Some(&gtk::cairo::Region::create())));
    let content = gtk::Overlay::new();
    // A zero-sized child prevents the anchored layer from mapping before the first notice.
    content.set_size_request(1, 1);
    content.add(&ui::column(0));
    popup.add(&content);
    let notice = gtk::Revealer::new();
    notice.set_transition_type(gtk::RevealerTransitionType::SlideDown);
    notice.set_transition_duration(190);
    // The revealer clips the moving surface at the panel edge. Fade with
    // its travel so reversals and disabled animations share the same clock.
    notice.connect_size_allocate(|widget, allocation| {
        if let Some(child) = widget.child() {
            let height = child
                .preferred_height_for_width(allocation.width())
                .1
                .max(1);
            let progress = f64::from(allocation.height()) / f64::from(height);
            child.set_opacity((progress / 0.9).min(1.));
        }
    });
    notice.set_no_show_all(true);
    let notice_actions = ui::row();
    notice_actions.set_no_show_all(true);
    notice.connect_hide(glib::clone!(@weak notice_actions => move |_| {
        notice_actions.hide();
        for child in notice_actions.children() {
            notice_actions.remove(&child);
        }
    }));
    notice.connect_child_revealed_notify(|widget| {
        if !widget.reveals_child() && !widget.is_child_revealed() {
            widget.hide();
        }
    });
    // Keep the shadow inside the revealer's clipping region.
    let surface = ui::styled(ui::column(0), "media-toast");
    surface.set_margin(16);
    let message = ui::styled(ui::row(), "ku-notice");
    notice.set_halign(gtk::Align::Center);
    notice.set_valign(gtk::Align::Start);
    let toast = ui::label("", "kanso-body-medium");
    toast.set_line_wrap(true);
    toast.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
    toast.set_max_width_chars(52);
    toast.set_lines(3);
    toast.set_ellipsize(gtk::pango::EllipsizeMode::End);
    message.add(&ui::icon("dialog-information-symbolic"));
    message.add(&toast);
    message.add(&notice_actions);
    surface.add(&message);
    surface.show_all();
    notice.add(&surface);
    content.add_overlay(&notice);
    notice.connect_show(glib::clone!(@weak popup => move |_| popup.show()));
    notice.connect_hide(glib::clone!(@weak popup => move |_| popup.hide()));
    content.connect_get_child_position(
        glib::clone!(@weak window, @weak popup, @weak notice_actions => @default-return None, move |overlay, child| {
            // Before the first layer configure GTK briefly offers a 1 px allocation.
            let (minimum, natural) = child.preferred_width();
            let width = natural.min(overlay.allocated_width()).max(minimum);
            let height = child.preferred_height_for_width(width).1;
            let top = (overlay.allocated_height() + window.allocated_height()) / 2;
            let left = (overlay.allocated_width() - width) / 2;
            // Only actionable notices accept clicks. Child allocations are
            // relative to the overlay's child window, so use surface coordinates.
            let region = if notice_actions.is_visible() {
                gtk::cairo::Region::create_rectangle(&gtk::cairo::RectangleInt::new(left, top, width, height))
            } else {
                gtk::cairo::Region::create()
            };
            popup.input_shape_combine_region(Some(&region));
            Some(gdk::Rectangle::new(left, top, width, height))
        }),
    );
    window
        .connect_size_allocate(glib::clone!(@weak content => move |_, _| content.queue_allocate()));
    content.show_all();
    window.connect_key_press_event(|_, e| {
        if e.keyval() == gdk::keys::constants::Escape {
            if !shortcuts::cancel() {
                app(|a| {
                    if a.main_page.get() {
                        a.send(Request::Close)
                    } else {
                        a.back()
                    }
                })
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.connect_delete_event(|_, _| {
        app(|a| a.send(Request::Close));
        glib::Propagation::Stop
    });
    let indicator =
        recording::Indicator::new(|| app(|a| a.send(Request::Pause)), || app(Media::record));
    MEDIA.with(|m| {
        let opts = Options::read();
        let _ = m.set(Media {
            window,
            backdrop,
            body,
            _popup: popup,
            notice,
            hint,
            toast,
            notice_actions,
            generation: Cell::new(0),
            epoch: Cell::default(),
            automatic: Cell::new(opts.replay_enabled),
            source_pinned: Cell::default(),
            locked: Cell::default(),
            opening: Cell::default(),
            discovering: Cell::default(),
            deferred: Cell::default(),
            sources: RefCell::default(),
            source_label: glib::WeakRef::new(),
            replay_save: glib::WeakRef::new(),
            replay_image: glib::WeakRef::new(),
            replay_section: glib::WeakRef::new(),
            replay_seconds: Cell::default(),
            watching: Cell::default(),
            after_hold: Cell::default(),
            indicator,
            performance: performance::panel(opts.pin_performance, |pin| {
                app(|a| a.persist(|o| o.pin_performance = pin))
            }),
            sound: sound::panel(false),
            mixer: sound::panel(true),
            gallery: glib::WeakRef::new(),
            videos: glib::WeakRef::new(),
            visit: RefCell::default(),
            saving: Cell::default(),
            videos_dirty: Cell::default(),
            main_page: Cell::new(true),
            trimming: Cell::default(),
            state: RefCell::default(),
            options: RefCell::new(opts),
            shot: RefCell::default(),
            selection: RefCell::default(),
            worker: tasks,
            tx,
        });
    });
    app(|a| {
        a.prepare();
        a.warm_first_frame();
        a.auto_replay();
    });
    glib::MainContext::default().spawn_local(async move {
        while let Ok(e) = events.recv().await {
            app(|a| a.event(e))
        }
    });
    gtk::main();
    Ok(())
}

#[test]
fn only_saved_captures_offer_a_default_action() {
    let saved = Feedback::saved(
        "/home/user/Videos/Captures/Recording 1.mp4".into(),
        "Saved Recording 1.mp4 · An audio source was unavailable".into(),
    );
    let command = notification_command(&saved);
    let args = command.get_args().collect::<Vec<_>>();
    assert!(args
        .windows(2)
        .any(|pair| pair[0] == "-A" && pair[1] == "default=Show in folder"));
    for text in [
        SAVING,
        SAVING_RECORDING,
        "Screenshot copied",
        "Could not save video",
        "Saved example.png",
    ] {
        assert!(!notification_command(&Feedback::message(text))
            .get_args()
            .any(|arg| arg == "-A"));
    }
}

#[test]
#[ignore = "requires an isolated session with Thunar and a display"]
fn reveal_saved_capture_in_thunar() {
    ui::foundation::assert_isolated_session();
    let path = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
        .join("Captures/Recording #1.mp4");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::File::create_new(&path).unwrap();
    reveal_capture(&path).unwrap();
}
