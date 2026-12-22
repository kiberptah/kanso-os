mod layer_shell;
mod pages;
mod performance;
mod shortcuts;
mod sound;
mod tray;

use anyhow::{bail, ensure, Context, Result};
use gtk::{gdk, glib, prelude::*};
use kanso_media_core::{
    engine::{self, Engine, Job, Request, State},
    runtime,
    sources::Selection,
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

fn main() -> Result<()> {
    let action = std::env::args().nth(1).unwrap_or_else(|| "toggle".into());
    match action.as_str() {
        "--check" | "--dry-run" => {
            if action == "--check" {
                for program in [
                    "kanso-media-capture",
                    "parec",
                    "pactl",
                    "grim",
                    "slurp",
                    "satty",
                    "wl-copy",
                ] {
                    ensure!(
                        glib::find_program_in_path(program).is_some(),
                        "Missing {program}"
                    );
                }
                let encoders = Command::new("ffmpeg")
                    .args(["-hide_banner", "-encoders"])
                    .output()?;
                let names = String::from_utf8_lossy(&encoders.stdout);
                for encoder in ["libx264", "aac", "png"] {
                    ensure!(
                        names
                            .lines()
                            .any(|line| line.split_whitespace().nth(1) == Some(encoder)),
                        "FFmpeg encoder unavailable: {encoder}"
                    );
                }
            }
            println!("{}", serde_json::to_string(&Options::read())?);
            return Ok(());
        }
        "--help" | "-h" => {
            println!("kanso-media [toggle|save|record|pause|mic-mute|status|lock|daemon|--check|--dry-run]");
            return Ok(());
        }
        "mic-mute" => {
            ensure!(
                Command::new("kanso-media-key")
                    .arg("mic-mute")
                    .status()?
                    .success(),
                "Could not mute microphone"
            );
            return Ok(());
        }
        "daemon" => return daemon(),
        "toggle" | "save" | "record" | "pause" | "status" | "lock" => {}
        _ => bail!("Unknown command. See kanso-media --help"),
    }
    let path = runtime()?.join("kanso-media.sock");
    let mut socket = match UnixStream::connect(&path) {
        Ok(s) => s,
        Err(_) if action == "lock" => return Ok(()),
        Err(_) if action == "status" => {
            println!("{{\"running\":false}}");
            return Ok(());
        }
        Err(_) => {
            ensure!(
                Command::new("systemctl")
                    .args(["--user", "start", "kanso-media.service"])
                    .status()?
                    .success(),
                "Cannot start Kanso Media"
            );
            let mut conn = None;
            for _ in 0..100 {
                if let Ok(s) = UnixStream::connect(&path) {
                    conn = Some(s);
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
            conn.context("Media service did not start")?
        }
    };
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    socket.write_all(action.as_bytes())?;
    socket.shutdown(std::net::Shutdown::Write)?;
    let mut response = String::new();
    socket.read_to_string(&mut response)?;
    ensure!(!response.is_empty(), "No response from Media");
    if action == "status" {
        println!("{response}")
    }
    Ok(())
}
enum Event {
    Command(String, UnixStream),
    Updated(Box<State>, Option<String>),
    Timer(Option<(u64, bool)>, bool),
    Screenshot(Arc<AtomicBool>, Option<String>),
    Message(String),
}
type Task = (Request, Options, Selection, Option<UnixStream>);
fn worker(receiver: mpsc::Receiver<Task>, events: async_channel::Sender<Event>) {
    let mut engine = Engine::default();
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
            Ok((cmd, settings, source, socket)) => match engine.handle(cmd, settings, source) {
                Ok(job) => (None, job, socket),
                Err(e) => (Some(e.to_string()), None, socket),
            },
        };
        if let Some(mut ack) = reply {
            let _ = ack.write_all(b"ok");
        }
        if events
            .send_blocking(Event::Updated(Box::new(engine.state()), error))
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
    tray: tray::Tray,
    performance: gtk::Box,
    sound: gtk::Box,
    main_page: Cell<bool>,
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
    fn hide(&self) {
        shortcuts::cancel();
        self.window.hide();
        self.backdrop.hide();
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
            cmd,
            self.options.borrow().clone(),
            self.selection.borrow().clone(),
            None,
        ));
    }
    fn toggle(&self) {
        self.send(if self.window.is_visible() {
            Request::Close
        } else {
            Request::Open
        })
    }
    fn message(&self, text: &str) {
        if self.window.is_visible() {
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
                    "record" => self.send(Request::Record),
                    "pause" => self.send(Request::Pause),
                    "save" => self.send(Request::QuickSave),
                    "status" => {
                        let s = self.state.borrow();
                        response=serde_json::json!({"running":true,"visible":self.window.is_visible(),"replay":s.replay,
                            "recording":s.recording,"held_seconds":s.frozen.duration.min(60.)}).to_string();
                    }
                    "lock" => {
                        self.cancel_shot();
                        self.hide();
                        self.state.replace(State::default());
                        self.notice.set_text("");
                        let _ = self.worker.send((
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
            Event::Updated(next, error) => {
                self.tray.update(next.recording, next.replay);
                let visible = next.visible;
                performance::suppress(
                    next.replay || next.recording_display || self.shot.borrow().is_some(),
                );
                if visible {
                    self.selection.replace(next.sources.selected.clone());
                }
                self.state.replace(*next);
                if visible {
                    self.home();
                    if !self.window.is_visible() {
                        self.backdrop.show_all();
                        self.window.show_all();
                    }
                } else {
                    self.hide()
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
fn daemon() -> Result<()> {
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
    let _style = ui::foundation::initialize(&window, "");
    let backdrop = layer("kanso-media-backdrop", true);
    backdrop.set_accept_focus(false);
    backdrop.add_events(gdk::EventMask::BUTTON_PRESS_MASK);
    backdrop.connect_button_press_event(|_, _| {
        app(|a| a.send(Request::Close));
        glib::Propagation::Stop
    });
    for surface in [&window, &backdrop] {
        let w = window.downgrade();
        let b = backdrop.downgrade();
        surface.connect_size_allocate(move |_, _| {
            let (Some(window), Some(backdrop)) = (w.upgrade(), b.upgrade()) else {
                return;
            };
            let (bw, bh) = (backdrop.allocated_width(), backdrop.allocated_height());
            let (ww, wh) = (window.allocated_width(), window.allocated_height());
            let region =
                gtk::cairo::Region::create_rectangle(&gtk::cairo::RectangleInt::new(0, 0, bw, bh));
            let _ = region.subtract_rectangle(&gtk::cairo::RectangleInt::new(
                (bw - ww) / 2,
                (bh - wh) / 2,
                ww,
                wh,
            ));
            backdrop.input_shape_combine_region(Some(&region));
        });
    }
    let frame = ui::styled(ui::column(0), "kanso-extruded floating");
    let content = ui::styled(ui::column(10), "ku-prompt-body");
    let body = ui::column(12);
    let hint = ui::label(&shortcuts::hint(), "kanso-caption ku-muted");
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
            tray,
            performance: performance::panel(),
            sound: sound::panel(),
            main_page: Cell::new(true),
            state: RefCell::default(),
            options: RefCell::new(Options::read()),
            shot: RefCell::default(),
            selection: RefCell::default(),
            worker: tasks,
            tx,
        });
    });
    glib::MainContext::default().spawn_local(async move {
        while let Ok(e) = events.recv().await {
            app(|a| a.event(e))
        }
    });
    gtk::main();
    Ok(())
}
