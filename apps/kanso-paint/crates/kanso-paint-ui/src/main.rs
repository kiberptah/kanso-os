use gtk::{gdk, glib, prelude::*};
use kanso_paint_core::*;
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
};
mod canvas;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Move,
    Select,
    Wand,
    Crop,
    Brush,
    Pencil,
    Eraser,
    Fill,
    Gradient,
    Picker,
    Clone,
    Text,
    Shape,
    Line,
    Pan,
    Zoom,
}
#[derive(Clone)]
struct Options {
    tool: Tool,
    color: Color,
    secondary: Color,
    size: f64,
    hardness: f64,
    opacity: f64,
    tolerance: u8,
    contiguous: bool,
    merged: bool,
    snap: bool,
    smoothing: f64,
    shape: Shape,
    fill: bool,
    stroke: bool,
    radius: f64,
    line: Shape,
    radial: bool,
    region: usize,
    combine: usize,
}
struct App {
    canvas: gtk::DrawingArea,
    view: RefCell<canvas::View>,
    state: RefCell<State>,
    options: RefCell<Options>,
    status: gtk::Label,
    window: gtk::Window,
    bar: gtk::Box,
    controls: gtk::FlowBox,
    rail: gtk::Box,
    side: gtk::Box,
    layer_actions: gtk::Box,
    layer_menu: gtk::Menu,
    colors: gtk::Box,
    sidebar: gtk::Box,
    heading: gtk::Box,
    undo: gtk::Button,
    redo: gtk::Button,
    zoom: gtk::Button,
    pane: ku::Segmented,
    palette: RefCell<colors::PaletteUi>,
    tabs: RefCell<Vec<Tab>>,
    current: Cell<usize>,
    prefs: RefCell<Prefs>,
    filter_scope: ku::Segmented,
    collapsed: RefCell<std::collections::HashSet<usize>>,
    clipboard: RefCell<Option<ClipboardContent>>,
    drag: Cell<Option<(usize, Option<usize>)>>,
    notify: gtk::Label,
}
mod colors;
mod commands;
mod controls;
mod documents;
mod effects;
mod sidebar;
mod widgets;
use clap::Parser;
use commands::*;
use controls::*;
use documents::*;
use kanso_ui::{self as ku, Action};
use serde::{Deserialize, Serialize};
use widgets::*;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Prefs {
    opaque: bool,
    monochrome_tools: bool,
    no_snap: bool,
    no_recovery: bool,
}
impl Prefs {
    fn apply_appearance(&self, window: &gtk::Window) {
        let ctx = window.style_context();
        for (class, enabled) in [
            ("solid", self.opaque),
            ("paint-color-tools", !self.monochrome_tools),
        ] {
            if enabled {
                ctx.add_class(class);
            } else {
                ctx.remove_class(class);
            }
        }
    }
}
impl Default for Options {
    fn default() -> Self {
        Self {
            tool: Tool::Brush,
            color: [30, 45, 62, 255],
            secondary: [255; 4],
            size: 8.,
            hardness: 0.9,
            opacity: 1.,
            tolerance: 30,
            contiguous: true,
            merged: true,
            snap: true,
            smoothing: 0.25,
            shape: Shape::Rectangle,
            fill: true,
            stroke: false,
            radius: 8.,
            line: Shape::Line,
            radial: false,
            region: 0,
            combine: 0,
        }
    }
}
#[derive(Parser)]
#[command(version, about = "Draw, annotate and edit images in Kanso Paint")]
struct Args {
    file: Option<PathBuf>,
    /// Check rendering and native project persistence without a display
    #[arg(long)]
    check: bool,
    /// Inspect a document without editing or initializing GTK
    #[arg(long)]
    dry_run: bool,
}
fn main() -> std::process::ExitCode {
    ku::file_picker::enable_portal();
    match run(Args::parse()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kanso-paint: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
fn run(args: Args) -> Result<(), String> {
    let initial = args.file.as_deref().map(files::load).transpose();
    if args.check || args.dry_run {
        let doc = initial?.unwrap_or_else(|| Document::new(64, 64));
        if args.check {
            let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
            let saved = files::save(
                &doc,
                &dir.path().join("check.kpaint"),
                files::WriteMode::New,
            )?;
            if doc != files::load(&saved)? || render(&doc).dimensions() != (doc.width, doc.height) {
                return Err("Project round trip failed".into());
            }
        }
        println!(
            "{} × {} pixels, {} layers",
            doc.width,
            doc.height,
            doc.layers.len()
        );
        return Ok(());
    }
    glib::set_prgname(Some("kanso-paint"));
    glib::set_application_name("Kanso Paint");
    gtk::init().map_err(|e| e.to_string())?;
    let (doc, path, problem) = match initial {
        Ok(Some(doc)) => (doc, args.file, None),
        other => (blank(1024, 768, false), None, other.err()),
    };
    let (app, _style) = workspace(doc, path);
    if let Some(e) = problem {
        error(&app, &e)
    }
    recovery(&app);
    gtk::main();
    Ok(())
}
fn workspace(doc: Document, path: Option<PathBuf>) -> (Rc<App>, ku::foundation::LiveStyle) {
    let win = ku::styled(gtk::Window::new(gtk::WindowType::Toplevel), "paint-window");
    win.set_default_size(1200, 790);
    win.set_icon_name(Some("kanso-paint"));
    if let Some(v) = GtkWindowExt::screen(&win).and_then(|s| s.rgba_visual()) {
        win.set_visual(Some(&v));
    }
    let style = ku::foundation::initialize(&win, include_str!("paint.css"));
    let prefs = std::fs::read(pref_path())
        .ok()
        .and_then(|b| serde_json::from_slice::<Prefs>(&b).ok())
        .unwrap_or_default();
    prefs.apply_appearance(&win);
    let state = State::new(doc);
    let tab = Tab::new(state.clone(), path);
    let app = Rc::new(App {
        window: win,
        state: RefCell::new(state),
        tabs: RefCell::new(vec![tab]),
        current: Cell::new(0),
        view: RefCell::default(),
        options: RefCell::new(Options {
            snap: !prefs.no_snap,
            ..Default::default()
        }),
        prefs: RefCell::new(prefs),
        palette: RefCell::default(),
        canvas: gtk::DrawingArea::new(),
        bar: row(6),
        heading: row(4),
        controls: gtk::FlowBox::new(),
        rail: ku::column(1),
        sidebar: ku::column(8),
        colors: ku::column(6),
        side: ku::column(6),
        layer_actions: row(3),
        layer_menu: ku::context_menu(),
        pane: ku::segmented(&["Layers", "Filters", "History"], 0).compact(),
        status: ku::label("", "kanso-caption"),
        notify: ku::label("", "kanso-caption"),
        undo: ku::icon_button("edit-undo-symbolic", "Undo (Ctrl+Z)"),
        redo: ku::icon_button("edit-redo-symbolic", "Redo (Ctrl+Shift+Z or Ctrl+Y)"),
        zoom: ku::button("100%", Action::Quiet),
        filter_scope: ku::segmented(&["Layer", "Whole image"], 0).compact(),
        collapsed: RefCell::default(),
        clipboard: RefCell::default(),
        drag: Cell::new(None),
    });
    compose(&app);
    app.window.show_all();
    canvas::fit(&app);
    refresh(&app);
    app.canvas.grab_focus();
    (app, style)
}
fn compose(a: &Rc<App>) {
    let overlay = gtk::Overlay::new();
    a.window.add(&overlay);
    let layout = ku::column(6);
    layout.set_margin_start(10);
    layout.set_margin_end(10);
    layout.set_margin_top(4);
    layout.set_margin_bottom(8);
    overlay.add(&layout);
    layout.add(&a.bar);
    a.bar.add(&icon(
        a,
        "open-menu-symbolic",
        "Commands and shortcuts",
        commands::menu,
    ));
    a.bar.add(&icon(
        a,
        "document-new-symbolic",
        "New image (Ctrl+N)",
        new_image,
    ));
    a.bar
        .add(&icon(a, "document-open-symbolic", "Open (Ctrl+O)", open));
    for (b, delta) in [(&a.undo, -1), (&a.redo, 1)] {
        let app = a.clone();
        b.connect_clicked(move |_| undo(&app, delta));
        a.bar.add(b)
    }
    a.bar.set_valign(gtk::Align::Center);
    let tabs = scroll(&a.heading, true);

    a.bar.pack_start(&tabs, true, true, 0);
    a.bar.add(&button(a, "Save", Action::Secondary, |a| {
        save(a, false);
    }));
    a.bar.add(&button(a, "Export", Action::Primary, export));
    a.bar.add(&icon(
        a,
        "preferences-system-symbolic",
        "Paint settings",
        settings,
    ));
    a.bar.add(&icon(
        a,
        "sidebar-show-right-symbolic",
        "Toggle sidebar (F9)",
        toggle_side,
    ));
    for w in a.bar.children() {
        if w.is::<gtk::Button>() {
            w.style_context().add_class("ku-compact");
            w.set_valign(gtk::Align::Center);
        }
    }
    let work = row(10);
    layout.pack_start(&work, true, true, 0);
    let rail = scroll(&a.rail, false);
    rail.set_min_content_width(56);
    rail.style_context().add_class("paint-panel");
    work.add(&rail);
    a.rail.set_halign(gtk::Align::Center);
    a.rail.set_border_width(3);
    let center = ku::column(8);
    let top = &a.controls;
    top.set_selection_mode(gtk::SelectionMode::None);
    top.set_min_children_per_line(1);
    top.set_column_spacing(12);
    top.set_margin_start(12);
    top.set_margin_end(12);
    top.set_margin_top(4);
    top.set_margin_bottom(4);
    top.set_row_spacing(4);
    top.set_halign(gtk::Align::Start);
    top.style_context().add_class("paint-tools");
    let strip = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    ku::style_scroll(&strip);
    strip.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
    strip.style_context().add_class("paint-panel");
    strip.style_context().add_class("paint-scroll");
    strip.add(top);
    let controls = top.clone();
    strip.connect_size_allocate(move |_, bounds| controls::fit_strip(&controls, bounds.width()));
    center.add(&strip);
    a.canvas.set_size_request(270, 220);
    a.canvas.set_can_focus(true);
    center.pack_start(&a.canvas, true, true, 0);
    let foot = row(4);
    let info = row(16);
    foot.pack_start(&info, true, true, 0);
    info.set_valign(gtk::Align::Center);
    info.connect_size_allocate(|info, bounds| {
        let em = info.create_pango_layout(Some("0")).pixel_size().0;
        let stacked = bounds.width() < 48 * em;
        let direction = if stacked {
            gtk::Orientation::Vertical
        } else {
            gtk::Orientation::Horizontal
        };
        if info.orientation() != direction {
            info.set_orientation(direction);
            info.set_spacing(if stacked { 0 } else { 16 });
        }
    });
    for l in [&a.status, &a.notify] {
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
        l.set_width_chars(4);
        l.set_single_line_mode(true);
        l.connect_label_notify(|l| l.set_tooltip_text(Some(&l.text())));
        info.pack_start(l, true, true, 0)
    }
    foot.add(&icon(a, "zoom-out-symbolic", "Zoom out", |a| {
        canvas::zoom(a, 0.8)
    }));
    {
        let a = a.clone();
        let z = a.zoom.clone();
        z.connect_clicked(move |_| canvas::zoom(&a, 0.));
    }
    // Keep the neighboring zoom controls in place as the percentage changes.
    a.zoom.connect_style_updated(|button| {
        let text = button.create_pango_layout(Some("88888%")).pixel_size().0;
        let padding = button.style_context().padding(gtk::StateFlags::NORMAL);
        button.set_width_request(text + i32::from(padding.left + padding.right) + 8);
    });
    a.zoom.set_tooltip_text(Some("Actual size (Ctrl+1)"));
    foot.add(&a.zoom);
    foot.add(&icon(a, "zoom-in-symbolic", "Zoom in", |a| {
        canvas::zoom(a, 1.25)
    }));
    foot.add(&icon(
        a,
        "zoom-fit-best-symbolic",
        "Fit image (Ctrl+0)",
        |a| {
            canvas::fit(a);
            refresh(a)
        },
    ));
    center.add(&foot);
    let split = gtk::Paned::new(gtk::Orientation::Horizontal);
    split.style_context().add_class("paint-workspace");
    split.set_wide_handle(true);
    split.pack1(&center, true, false);
    split.pack2(&a.sidebar, false, false);
    work.pack_start(&split, true, true, 0);
    // Leave room for both the blend row and filter controls in every pane.
    a.sidebar.connect_style_updated(|sidebar| {
        let em = sidebar.create_pango_layout(Some("M")).pixel_size().0;
        sidebar.set_width_request((200 + 9 * em).max(304));
    });
    panel(&a.colors);
    a.sidebar.add(&a.colors);
    colors::build(a);
    let drawer = ku::column(8);
    panel(&drawer);
    a.sidebar.pack_start(&drawer, true, true, 0);
    drawer.add(a.pane.widget());
    // Keep the sliding face mapped when the stack or its target changes.
    drawer.add(a.filter_scope.widget());
    let weak = Rc::downgrade(a);
    a.filter_scope.connect_changed(move |_| {
        if let Some(a) = weak.upgrade() {
            sidebar::rebuild(&a);
        }
    });
    let list = scroll(&a.side, false);
    list.set_min_content_height(140);
    drawer.pack_start(&list, true, true, 0);
    a.layer_actions.set_homogeneous(true);
    for (name, tip, action) in sidebar::ACTIONS {
        a.layer_actions.add(&icon(a, name, tip, *action))
    }
    append_commands(a, &a.layer_menu, sidebar::LAYER_CMDS);
    a.layer_actions.add(&ku::icon_menu_button(
        "view-more-symbolic",
        "Layer actions",
        &a.layer_menu,
    ));
    drawer.add(&a.layer_actions);
    {
        let b = a.clone();
        a.pane.connect_changed(move |_| sidebar::rebuild(&b));
    }
    canvas::connect(a);
    connect_keys(a);
    let b = a.clone();
    a.window.connect_delete_event(move |_, _| {
        if close_all(&b) {
            gtk::main_quit();
            glib::Propagation::Proceed
        } else {
            glib::Propagation::Stop
        }
    });
}
fn panel(b: &gtk::Box) {
    b.style_context().add_class("paint-panel");
    b.style_context().add_class("paint-inspector");
    b.set_border_width(2);
}
fn toggle_side(a: &Rc<App>) {
    a.sidebar.set_visible(!a.sidebar.is_visible())
}
fn refresh(a: &Rc<App>) {
    canvas::invalidate(a);
    titles(a);
    a.zoom.set_label(&format!("{}%", canvas::percent(a)));
    let s = a.state.borrow();
    a.notify.set_text(&format!(
        "{} × {} px  ·  {}",
        s.doc.width,
        s.doc.height,
        s.object().map_or(&s.layer().name, |o| &o.name)
    ));
    drop(s);
    controls::rebuild(a);
    colors::sync(a);
    sidebar::rebuild(a);
}
fn commit(a: &Rc<App>, label: &str) {
    record(a, label);
    refresh(a);
}
fn record(a: &Rc<App>, label: &str) {
    let validation = files::validate_project(&a.state.borrow().doc);
    if let Err(message) = validation {
        let previous = a.tabs.borrow()[a.current.get()]
            .history
            .current()
            .state
            .clone();
        a.state.replace(previous);
        refresh(a);
        error(a, &format!("Edit cancelled. {message}"));
        return;
    }
    let mut tabs = a.tabs.borrow_mut();
    let history = &mut tabs[a.current.get()].history;
    let state = a.state.borrow();
    if history.current().state.doc.layers.len() != state.doc.layers.len() {
        a.collapsed.borrow_mut().clear();
    }
    history.record(&state, label);
}
fn edit(a: &Rc<App>, label: &str, f: impl FnOnce(&mut State)) {
    f(&mut a.state.borrow_mut());
    commit(a, label);
}
fn undo(a: &Rc<App>, delta: isize) {
    if canvas::cancel(a) {
        return;
    }
    let target = a.tabs.borrow()[a.current.get()]
        .history
        .cursor
        .checked_add_signed(delta);
    if let Some(i) = target {
        jump(a, i)
    }
}
fn jump(a: &Rc<App>, index: usize) {
    let state = a.tabs.borrow_mut()[a.current.get()].history.jump(index);
    if let Some(s) = state {
        a.state.replace(s);
        a.collapsed.borrow_mut().clear();
        refresh(a);
    }
}
#[cfg(test)]
mod tests;
