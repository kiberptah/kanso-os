use crate::{browser, forms, Job};
use anyhow::{Context, Result};
use gtk::{gdk, glib, prelude::*};
use kanso_taskbar::{Activity, State};
use kanso_ui::{self as ui, Action};
use std::sync::mpsc;
use std::{
    cell::Cell,
    path::PathBuf,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

pub const STYLE: &str = "
    label.archive-space-warning { color: @kanso_urgent; }
    .thunar .location-bar.archive-path { border: none; padding: 0; box-shadow: none; }
    popover.archive-info, popover.archive-info:backdrop {
        background-color: alpha(@kanso_bg_popover, 2);
        background-image: none;
    }
";

pub type App = Rc<Window>;
pub struct Window {
    pub exports: std::cell::RefCell<Vec<crate::engine::Export>>,
    pub win: gtk::Window,
    body: gtk::Box,
    foot: gtk::Box,
    text: gtk::Box,
    actions: glib::WeakRef<gtk::Box>,
    pub page: gtk::Box,
    pub info: gtk::Label,
    pub status: gtk::Label,
    pub bar: gtk::ProgressBar,
    pub stop: gtk::Button,
    pub search: glib::WeakRef<gtk::ToggleButton>,
    pub busy: Cell<bool>,
    pause: gtk::Button,
    paused: Arc<AtomicBool>,
    activity: Activity,
    cancel: Arc<AtomicBool>,
    closing: Cell<bool>,
}
pub fn short(text: &str) -> gtk::Label {
    let label = ui::supporting(text);
    label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    label.set_width_chars(12);
    label.set_hexpand(true);
    label
}
pub fn size(n: u64) -> String {
    glib::format_size(n).to_string()
}
pub fn action(label: &str, role: Action, cb: impl Fn() + 'static) -> gtk::Button {
    let b = ui::button(label, role);
    b.connect_clicked(move |_| cb());
    b
}
impl Window {
    pub fn new() -> App {
        let win = gtk::Window::new(gtk::WindowType::Toplevel);
        win.set_icon_name(Some("package-x-generic"));
        let overlay = gtk::Overlay::new();
        win.add(&overlay);
        let body = ui::column(ui::GAP);
        body.set_border_width(ui::SECTION as u32);
        overlay.add(&body);
        let page = ui::column(ui::GAP);
        body.pack_start(&page, true, true, 0);
        let info = short("");
        let status = short("");
        // The footer must not negotiate a new width for each progress path.
        for label in [&info, &status] {
            label.set_max_width_chars(12);
            label.set_single_line_mode(true);
        }
        let bar = ui::styled(gtk::ProgressBar::new(), "ku-progress");
        let stop = ui::button("Cancel", Action::Secondary);
        let foot = ui::row();
        let text = ui::column(4);
        text.add(&info);
        text.add(&status);
        foot.pack_start(&text, true, true, 0);
        let pause = ui::button("Pause", Action::Secondary);
        let height = gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical);
        height.add_widget(&text);
        height.add_widget(&pause);
        height.add_widget(&stop);
        foot.add(&pause);
        foot.add(&stop);
        body.add(&bar);
        body.add(&foot);
        let app = Rc::new(Self {
            exports: Default::default(),
            win,
            body,
            foot,
            text,
            actions: Default::default(),
            page,
            info,
            status,
            bar,
            stop,
            pause,
            paused: Default::default(),
            activity: Activity::new("kanso-archives"),
            search: Default::default(),
            busy: Cell::new(false),
            cancel: Default::default(),
            closing: Cell::new(false),
        });
        let paused = app.paused.clone();
        app.pause.connect_clicked(move |button| {
            let resume = paused.fetch_xor(true, Ordering::Relaxed);
            button.set_label(if resume { "Pause" } else { "Resume" });
        });
        let cancel = app.cancel.clone();
        app.stop
            .connect_clicked(move |_| cancel.store(true, Ordering::Relaxed));
        let weak = Rc::downgrade(&app);
        app.win.connect_delete_event(move |_, _| {
            if let Some(app) = weak.upgrade().filter(|app| app.busy.get()) {
                app.closing.set(true);
                app.cancel.store(true, Ordering::Relaxed);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(&app);
        app.win.connect_button_press_event(move |_, event| {
            // Clicks on unused window space bypass the list's button handler.
            if event.button() == 1
                && gtk::current_event()
                    .and_then(|mut e| gtk::event_widget(&mut e))
                    .is_some_and(|w| w.is::<gtk::Window>())
            {
                if let Some(toggle) = weak.upgrade().and_then(|a| a.search.upgrade()) {
                    toggle.set_active(false);
                }
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(&app);
        app.win.connect_key_press_event(move |w, e| {
            if e.keyval() == gdk::keys::constants::Escape {
                if let Some(app) = weak.upgrade().filter(|app| app.busy.get()) {
                    app.stop.emit_clicked()
                } else if let Some(toggle) = weak
                    .upgrade()
                    .and_then(|a| a.search.upgrade())
                    .filter(|b| b.is_active())
                {
                    toggle.set_active(false);
                } else {
                    w.close()
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        app
    }
    // Extraction shares one bottom row between the form and job controls.
    pub fn extraction_actions(&self, row: &gtk::Box) {
        self.page.remove(row);
        self.foot.pack_end(row, false, false, 0);
        self.actions.set(Some(row));
        self.body.remove(&self.bar);
        self.text.pack_start(&self.bar, false, false, 0);
        self.text.reorder_child(&self.bar, 0);
        self.update_footer();
    }
    pub fn reset(&self, title: &str, large: bool) {
        if let Some(row) = self.actions.upgrade() {
            self.actions.set(None);
            self.foot.remove(&row);
            self.text.remove(&self.bar);
            self.body.add(&self.bar);
            self.body.reorder_child(&self.bar, 1);
        }
        self.search.set(None);
        self.body
            .set_border_width(if large { ui::GAP } else { ui::SECTION } as u32);
        self.page
            .set_spacing(if large { ui::GAP / 2 } else { ui::GAP });
        for child in self.page.children() {
            self.page.remove(&child);
        }
        self.win.set_title(title);
        self.win.set_resizable(large);
        self.page.set_width_request(if large { -1 } else { 532 });
        self.win
            .set_default_size(if large { 840 } else { -1 }, if large { 520 } else { -1 });
        if large {
            let [w, h, ..] = geometry();
            self.win.resize(w, h);
        }
        self.bar.set_opacity(0.);
        self.info.set_text("");
        self.message("");
    }
    pub fn show(&self) {
        self.win.show_all();
        self.update_footer();
        self.stop.set_visible(self.busy.get());
        self.pause.set_visible(self.busy.get());
    }
    fn update_footer(&self) {
        if let Some(row) = self.actions.upgrade() {
            let busy = self.busy.get();
            row.set_visible(!busy);
            self.info.set_visible(!busy);
            self.bar.set_visible(busy);
            self.foot.show();
            return;
        }
        let browser = self.search.upgrade().is_some();
        self.info.set_visible(!browser);
        self.bar.set_visible(!browser || self.busy.get());
        self.foot
            .set_visible(!browser || self.busy.get() || !self.status.text().is_empty());
    }
    pub fn message(&self, s: &str) {
        self.status.set_text(s);
        self.status.set_tooltip_text(Some(s));
        self.update_footer();
    }
    pub fn run<T: Send + 'static>(
        self: &App,
        title: &str,
        task: impl FnOnce(&mut Job) -> Result<T> + Send + 'static,
        done: impl FnOnce(&App, T) + 'static,
    ) {
        if self.busy.replace(true) {
            return;
        }
        self.bar.set_opacity(1.);
        self.cancel.store(false, Ordering::Relaxed);
        let focus = self.win.focused_widget().map(|w| w.downgrade());
        self.page.set_sensitive(false);
        self.stop.show();
        self.pause.set_label("Pause");
        self.paused.store(false, Ordering::Relaxed);
        self.pause.show();
        self.activity.set(State::Busy);
        self.bar.set_fraction(0.);
        self.message(title);
        let progress = Arc::new(Mutex::new(None));
        let update = progress.clone();
        let cancel = self.cancel.clone();
        let paused = self.paused.clone();
        let (send, questions) = mpsc::channel();
        let root = glib::user_runtime_dir();
        let worker = std::thread::spawn(move || {
            let mut job = Job::default();
            job.cancel = cancel.clone();
            job.paused = paused;
            job.resolve = Some(Box::new(move |path, replace| {
                let (reply, rx) = mpsc::channel();
                send.send(crate::conflict::Question {
                    path: path.to_owned(),
                    proposed: crate::engine::suggested_extraction(path)?,
                    replace,
                    reply,
                })
                .context("Window closed")?;
                loop {
                    match rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(answer) => return Ok(answer),
                        Err(mpsc::RecvTimeoutError::Timeout) if !cancel.load(Ordering::Relaxed) => {
                            continue
                        }
                        _ => anyhow::bail!("Cancelled"),
                    }
                }
            }));
            job.progress = Box::new(move |name, n, total| {
                *update.lock().unwrap() = Some((name.to_owned(), n, total))
            });
            let _slot = crate::queue::enter(&root, &job)?;
            task(&mut job)
        });
        let app = self.clone();
        let start = Instant::now();
        let description = title.trim_end_matches('…').to_owned();
        let mut finish = Some((worker, done));
        glib::timeout_add_local(Duration::from_millis(60), move || {
            if !finish.as_ref().unwrap().0.is_finished() {
                if let Ok(question) = questions.try_recv() {
                    crate::conflict::ask(&app, question)
                }
                if app.paused.load(Ordering::Relaxed) {
                    app.message("Paused");
                    return glib::ControlFlow::Continue;
                }
                if let Some((name, n, total)) = progress.lock().unwrap().take() {
                    let speed = (n as f64 / start.elapsed().as_secs_f64()) as u64;
                    let eta = if total > n && speed > 0 {
                        format!(" • {} s left", (total - n) / speed)
                    } else {
                        String::new()
                    };
                    if total > 0 {
                        let fraction = (n as f64 / total as f64).min(1.);
                        app.activity.set(State::Progress(fraction));
                        app.bar.set_fraction(fraction)
                    } else {
                        app.bar.pulse()
                    }
                    if n == 0 {
                        app.message(&name)
                    } else {
                        app.message(&format!(
                            "{name}   •   {}   •   {}/s{eta}",
                            size(n),
                            size(speed)
                        ));
                    }
                } else {
                    app.bar.pulse()
                }
                return glib::ControlFlow::Continue;
            }
            let (worker, done) = finish.take().unwrap();
            app.page.set_sensitive(true);
            if let Some(widget) = focus
                .as_ref()
                .and_then(|w| w.upgrade())
                .filter(|w| w.is_sensitive())
            {
                widget.grab_focus();
            }
            app.stop.hide();
            app.pause.hide();
            app.busy.set(false);
            app.update_footer();
            let result = worker.join();
            if app.closing.get() {
                app.win.close();
                return glib::ControlFlow::Break;
            }
            app.bar.set_fraction(0.);
            app.bar.set_opacity(0.);
            let success = matches!(result, Ok(Ok(_)));
            let cancelled = app.cancel.load(Ordering::Relaxed);
            app.activity.set(if cancelled {
                State::Idle
            } else if success {
                State::Success
            } else {
                State::Error
            });
            let background = !app.win.is_active() && !cancelled;
            if background
                && !matches!(
                    description.as_str(),
                    "Measuring selection" | "Reading archive" | "Preparing files"
                )
            {
                let status = if success { "finished" } else { "failed" };
                let text = format!("{description} • {status}");
                if let Ok(mut child) = std::process::Command::new("notify-send")
                    .args([
                        "-a",
                        "Kanso Archives",
                        "-i",
                        "package-x-generic",
                        "Kanso Archives",
                        &text,
                    ])
                    .spawn()
                {
                    std::thread::spawn(move || child.wait());
                }
            }
            match result {
                Ok(Ok(value)) => {
                    app.message("");
                    done(&app, value);
                }
                Ok(Err(err)) if forms::space_warning(&app, &err) => {}
                Ok(Err(err)) => {
                    let detail = format!("{err:#}");
                    let lower = detail.to_lowercase();
                    let hint = if lower.contains("password") || lower.contains("encrypted") {
                        "Check the password and retry. "
                    } else if lower.contains("permission denied") {
                        "Choose a writable folder or check access. "
                    } else if lower.contains("no space") {
                        "Free space or choose a different disk. "
                    } else if lower.contains("crc") || lower.contains("truncated") {
                        "Check for missing parts or download a fresh copy. "
                    } else {
                        ""
                    };
                    app.message(&format!("{hint}{detail}"));
                }
                Err(_) => app.message("The archive worker stopped unexpectedly."),
            }
            if !success && !app.win.is_visible() {
                app.show();
            }
            glib::ControlFlow::Break
        });
    }
}
pub fn drop_files(widget: &impl IsA<gtk::Widget>, accept: impl Fn(Vec<PathBuf>) + 'static) {
    widget.drag_dest_set(
        gtk::DestDefaults::ALL,
        &[gtk::TargetEntry::new(
            "text/uri-list",
            gtk::TargetFlags::OTHER_APP,
            1,
        )],
        gdk::DragAction::COPY,
    );
    widget.connect_drag_data_received(move |_, _, _, _, data, _, _| {
        let paths: Vec<_> = data
            .uris()
            .iter()
            .filter_map(|u| gtk::gio::File::for_uri(u).path())
            .collect();
        if !paths.is_empty() {
            accept(paths)
        }
    });
}
pub fn launch(mode: &str, mut paths: Vec<PathBuf>) -> Result<()> {
    ui::file_picker::enable_portal();
    glib::set_application_name("Kanso Archives");
    gtk::init()?;
    let app = Window::new();
    let _style = ui::foundation::initialize(&app.win, STYLE);
    app.win.connect_destroy(|_| gtk::main_quit());
    match mode {
        "--quick-zip" | "--quick-extract" | "--quick-test" => {
            forms::quick(&app, mode, paths.remove(0), paths)
        }
        "--compress" => forms::create(&app, paths.remove(0), paths),
        "--extract-to" | "--extract-here" => forms::extract(
            &app,
            paths.remove(0),
            paths,
            mode == "--extract-here",
            false,
        ),
        _ => browser::open(&app, paths.pop(), String::new()),
    }
    gtk::main();
    app.exports.borrow_mut().clear();
    Ok(())
}

fn state_file() -> PathBuf {
    glib::user_config_dir().join("kanso-archives/browser")
}
pub fn geometry() -> [i32; 6] {
    let mut values = [840, 520, 260, 105, 105, 150];
    if let Ok(data) = std::fs::read_to_string(state_file()) {
        for (i, n) in data.split_whitespace().take(6).enumerate() {
            if let Ok(n) = n.parse::<i32>() {
                values[i] = n.clamp(
                    [480, 300, 160, 90, 90, 145][i],
                    if i < 2 { 8192 } else { 2048 },
                )
            }
        }
    }
    values
}
pub fn remember(win: &gtk::Window, view: &gtk::TreeView) {
    let path = state_file();
    let (mut w, mut h) = win.size();
    if w < 480 || h < 300 || win.is_maximized() {
        [w, h, ..] = geometry();
    }
    let mut value = format!("{w} {h}");
    for col in view.columns() {
        let width = if col.expands() {
            col.fixed_width()
        } else {
            col.width()
        };
        value.push_str(&format!(" {width}"))
    }
    if std::fs::create_dir_all(path.parent().unwrap()).is_ok() {
        let _ = glib::file_set_contents(path, value.as_bytes());
    }
}
