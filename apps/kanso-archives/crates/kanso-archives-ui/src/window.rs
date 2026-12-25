use crate::{browser, forms, Job};
use anyhow::Result;
use gtk::{gdk, glib, prelude::*};
use kanso_ui::{self as ui, Action};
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

pub type App = Rc<Window>;
pub struct Window {
    pub exports: std::cell::RefCell<Vec<crate::engine::Export>>,
    pub win: gtk::Window,
    pub page: gtk::Box,
    pub info: gtk::Label,
    pub status: gtk::Label,
    pub bar: gtk::ProgressBar,
    pub stop: gtk::Button,
    pub busy: Cell<bool>,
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
        let bar = ui::styled(gtk::ProgressBar::new(), "ku-progress");
        let stop = ui::button("Cancel", Action::Secondary);
        let foot = ui::row();
        let text = ui::column(4);
        text.add(&info);
        text.add(&status);
        foot.pack_start(&text, true, true, 0);
        foot.add(&stop);
        body.add(&bar);
        body.add(&foot);
        let app = Rc::new(Self {
            exports: Default::default(),
            win,
            page,
            info,
            status,
            bar,
            stop,
            busy: Cell::new(false),
            cancel: Default::default(),
            closing: Cell::new(false),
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
        app.win.connect_key_press_event(move |w, e| {
            if e.keyval() == gdk::keys::constants::Escape {
                if let Some(app) = weak.upgrade().filter(|app| app.busy.get()) {
                    app.stop.emit_clicked()
                } else {
                    w.close()
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        app
    }
    pub fn reset(&self, title: &str, large: bool) {
        for child in self.page.children() {
            self.page.remove(&child);
        }
        self.win.set_title(title);
        self.win.set_resizable(large);
        self.page.set_width_request(if large { -1 } else { 532 });
        self.win
            .set_default_size(if large { 840 } else { -1 }, if large { 520 } else { -1 });
        if large {
            self.win.resize(840, 520);
        }
        self.bar.set_opacity(0.);
        self.info.set_text("");
        self.message("");
    }
    pub fn show(&self) {
        self.win.show_all();
        self.stop.set_visible(self.busy.get());
    }
    pub fn message(&self, s: &str) {
        self.status.set_text(s);
        self.status.set_tooltip_text(Some(s));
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
        self.page.set_sensitive(false);
        self.stop.show();
        self.bar.set_fraction(0.);
        self.message(title);
        let progress = Arc::new(Mutex::new(None));
        let update = progress.clone();
        let cancel = self.cancel.clone();
        let worker = std::thread::spawn(move || {
            let mut job = Job::default();
            job.cancel = cancel;
            job.progress = Box::new(move |name, n, total| {
                *update.lock().unwrap() = Some((name.to_owned(), n, total))
            });
            task(&mut job)
        });
        let app = self.clone();
        let start = Instant::now();
        let mut finish = Some((worker, done));
        glib::timeout_add_local(Duration::from_millis(60), move || {
            if !finish.as_ref().unwrap().0.is_finished() {
                if let Some((name, n, total)) = progress.lock().unwrap().take() {
                    let speed = (n as f64 / start.elapsed().as_secs_f64()) as u64;
                    let eta = if total > n && speed > 0 {
                        format!(" • {} s left", (total - n) / speed)
                    } else {
                        String::new()
                    };
                    if total > 0 {
                        app.bar.set_fraction((n as f64 / total as f64).min(1.))
                    } else {
                        app.bar.pulse()
                    }
                    app.message(&format!(
                        "{name}   •   {}   •   {}/s{eta}",
                        size(n),
                        size(speed)
                    ));
                } else {
                    app.bar.pulse()
                }
                return glib::ControlFlow::Continue;
            }
            let (worker, done) = finish.take().unwrap();
            app.page.set_sensitive(true);
            app.stop.hide();
            app.busy.set(false);
            let result = worker.join();
            if app.closing.get() {
                app.win.close();
                return glib::ControlFlow::Break;
            }
            app.bar.set_fraction(0.);
            app.bar.set_opacity(0.);
            match result {
                Ok(Ok(value)) => {
                    app.message("");
                    done(&app, value);
                }
                Ok(Err(err)) => app.message(&format!("{err:#}")),
                Err(_) => app.message("The archive worker stopped unexpectedly."),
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
    let _style = ui::foundation::initialize(&app.win, "");
    app.win.connect_destroy(|_| gtk::main_quit());
    match mode {
        "--compress" => forms::create(&app, paths.remove(0), paths),
        "--extract-to" | "--extract-here" => forms::extract(
            &app,
            paths.remove(0),
            paths,
            vec![],
            String::new(),
            mode == "--extract-here",
        ),
        _ => browser::open(&app, paths.pop(), String::new()),
    }
    gtk::main();
    app.exports.borrow_mut().clear();
    Ok(())
}
