mod layer_shell;
mod pages;
mod performance;
mod shortcuts;
mod sound;
mod tray;

use anyhow::{ensure, Result};
use gtk::{gdk, glib, prelude::*};
use kanso_media_core::{
    engine::{self, Engine, Job, Request, State},
    runtime,
    sources::{Selection, Sources},
    Background, Options,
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
    Updated(u64, Box<State>, Option<String>),
    Timer(Option<(u64, bool)>, bool),
    Screenshot(Arc<AtomicBool>, Option<String>),
    Message(String),
}
type Task = (u64, Request, Options, Selection, Option<UnixStream>);
fn worker(receiver: mpsc::Receiver<Task>, events: async_channel::Sender<Event>) {
    let mut engine = Engine::default();
    let mut epoch = 0;
    loop {
        let (error, job, reply) = match receiver.recv_timeout(Duration::from_millis(500)) {
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let (lost, job) = engine.check_sources();
                if !lost {
                    let (recording, replay) = engine.activity();
                    if recording.is_some() {
                        let _ = events.send_blocking(Event::Timer(recording, replay));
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
        if events
            .send_blocking(Event::Updated(epoch, Box::new(engine.state()), error))
            .is_err()
        {
            break;
        }
        if let Some(job) = job {
            render(job, events.clone());
        }
    }
}
fn render(job: Job, tx: async_channel::Sender<Event>) {
    thread::spawn(move || {
        let result = engine::render(job).unwrap_or_else(|e| format!("Could not save video. {e}"));
        let _ = tx.send_blocking(Event::Message(result));
    });
}
struct Media {
    window: gtk::Window,
    backdrop: gtk::Window,
    body: gtk::Box,
    notice: gtk::Label,
    hint: gtk::Label,
    generation: Cell<u64>,
    epoch: Cell<u64>,
    opening: Cell<bool>,
    discovering: Cell<bool>,
    deferred: Cell<Option<fn(&Media)>>,
    sources: RefCell<Sources>,
    source_label: glib::WeakRef<gtk::Label>,
    tray: tray::Tray,
    performance: gtk::Box,
    sound: gtk::Box,
    main_page: Cell<bool>,
    category: Cell<usize>,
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
    fn set_background(&self, background: Background) {
        let style = self.backdrop.style_context();
        let Background { tint, blur } = background;
        let panel = self.window.style_context();
        if tint || blur {
            panel.remove_class("media-clear");
        } else {
            panel.add_class("media-clear");
        }
        let change_layer = style.has_class("media-blur") != blur;
        let remap = self.backdrop.is_visible() && change_layer;
        if remap {
            self.window.hide();
            self.backdrop.hide();
        }
        for (class, enabled) in [("media-blur", blur), ("media-tint", tint)] {
            if enabled {
                style.add_class(class);
            } else {
                style.remove_class(class);
            }
        }
        if change_layer {
            layer_shell::set_namespace(
                &self.backdrop,
                if blur {
                    "kanso-media-shade"
                } else {
                    "kanso-media-backdrop"
                },
            );
        }
        if remap {
            self.backdrop.show();
        }
    }
    fn prepare(&self) {
        self.category.set(0);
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
        self.opening.set(false);
        self.discovering.set(false);
        self.deferred.take();
        shortcuts::cancel();
        self.window.hide();
        self.backdrop.hide();
        self.window.display().flush();
        self.clear();
    }
    fn clear(&self) {
        for panel in [&self.performance, &self.sound] {
            if let Some(parent) = panel.parent().and_then(|p| p.downcast::<gtk::Box>().ok()) {
                parent.remove(panel)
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
    fn send(&self, cmd: Request) {
        if matches!(cmd, Request::Open) {
            self.cancel_shot();
            self.opening.set(true);
            self.epoch.set(self.epoch.get() + 1);
        }
        if matches!(cmd, Request::Close) {
            self.epoch.set(self.epoch.get() + 1);
        }
        let recording = self.state.borrow().recording;
        if matches!(cmd, Request::Close | Request::Enable(_))
            || matches!(cmd, Request::Record) && recording.is_none()
            || matches!(cmd, Request::Pause) && recording.is_some_and(|(_, p)| p)
        {
            self.hide()
        }
        if matches!(cmd, Request::Enable(_) | Request::Record) {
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
        if self.backdrop.is_visible() {
            if self.main_page.get() {
                let generation = self.generation.get() + 1;
                self.generation.set(generation);
                self.hint.set_text(text);
                self.hint.set_tooltip_text(Some(text));
                glib::timeout_add_local_once(Duration::from_secs(5), move || {
                    app(|a| {
                        if a.generation.get() == generation {
                            a.hint.set_text(&shortcuts::hint());
                            a.hint.set_tooltip_text(None)
                        }
                    })
                });
                return;
            }
            self.notice.set_text(text);
            self.notice.show();
        } else {
            let text = text.to_string();
            thread::spawn(move || {
                let _ = Command::new("notify-send")
                    .args([
                        "-a",
                        "Kanso Media",
                        "-i",
                        "media-record",
                        "Kanso Media",
                        &text,
                    ])
                    .status();
            });
        }
    }
    fn job(&self, op: impl FnOnce() -> Result<Option<String>> + Send + 'static) {
        let tx = self.tx.clone();
        thread::spawn(move || {
            let msg = match op() {
                Ok(Some(m)) => m,
                Ok(None) => return,
                Err(e) => e.to_string(),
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
                        response=serde_json::json!({"running":true,"visible":self.window.is_visible(),"replay":s.replay,
                            "recording":s.recording,"held_seconds":s.frozen.duration.min(60.)}).to_string();
                    }
                    "lock" => {
                        self.epoch.set(self.epoch.get() + 1);
                        self.cancel_shot();
                        self.hide();
                        self.state.replace(State::default());
                        self.notice.set_text("");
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
            Event::Timer(recording, replay) => {
                self.tray.update(recording, replay);
                self.state.borrow_mut().recording = recording;
            }
            Event::Opening(id) => {
                if self.epoch.get() == id && self.opening.get() {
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
                self.tray.update(next.recording, next.replay);
                let visible = next.visible;
                performance::suppress(
                    next.replay || next.recording_display || self.shot.borrow().is_some(),
                );
                let was_visible = self.state.borrow().visible;
                if let Some(fixed) = &next.fixed {
                    self.selection.replace(fixed.clone());
                }
                let redraw =
                    was_visible || next.replay || next.ended.is_some() || next.recording.is_some();
                self.state.replace(*next);
                if !visible {
                    self.hide();
                    self.prepare();
                } else if !self.backdrop.is_visible() {
                    self.prepare();
                    self.present();
                } else if redraw && self.main_page.get() {
                    self.home();
                }
                if let Some(msg) = error {
                    self.message(&msg)
                }
            }
            Event::Screenshot(cancelled, message) => {
                if !cancelled.load(Ordering::Acquire) {
                    self.shot.take();
                    let state = self.state.borrow();
                    performance::suppress(state.replay || state.recording_display);
                    if let Some(text) = message {
                        self.message(&text);
                    }
                }
            }
            Event::Message(text) => self.message(&text),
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
    let _style = ui::foundation::initialize(
        &window,
        "window.kanso-extruded-shell.media-tint {
             background-color: mix(@kanso_bg, alpha(@kanso_bg, 2), 0.36);
         }
         .kanso-extruded.floating.media-panel {
             background-color: mix(@kanso_bg_menu, alpha(@kanso_bg_elevated, 2.6), 0.7);
             border-color: @kanso_border_hi;
             box-shadow: inset 0 1px @kanso_top_bevel,
                         0 3px 7px @kanso_shadow, 0 8px 18px @kanso_shadow;
         }
         window.media-clear .kanso-extruded.floating.media-panel {
             background-color: @popover_bg_color;
             box-shadow: none;
         }",
    );
    let backdrop = layer("kanso-media-backdrop", true);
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
    let frame = ui::styled(ui::column(0), "kanso-extruded floating media-panel");
    // Leave the transparent shadow margins to the dismiss backdrop.
    const SHADOW: i32 = 36;
    frame.set_margin(SHADOW);
    window.connect_size_allocate(|window, area| {
        let region = gtk::cairo::Region::create_rectangle(&gtk::cairo::RectangleInt::new(
            SHADOW,
            SHADOW,
            (area.width() - 2 * SHADOW).max(0),
            (area.height() - 2 * SHADOW).max(0),
        ));
        window.input_shape_combine_region(Some(&region));
    });
    let content = ui::styled(ui::column(10), "ku-prompt-body");
    let body = ui::column(12);
    let hint = ui::label(&shortcuts::hint(), "kanso-body ku-muted");
    hint.set_ellipsize(gtk::pango::EllipsizeMode::End);
    hint.set_max_width_chars(38);
    shortcuts::watch_hint(&hint);
    let notice = ui::supporting("");
    notice.set_no_show_all(true);
    notice.set_max_width_chars(70);
    content.add(&body);
    content.add(&notice);
    frame.add(&content);
    window.add(&frame);
    window.connect_key_press_event(|_, e| {
        if e.keyval() == gdk::keys::constants::Escape {
            if !shortcuts::cancel() {
                app(|a| {
                    if a.main_page.get() {
                        a.send(Request::Close)
                    } else {
                        a.home()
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
    let tray = tray::install(|| app(Media::toggle));
    MEDIA.with(|m| {
        let _ = m.set(Media {
            window,
            backdrop,
            body,
            notice,
            hint,
            generation: Cell::new(0),
            epoch: Cell::default(),
            opening: Cell::default(),
            discovering: Cell::default(),
            deferred: Cell::default(),
            sources: RefCell::default(),
            source_label: glib::WeakRef::new(),
            tray,
            performance: performance::panel(),
            sound: sound::panel(),
            main_page: Cell::new(true),
            category: Cell::default(),
            state: RefCell::default(),
            options: RefCell::new(Options::read()),
            shot: RefCell::default(),
            selection: RefCell::default(),
            worker: tasks,
            tx,
        });
    });
    app(|a| {
        a.set_background(a.options.borrow().background);
        a.prepare();
        a.warm_first_frame();
    });
    glib::MainContext::default().spawn_local(async move {
        while let Ok(e) = events.recv().await {
            app(|a| a.event(e))
        }
    });
    gtk::main();
    Ok(())
}
