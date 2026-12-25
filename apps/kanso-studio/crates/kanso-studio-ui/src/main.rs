mod calendar;
mod content;
mod dialogs;
mod feedback;
mod floating;
mod focus;
mod gradients;
mod indicators;
mod layouts;
mod menus;
mod navigation;
mod pages;
mod progress;
mod segments;
mod selectors;
mod settings;
mod sliders;
mod specialized;
mod storage;
mod switches;
mod tabs;
mod toggles;
mod windows;

use clap::Parser;
use gtk::prelude::*;
use gtk::{gdk, gio, glib, Box, CssProvider, Settings, StyleContext};
use kanso_studio_core::{check, Mode, Sources};
#[cfg(test)]
use kanso_ui::focus::configure_focus;
use kanso_ui::focus::end_edit;
use kanso_ui::*;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

#[cfg(test)]
pub(crate) fn find<T: IsA<gtk::Widget>>(root: &gtk::Widget) -> Vec<T> {
    let mut items = Vec::new();
    if let Ok(item) = root.clone().downcast::<T>() {
        items.push(item);
    }
    if let Some(container) = root.downcast_ref::<gtk::Container>() {
        for child in container.children() {
            items.extend(find::<T>(&child));
        }
    }
    items
}

const STUDIO: &str = include_str!("studio.css");
type Page = (&'static str, &'static str, &'static str);
const SECTIONS: &[(&str, &[Page])] = &[
    (
        "Production",
        &[
            (
                "foundations",
                "preferences-desktop-theme-symbolic",
                "Colors and spacing",
            ),
            ("materials", "view-grid-symbolic", "Materials"),
            ("type", "preferences-desktop-font-symbolic", "Typography"),
            ("buttons", "input-mouse-symbolic", "Buttons"),
            ("inputs", "input-keyboard-symbolic", "Inputs"),
            ("menu-reference", "open-menu-symbolic", "Menus"),
            ("selection", "edit-select-all-symbolic", "Selection"),
            ("progress", "process-working-symbolic", "Progress"),
            ("navigation", "go-next-symbolic", "Tabs and segments"),
            ("scrolling", "view-list-symbolic", "Scrolling"),
            ("floating", "view-restore-symbolic", "Floating surfaces"),
            ("dialogs", "dialog-question-symbolic", "Dialogs"),
        ],
    ),
    (
        "Examples",
        &[
            ("sound", "audio-volume-high-symbolic", "Sound"),
            (
                "examples",
                "preferences-system-symbolic",
                "Settings examples",
            ),
            ("layouts", "window-restore-symbolic", "Button layouts"),
            (
                "specialized",
                "appointment-new-symbolic",
                "Specialized inputs",
            ),
            ("content", "folder-symbolic", "Content and organization"),
            ("windows", "focus-windows-symbolic", "Window-level elements"),
            (
                "feedback",
                "preferences-system-notifications-symbolic",
                "Feedback and notifications",
            ),
            ("overlays", "view-more-horizontal-symbolic", "Overlays"),
        ],
    ),
    (
        "Experiments",
        &[
            ("compare", "view-dual-symbolic", "Compare"),
            (
                "gradients",
                "preferences-desktop-appearance-symbolic",
                "Gradients",
            ),
            ("toggles", "view-pin-symbolic", "Toggle buttons"),
            ("switches", "object-select-symbolic", "Switches"),
            (
                "selectors",
                "checkbox-checked-symbolic",
                "Checkboxes & radios",
            ),
            ("sliders", "multimedia-equalizer-symbolic", "Sliders"),
            ("segments", "view-paged-symbolic", "Segmented controls"),
            ("menus", "open-menu-symbolic", "Menu variants"),
            ("storage", "drive-harddisk-symbolic", "Storage"),
            ("lab", "applications-development-symbolic", "CSS lab"),
        ],
    ),
];

fn pages() -> impl Iterator<Item = Page> {
    SECTIONS.iter().flat_map(|(_, group)| group.iter().copied())
}

#[derive(Parser)]
#[command(
    version,
    about = "Explore the Kanso design system using simulated data"
)]
struct Args {
    #[arg(long, default_value="sound", value_parser=clap::builder::PossibleValuesParser::new(pages().map(|p| p.0)))]
    page: String,
    #[arg(long, value_parser=["dark", "light"])]
    mode: Option<String>,
    /// Watch an additional GTK3 stylesheet
    #[arg(long)]
    css: Option<PathBuf>,
    /// Validate theme inputs without opening a display
    #[arg(long, alias = "dry-run")]
    check: bool,
}

fn studio_css(mode: Mode) -> String {
    let (weight, selected, hover) = match mode {
        Mode::Light => (600, 0.36, 0.40),
        Mode::Dark => (500, 0.30, 0.34),
    };
    let components = kanso_ui::stylesheet(mode == Mode::Dark);
    let studio_overrides = match mode {
        Mode::Dark => include_str!("studio-dark.css"),
        Mode::Light => "",
    };
    format!(
        "{components}\n\
         @define-color studio_selected alpha(@kanso_accent, {selected});\n\
         @define-color studio_selected_hover alpha(@kanso_accent, {hover});\n\
         {STUDIO}\n{studio_overrides}\n\
         list.gradient-list.mist row:selected label.kanso-body, \
         list.gradient-list.mist row:selected label.kanso-body-lg {{ font-weight: {weight}; }}"
    )
}

#[derive(PartialEq)]
struct Stylesheet {
    text: String,
    file_start: usize,
    lab_start: usize,
}

struct Preview {
    sources: Sources,
    mode: Cell<Mode>,
    editor: gtk::TextBuffer,
    error: gtk::Label,
    provider: RefCell<Option<CssProvider>>,
    previous: RefCell<Option<Result<Stylesheet, String>>>,
}

impl Preview {
    fn new(sources: Sources, mode: Mode) -> Rc<Self> {
        let preview = Rc::new(Preview {
            sources,
            mode: Cell::new(mode),
            editor: gtk::TextBuffer::new(gtk::TextTagTable::NONE),
            provider: RefCell::new(None),
            previous: RefCell::new(None),
            error: label("", "kanso-body studio-error"),
        });
        preview.error.set_line_wrap(true);
        preview
            .error
            .set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
        preview.error.set_no_show_all(true);
        preview
    }

    fn watch(self: &Rc<Self>) -> Result<Vec<gio::FileMonitor>, String> {
        // File monitors survive editors that replace a file with an atomic rename.
        let mut monitors = Vec::new();
        let mut paths = Vec::new();
        for dir in [&self.sources.base, &self.sources.user] {
            for name in [
                "tokens-dark.css",
                "tokens-light.css",
                "typography.css",
                "extruded.css",
                "geometry.css",
            ] {
                paths.push(dir.join(name));
            }
        }
        paths.extend(self.sources.extra.iter().cloned());
        // A single save can generate several events, including an empty
        // intermediate file. Coalesce them with edits from the lab.
        let weak = Rc::downgrade(self);
        let pending = Rc::new(Cell::new(None::<glib::SourceId>));
        let queue_refresh = move || {
            if let Some(id) = pending.take() {
                id.remove();
            }
            let timer = pending.clone();
            let state = weak.clone();
            pending.replace(Some(glib::timeout_add_local_once(
                std::time::Duration::from_millis(220),
                move || {
                    timer.take();
                    if let Some(preview) = state.upgrade() {
                        preview.refresh();
                    }
                },
            )));
        };
        for path in paths {
            let monitor = gio::File::for_path(&path)
                .monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
                .map_err(|e| format!("Cannot watch {} — {e}", path.display()))?;
            let changed = queue_refresh.clone();
            monitor.connect_changed(move |_, _, _, _| changed());
            monitors.push(monitor);
        }
        self.editor.connect_changed(move |_| queue_refresh());
        Ok(monitors)
    }

    fn combined(&self, experiments: bool) -> Result<Stylesheet, String> {
        let theme = self.sources.theme(self.mode.get())?;
        let (extra, lab) = if experiments {
            let (start, end) = self.editor.bounds();
            (
                self.sources.extra_css()?,
                self.editor.text(&start, &end, false).unwrap_or_default(),
            )
        } else {
            Default::default()
        };
        let base = studio_css(self.mode.get());
        let css = format!("{base}\n{extra}\n{lab}");
        check(&theme, &css)?;
        // GTK reports zero-based lines in the complete stylesheet.
        let breaks = |s: &str| s.matches('\n').count();
        let file_start = breaks(&theme) + breaks(&base) + 2;
        Ok(Stylesheet {
            text: format!("{theme}\n{css}"),
            file_start,
            lab_start: file_start + breaks(&extra) + 1,
        })
    }

    fn apply(&self, css: &Stylesheet) -> Result<(), String> {
        let provider = CssProvider::new();
        let diagnostic = Rc::new(RefCell::new(None));
        let first = diagnostic.clone();
        let file = self.sources.extra.clone();
        let (file_start, lab_start) = (css.file_start, css.lab_start);
        let handler = provider.connect_parsing_error(move |_, section, error| {
            if first.borrow().is_some() || section.file().is_some() {
                return;
            }
            let line = section.end_line() as usize;
            let (source, offset) = if line >= lab_start {
                ("CSS lab".to_owned(), lab_start)
            } else if line >= file_start {
                let Some(path) = &file else { return };
                (path.display().to_string(), file_start)
            } else {
                return;
            };
            first.replace(Some(format!(
                "{source}, line {} — {}",
                line - offset + 1,
                error.message()
            )));
        });
        provider
            .load_from_data(css.text.as_bytes())
            .map_err(|e| diagnostic.take().unwrap_or_else(|| e.to_string()))?;
        provider.disconnect(handler);
        let screen = gdk::Screen::default().unwrap();
        let settings = Settings::default().unwrap();
        let (theme, icons) = match self.mode.get() {
            Mode::Dark => ("Kanso-a-dark", "Kanso-Dark"),
            Mode::Light => ("Kanso-a", "Kanso-Light"),
        };
        settings.set_gtk_theme_name(Some(theme));
        settings.set_gtk_icon_theme_name(Some(icons));
        StyleContext::add_provider_for_screen(
            &screen,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        if let Some(old) = self.provider.replace(Some(provider)) {
            StyleContext::remove_provider_for_screen(&screen, &old);
        }
        Ok(())
    }

    fn refresh(&self) {
        let next = self.combined(true);
        if self.previous.borrow().as_ref() == Some(&next) {
            return;
        }
        match next
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|css| self.apply(css))
        {
            Ok(()) => self.error.hide(),
            Err(message) => {
                self.error.set_text(&format!(
                    "Cannot update the {} preview — {message}",
                    self.mode.get().name()
                ));
                self.error.show();
                eprintln!("kanso-studio: {message}");
            }
        }
        self.previous.replace(Some(next));
    }
}

fn modes(preview: &Rc<Preview>) -> Box {
    let initial = usize::from(preview.mode.get() == Mode::Light);
    let switcher = Segmented::new(&["Dark", "Light"], initial).compact();
    let state = preview.clone();
    let revert = switcher.clone();
    switcher.connect_changed(move |index| {
        let mode = if index == 1 { Mode::Light } else { Mode::Dark };
        if state.mode.get() != mode {
            let previous = state.mode.replace(mode);
            state.refresh();
            if state.error.is_visible() && state.provider.borrow().is_some() {
                // The last valid provider is still on screen.
                state.mode.set(previous);
                state.previous.take();
                revert.set_active_quiet(usize::from(previous == Mode::Light));
            }
        }
    });
    switcher.widget().clone()
}

fn zoom() -> Box {
    let line = row();
    line.set_spacing(4);
    let settings = Settings::default().unwrap();
    let font = settings.gtk_font_name().unwrap();
    let original = gtk::pango::FontDescription::from_string(&font);
    let percent = Rc::new(Cell::new(100));
    let value = button("100%", Action::Quiet);
    value.set_tooltip_text(Some("Restore system text size"));
    let less = icon_button("zoom-out-symbolic", "Smaller text");
    let more = icon_button("zoom-in-symbolic", "Larger text");
    for (b, delta) in [(&less, -10), (&value, 0), (&more, 10)] {
        let font = original.clone();
        let base = original.size();
        let level = percent.clone();
        let caption = value.downgrade();
        let limits = [(less.downgrade(), 90), (more.downgrade(), 150)];
        b.connect_clicked(move |_| {
            let n = if delta == 0 {
                100
            } else {
                (level.get() + delta).clamp(90, 150)
            };
            level.set(n);
            if let Some(caption) = caption.upgrade() {
                caption.set_label(&format!("{n}%"));
                for (control, limit) in &limits {
                    if let Some(control) = control.upgrade() {
                        if n == *limit && control.is_focus() {
                            caption.grab_focus();
                        }
                        control.set_sensitive(n != *limit);
                    }
                }
            }
            let mut scaled = font.clone();
            scaled.set_size(base * n / 100);
            Settings::default()
                .unwrap()
                .set_gtk_font_name(Some(&scaled.to_string()));
        });
        line.add(b);
    }
    line
}

fn scroll(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let view = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    style_scroll(&view);
    view.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    view.add(child);
    view
}

fn gallery(window: &gtk::Window, preview: &Rc<Preview>, page: &str) -> (gtk::ListBox, gtk::Stack) {
    let layout = row();
    layout.set_spacing(0);
    let sidebar = sidebar(244);
    let brand = styled(row(), "ku-brand");
    brand.add(&pages::mark());
    brand.add(&label("Kanso Studio", "kanso-subtitle"));
    sidebar.add(&brand);
    let title = label("", "kanso-page-title");
    let scope = label("", "kanso-caption ku-muted studio-scope");
    let mut headings = Vec::new();
    let nav = choice_list();
    let mut groups = Vec::new();
    for &(section, group) in SECTIONS {
        groups.push((nav.children().len() as i32, section));
        for &(id, symbol, name) in group {
            headings.push((section, id, name));
            nav.add(&category::row(symbol, name));
        }
    }
    sidebar_headers(&nav, groups);
    let rail = scroll(&nav);
    rail.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    sidebar.pack_start(&rail, true, true, 0);
    let themes = modes(preview);
    sidebar.add(&themes);
    layout.add(&sidebar);
    let content = styled(column(0), "studio-content");
    // Measure the viewport, never the horizontally scrollable page inside it.
    content.connect_size_allocate(|content, size| {
        let style = content.style_context();
        if size.width() < 700 {
            style.add_class("narrow");
        } else {
            style.remove_class("narrow");
        }
    });
    let header = styled(row(), "studio-header");
    title.set_line_wrap(true);
    let heading = column(0);
    heading.add(&scope);
    heading.add(&title);
    header.pack_start(&heading, true, true, 0);
    header.add(&zoom());
    let related = styled(button("", Action::Secondary), "ku-compact");
    related.set_valign(gtk::Align::Center);
    related.set_no_show_all(true);
    header.add(&related);
    content.add(&header);
    content.add(&preview.error);
    let stack = gtk::Stack::new();
    stack.set_homogeneous(false);
    for (id, _, _) in pages() {
        let child = styled(pages::build(id, &preview.editor), "studio-page");
        stack.add_named(&scroll(&child), id);
    }
    content.pack_start(&stack, true, true, 0);
    layout.pack_start(&content, true, true, 0);
    let overlay = gtk::Overlay::new();
    overlay.add(&layout);
    window.add(&overlay);
    let displayed = stack.clone();
    let select = |id: &str| {
        nav.row_at_index(pages().position(|p| p.0 == id).unwrap() as i32)
            .unwrap()
    };
    let reference = select("menu-reference").downgrade();
    let variants = select("menus").downgrade();
    related.connect_clicked(move |_| {
        if let (Some(reference), Some(variants)) = (reference.upgrade(), variants.upgrade()) {
            let target = if reference.is_selected() {
                variants
            } else {
                reference
            };
            target.grab_focus();
            target.activate();
        }
    });
    nav.connect_row_selected(move |_, selected| {
        if let Some(item) = selected {
            let (section, id, name) = headings[item.index() as usize];
            scope.set_text(section);
            title.set_text(name);
            match id {
                "menu-reference" => related.set_label("Compare variants"),
                "menus" => related.set_label("View default"),
                _ => (),
            }
            related.set_visible(matches!(id, "menu-reference" | "menus"));
            displayed.set_visible_child_name(id);
        }
    });
    nav.select_row(Some(&select(page)));
    navigation::install(window, &nav, &header, &stack, &themes);
    (nav, stack)
}

fn run(page: &str, mode: Mode, sources: Sources) -> Result<(), String> {
    gtk::init().map_err(|e| e.to_string())?;
    let window = styled(gtk::Window::new(gtk::WindowType::Toplevel), "studio");
    window.set_title("Kanso Studio");
    // Leave space for the titlebar and panel on shorter Wayland outputs.
    let display = window.display();
    let size = display
        .primary_monitor()
        .or_else(|| display.monitor(0))
        .map(|m| m.workarea())
        .filter(|area| area.width() > 0 && area.height() > 0)
        .map_or((1024, 740), |area| {
            (1024.min(area.width()), 740.min(area.height() * 9 / 10))
        });
    window.set_default_size(size.0, size.1);
    window.set_icon_name(Some("kanso-studio"));
    if let Some(visual) = gdk::Screen::default().unwrap().rgba_visual() {
        window.set_visual(Some(&visual));
    }
    window.connect_destroy(|_| gtk::main_quit());
    let preview = Preview::new(sources, mode);
    // Give malformed external experiments a usable starting point.
    if preview.sources.extra.is_some() {
        preview.apply(&preview.combined(false)?)?;
    }
    preview.refresh();
    let (nav, _) = gallery(&window, &preview, page);
    window.show_all();
    nav.selected_row().unwrap().grab_focus();
    foundation::bind_window(&window);
    let _monitors = preview.watch()?;
    gtk::main();
    Ok(())
}

fn main() -> std::process::ExitCode {
    let args = Args::parse();
    let sources = Sources {
        base: "/etc/skel/.config/kanso".into(),
        user: std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
            })
            .join("kanso"),
        extra: args.css,
    };
    let mode = match args.mode.as_deref() {
        Some("light") => Mode::Light,
        Some("dark") => Mode::Dark,
        _ => sources.initial_mode(),
    };
    let result = if args.check {
        Mode::ALL.into_iter().try_for_each(|m| {
            let css = format!("{}\n{}", studio_css(m), sources.extra_css()?);
            check(&sources.theme(m)?, &css)?;
            println!("{} theme inputs OK", m.name());
            Ok::<_, String>(())
        })
    } else {
        run(&args.page, mode, sources)
    };
    if let Err(e) = result {
        eprintln!("kanso-studio: {e}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extruded_glow_strength_by_theme() {
        for (mode, alpha) in [(Mode::Light, "0.4"), (Mode::Dark, "0.3")] {
            assert!(studio_css(mode).contains(&format!(
                "@define-color ku_key_glow alpha(@kanso_focus_ring, {alpha});"
            )));
        }
    }

    #[test]
    fn cli_and_page_catalog_agree() {
        assert_eq!(Args::try_parse_from(["studio"]).unwrap().page, "sound");
        assert_eq!(pages().count(), 30);
        let sections: Vec<_> = SECTIONS.iter().map(|(name, _)| *name).collect();
        assert_eq!(sections, ["Production", "Examples", "Experiments"]);
        assert!(SECTIONS[0].1.iter().any(|p| p.0 == "menu-reference"));
        assert!(SECTIONS[2].1.iter().any(|p| p.0 == "menus"));
        let mut ids = std::collections::HashSet::new();
        for (page, _, _) in pages() {
            assert!(ids.insert(page), "duplicate page {page}");
            let args = Args::try_parse_from(["studio", "--page", page, "--dry-run"]).unwrap();
            assert!(args.check);
            assert_eq!(args.page, page);
        }
        assert!(Args::try_parse_from(["studio", "--page", "missing"]).is_err());
        assert!(Args::try_parse_from(["studio", "--mode", "missing"]).is_err());
    }

    pub(super) fn keyboard(
        window: &gtk::OffscreenWindow,
    ) -> impl Fn(gdk::EventType, gdk::keys::Key, gdk::ModifierType) {
        use glib::translate::ToGlibPtr;
        let target = window.window().unwrap();
        let keyboard = target.display().default_seat().unwrap().keyboard();
        let keymap = gdk::Keymap::for_display(&target.display()).unwrap();
        move |kind, value: gdk::keys::Key, modifiers: gdk::ModifierType| {
            let mut event = gdk::Event::new(kind);
            event.set_device(keyboard.as_ref());
            let k = event.downcast_mut::<gdk::EventKey>().unwrap().as_mut();
            k.window = target.to_glib_full();
            k.keyval = *value;
            k.hardware_keycode = keymap.entries_for_keyval(*value)[0].keycode() as u16;
            k.state = modifiers.bits();
            gtk::main_do_event(&mut event);
        }
    }

    fn set_active(window: &gtk::OffscreenWindow, active: bool) {
        use glib::translate::ToGlibPtr;
        let target = window.window().unwrap();
        let mut event = gdk::Event::new(gdk::EventType::FocusChange);
        let f = event.downcast_mut::<gdk::EventFocus>().unwrap().as_mut();
        f.window = target.to_glib_full();
        f.in_ = active.into();
        window.event(&event);
    }

    fn verify_switch_glow() {
        use gtk::cairo::{Context, Format, ImageSurface};
        use gtk::StateFlags as State;
        let window = styled(gtk::OffscreenWindow::new(), "studio keyboard-focus");
        let switch = settings::toggle(false);
        window.add(&switch);
        window.show_all();
        verify_pointer(switch.upcast_ref());
        let coverage = |state| {
            switch.set_state_flags(state, false);
            window.check_resize();
            let h = switch.allocated_height();
            let w = switch.allocated_width();
            let mut surface = ImageSurface::create(Format::ARgb32, w + 8, h).unwrap();
            gtk::render_background(
                &switch.style_context(),
                &Context::new(&surface).unwrap(),
                0.,
                0.,
                w.into(),
                h.into(),
            );
            let alpha = surface.data().unwrap()[((h / 2 * (w + 8) + w + 2) * 4 + 3) as usize];
            switch.unset_state_flags(state);
            alpha
        };
        for on in [false, true] {
            switch.set_active(on);
            let rest = coverage(State::NORMAL);
            let hover = coverage(State::PRELIGHT);
            let focus = coverage(State::FOCUSED);
            assert!(
                hover == rest && focus > rest + 36,
                "switch glow {on}: {rest}/{hover}/{focus}"
            );
        }
        window.hide();
    }

    fn verify_pointer(widget: &gtk::Widget) {
        use glib::translate::ToGlibPtr;
        let window = widget.window().unwrap();
        let crossing = |kind, signal| {
            let event = gdk::Event::new(kind);
            let mut crossing = event.downcast::<gdk::EventCrossing>().unwrap();
            crossing.as_mut().window = window.to_glib_full();
            widget.emit_by_name::<bool>(signal, &[&*crossing]);
        };
        crossing(gdk::EventType::EnterNotify, "enter-notify-event");
        assert!(
            window.cursor().is_some(),
            "missing cursor on {}",
            widget.type_()
        );
        crossing(gdk::EventType::LeaveNotify, "leave-notify-event");
        assert!(window.cursor().is_none());
    }

    fn verify_slider_pointer(host: &gtk::OffscreenWindow, scale: &gtk::Scale) {
        use gdk::EventType::*;
        use glib::translate::ToGlibPtr;
        // Dispatch to the scale's input window so GTK decides whether to grab.
        let window = scale.window().unwrap().children().remove(0);
        let device = window.display().default_seat().unwrap().pointer();
        let send = |kind, x, y| {
            let mut event = gdk::Event::new(kind);
            event.set_device(device.as_ref());
            if let Some(motion) = event.downcast_mut::<gdk::EventMotion>() {
                let motion = motion.as_mut();
                motion.window = window.to_glib_full();
                motion.x = x;
                motion.y = y;
                if scale.has_grab() {
                    motion.state = gdk::ModifierType::BUTTON1_MASK.bits();
                }
            } else if let Some(button) = event.downcast_mut::<gdk::EventButton>() {
                let button = button.as_mut();
                button.window = window.to_glib_full();
                button.button = 1;
                button.x = x;
                button.y = y;
            } else {
                event
                    .downcast_mut::<gdk::EventCrossing>()
                    .unwrap()
                    .as_mut()
                    .window = window.to_glib_full();
            }
            if kind == LeaveNotify {
                scale.emit_by_name::<()>("event-after", &[&event]);
            } else {
                gtk::main_do_event(&mut event);
            }
            window.cursor()
        };
        let open = send(MotionNotify, 120., 20.).expect("handle cursor");
        // Painted 10 × 18 keycap extends ±5 px horizontally and ±9 px vertically from center.
        assert_eq!(send(MotionNotify, 124., 12.), Some(open.clone()));
        assert!(send(MotionNotify, 127., 20.).is_none());
        assert!(send(MotionNotify, 120., 31.).is_none());
        assert!(send(MotionNotify, 40., 20.).is_none());
        for y in [4., 36.] {
            assert!(send(ButtonPress, 40., y).is_none());
            assert!(!scale.has_grab());
            assert!(send(MotionNotify, 180., y).is_none());
            assert!(send(ButtonRelease, 180., y).is_none());
            assert_eq!(scale.value(), 50.);
        }
        for x in [40., 120.] {
            scale.set_value(50.);
            host.check_resize();
            let closed = send(ButtonPress, x, 20.).expect("drag cursor");
            assert_ne!(open, closed);
            assert_eq!(send(MotionNotify, 180., 20.), Some(closed));
            assert!(scale.value() > 70.);
            host.check_resize();
            assert_eq!(send(ButtonRelease, 180., 20.), Some(open.clone()));
            assert!(send(LeaveNotify, 0., 0.).is_none());
        }
        scale.set_value(50.);
        host.check_resize();
        let closed = send(ButtonPress, 120., 20.).unwrap();
        assert_eq!(send(LeaveNotify, 0., 0.), Some(closed));
        assert!(send(ButtonRelease, 190., 20.).is_none());
        host.check_resize();
    }

    fn verify_scrollbar_drag(host: &gtk::OffscreenWindow, view: &gtk::ScrolledWindow) {
        use gdk::EventType::*;
        use glib::translate::ToGlibPtr;
        let bar = view.vscrollbar().unwrap().downcast::<gtk::Range>().unwrap();
        let target = bar.window().unwrap();
        let x = f64::from(bar.allocated_width()) / 2.;
        let send = |kind, y| {
            let mut event = gdk::Event::new(kind);
            if let Some(b) = event.downcast_mut::<gdk::EventButton>() {
                let b = b.as_mut();
                b.window = target.to_glib_full();
                b.button = 1;
                b.x = x;
                b.y = f64::from(y);
            } else if let Some(m) = event.downcast_mut::<gdk::EventMotion>() {
                let m = m.as_mut();
                if bar.has_grab() {
                    m.state = gtk::gdk::ffi::GDK_BUTTON1_MASK;
                }
                m.window = target.to_glib_full();
                m.x = x;
                m.y = f64::from(y);
            } else {
                event
                    .downcast_mut::<gdk::EventCrossing>()
                    .unwrap()
                    .as_mut()
                    .window = target.to_glib_full();
            }
            if matches!(kind, ButtonPress | ButtonRelease)
                || (kind == MotionNotify && bar.has_grab())
            {
                assert!(bar.emit_by_name::<bool>("event", &[&event]));
            }
            bar.emit_by_name::<()>("event-after", &[&event]);
            host.check_resize();
            target.cursor()
        };
        let center = bar.allocated_height() / 2;
        let closed = send(ButtonPress, center).expect("scrollbar drag cursor");
        let open = send(ButtonRelease, center).expect("scrollbar hover cursor");
        assert_ne!(open, closed);
        let (top, bottom) = bar.slider_range();
        assert!(((top + bottom) / 2 - center).abs() <= 1);
        assert_eq!(send(MotionNotify, (top + bottom) / 2), Some(open.clone()));
        assert!(send(LeaveNotify, 0).is_none());
        for (y, delta) in [(bottom - 2, 35), (top + 37, -35)] {
            let before = bar.slider_range();
            assert_eq!(send(ButtonPress, y), Some(closed.clone()));
            assert_eq!(bar.slider_range(), before);
            assert_eq!(send(MotionNotify, y + delta), Some(closed.clone()));
            assert_eq!(send(ButtonRelease, y + delta), Some(open.clone()));
            assert_eq!(bar.slider_range(), (before.0 + delta, before.1 + delta));
            assert!(!bar.has_grab());
        }
        assert!(send(LeaveNotify, 0).is_none());
    }

    fn verify_slider_grip() {
        use gtk::cairo::{Context, Format, ImageSurface};
        let window = styled(gtk::OffscreenWindow::new(), "studio keyboard-focus");
        let scale = slider(50., "Grip");
        scale.set_size_request(240, 40);
        window.add(&scale);
        window.show_all();
        window.check_resize();
        verify_slider_pointer(&window, &scale);
        let w = scale.allocated_width();
        let h = scale.allocated_height();
        let render = |state| {
            scale.set_state_flags(state, false);
            window.check_resize();
            let mut surface = ImageSurface::create(Format::ARgb32, w, h).unwrap();
            scale.draw(&Context::new(&surface).unwrap());
            let pixels = surface.data().unwrap().to_vec();
            scale.unset_state_flags(state);
            pixels
        };
        let pixels = render(gtk::StateFlags::PRELIGHT);
        assert!(
            pixels == render(gtk::StateFlags::NORMAL),
            "slider hover glow"
        );
        assert!(
            pixels != render(gtk::StateFlags::FOCUSED),
            "missing slider focus glow"
        );
        let held = render(gtk::StateFlags::ACTIVE);
        assert!(
            pixels == held,
            "holding the slider changed its raised appearance"
        );
        let green = |buf: &[u8], x: i32| buf[((h / 2 * w + w / 2 + x) * 4 + 1) as usize];
        // Centered 2 × 8 accent line inside the 10 × 18 keycap contrasts against both flanks.
        assert_eq!(green(&pixels, -1), green(&pixels, 0));
        for flank in [-3, 3] {
            assert!(
                green(&pixels, 0).abs_diff(green(&pixels, flank)) > 20,
                "missing centered accent mark contrast against keycap flank at {flank}"
            );
        }
        scale.style_context().add_class("ku-muted");
        let muted = render(gtk::StateFlags::NORMAL);
        assert_ne!(
            green(&muted, 0),
            green(&pixels, 0),
            "muted slider should dim the centered accent mark"
        );
        scale.style_context().remove_class("ku-muted");
        window.hide();
    }

    fn verify_file_error(base: &std::path::Path) {
        let (file, stream) = gio::File::new_tmp(Some("kanso-studio-XXXXXX.css")).unwrap();
        stream.close(gio::Cancellable::NONE).unwrap();
        let path = file.path().unwrap();
        std::fs::write(
            &path,
            "/* watched file */\nbutton {\n  bad-attribute: 123;\n}",
        )
        .unwrap();
        let preview = Preview::new(
            Sources {
                user: base.join("missing-user"),
                base: base.to_owned(),
                extra: Some(path.clone()),
            },
            Mode::Dark,
        );
        let css = preview.combined(true).unwrap();
        file.delete(gio::Cancellable::NONE).unwrap();
        let error = preview.apply(&css).unwrap_err();
        assert!(
            error.starts_with(&format!("{}, line 3", path.display())),
            "{error}"
        );
    }

    fn verify_settings_layouts(preview: &Rc<Preview>) {
        let settings = gtk::Settings::default().unwrap();
        let animations = settings.property::<bool>("gtk-enable-animations");
        settings.set_property("gtk-enable-animations", false);
        verify_slider_grip();
        settings.set_property("gtk-enable-animations", animations);
        verify_switch_glow();
        indicators::verify_depth(preview.mode.get());
        floating::verify_surfaces();
        dialogs::verify();
        for (id, _, _) in pages() {
            let window = styled(gtk::OffscreenWindow::new(), "studio");
            // Measure the requested content area, excluding Wayland CSD shadow margins.
            window.set_decorated(false);
            window.set_size_request(1280, 720);
            let (_, stack) = gallery(window.upcast_ref(), preview, id);
            window.show_all();
            while gtk::events_pending() {
                gtk::main_iteration_do(false);
            }
            let view = stack
                .visible_child()
                .unwrap()
                .downcast::<gtk::ScrolledWindow>()
                .unwrap();
            if id == "type" {
                let samples = find::<gtk::Label>(view.upcast_ref());
                let sample = |text: &str| samples.iter().find(|l| l.text() == text).unwrap();
                let name = sample("Sound");
                let group = sample("Hardware & desktop");
                assert!(name.style_context().has_class("kanso-subtitle"));
                assert!(group.style_context().has_class("kanso-body-medium"));
                assert!(group.style_context().has_class("ku-muted"));
            }
            if id == "specialized" {
                let pointer = configure_focus(window.upcast_ref());
                set_active(&window, true);
                specialized::verify(&view);
                let outside = || pointer.emit_by_name::<()>("pressed", &[&1i32, &3f64, &3f64]);
                let editor = find::<gtk::TextView>(view.upcast_ref()).pop().unwrap();
                outside();
                assert!(window.focused_widget().is_none());
                assert!(editor.buffer().unwrap().selection_bounds().is_none());
                let entry = find::<gtk::Entry>(view.upcast_ref())
                    .into_iter()
                    .find(|e| e.text() == "#31B997")
                    .unwrap();
                entry.grab_focus();
                let (x, y) = entry.translate_coordinates(&window, 5, 5).unwrap();
                pointer.emit_by_name::<()>("pressed", &[&1i32, &f64::from(x), &f64::from(y)]);
                assert!(entry.has_focus());
                let send = keyboard(&window);
                for kind in [gdk::EventType::KeyPress, gdk::EventType::KeyRelease] {
                    send(kind, gdk::keys::constants::a, gdk::ModifierType::empty());
                    assert!(!entry.has_visible_focus());
                }
                entry.select_region(0, -1);
                outside();
                assert!(entry.selection_bounds().is_none());
                assert!(window.focused_widget().is_none());
                set_active(&window, false);
            }
            if id == "windows" {
                let _pointer = configure_focus(window.upcast_ref());
                set_active(&window, true);
                windows::verify(&view);
                set_active(&window, false);
            }
            if id == "content" {
                content::verify(&view);
            }
            if id == "toggles" {
                toggles::verify(&view);
            }
            if id == "switches" {
                switches::verify(&view);
            }
            if id == "selectors" {
                selectors::verify(&view);
            }
            if id == "sliders" {
                sliders::verify(&view);
            }
            if id == "segments" {
                segments::verify(&view);
            }
            if id == "menu-reference" {
                menus::verify_reference(&view);
            }
            if id == "storage" {
                storage::verify(&view);
            }
            if id == "menus" {
                menus::verify(&view);
            }
            if id == "feedback" {
                feedback::verify(&view);
                window.check_resize();
                while gtk::events_pending() {
                    gtk::main_iteration_do(false);
                }
            }
            assert_eq!(window.size(), (1280, 720));
            for axis in [view.hadjustment(), view.vadjustment()] {
                assert!(
                    axis.page_size() > 0. && axis.upper() <= axis.page_size(),
                    "{id} in {} needs scrolling at 1280 × 720",
                    preview.mode.get().name()
                );
            }
            window.hide();
            window.remove(&window.child().unwrap());
        }
    }

    fn verify_resizing(preview: &Rc<Preview>) {
        let window = styled(gtk::OffscreenWindow::new(), "studio");
        window.set_decorated(false);
        let (nav, stack) = gallery(window.upcast_ref(), preview, "sound");
        window.set_size_request(850, 720);
        window.show_all();
        let control = |hint: &str| {
            find::<gtk::Button>(window.upcast_ref())
                .into_iter()
                .find(|b| b.tooltip_text().as_deref() == Some(hint))
                .unwrap()
        };
        let larger = control("Larger text");
        let reset = control("Restore system text size");
        let layout = || {
            // A reflow requested during size allocation runs on the next idle.
            for _ in 0..3 {
                window.check_resize();
                while gtk::events_pending() {
                    gtk::main_iteration_do(false);
                }
            }
        };
        for width in [850, 1024] {
            if width == 1024 {
                larger.grab_focus();
                for _ in 0..5 {
                    larger.emit_clicked();
                }
                assert!(reset.is_focus() && !larger.is_sensitive());
                window.set_size_request(width, 720);
            }
            for (i, (id, _, _)) in pages().enumerate() {
                nav.select_row(nav.row_at_index(i as i32).as_ref());
                layout();
                assert_eq!(window.size(), (width, 720));
                assert_eq!(stack.visible_child_name().as_deref(), Some(id));
                let view = stack
                    .visible_child()
                    .and_downcast::<gtk::ScrolledWindow>()
                    .unwrap();
                let x = view.hadjustment();
                assert!(
                    x.page_size() > 0. && x.upper() <= x.page_size(),
                    "{id} in {} overflows {width} by {} px",
                    preview.mode.get().name(),
                    x.upper() - x.page_size()
                );
                if id == "progress" {
                    let buttons = find::<gtk::Button>(view.upcast_ref());
                    let before = buttons[1].allocation().x();
                    buttons[0].emit_clicked();
                    layout();
                    assert_eq!(before, buttons[1].allocation().x());
                }
            }
        }
        reset.emit_clicked();
        assert!(larger.is_sensitive());
        window.hide();
        window.remove(&window.child().unwrap());
    }

    fn verify_navigation(preview: &Rc<Preview>) {
        use gdk::keys::constants as key;
        let window = styled(gtk::OffscreenWindow::new(), "studio");
        // Offscreen windows can shrink to the content minimum on page changes.
        window.set_size_request(850, 600);
        let (nav, stack) = gallery(window.upcast_ref(), preview, "sound");
        assert!(!nav.style_context().has_class("gradient-list"));
        window.show_all();
        window.check_resize();
        let rail = nav
            .ancestor(gtk::ScrolledWindow::static_type())
            .unwrap()
            .downcast::<gtk::ScrolledWindow>()
            .unwrap();
        assert!(!rail.is_overlay_scrolling());
        let rail_margin = rail.style_context().margin(gtk::StateFlags::NORMAL);
        assert!(rail_margin.left >= 0 && rail_margin.right >= 0);
        let rail_bar = rail.vscrollbar().unwrap();
        let rail_bar_alloc = rail_bar.allocation();
        assert!(
            rail_bar_alloc.x() >= 0
                && rail_bar_alloc.x() + rail_bar_alloc.width() <= rail.allocated_width(),
            "categories sidebar scrollbar must stay inside its ScrolledWindow bounds"
        );
        verify_scrollbar_drag(&window, &rail);
        rail.vadjustment().set_value(0.);
        window.check_resize();
        assert_eq!(stack.visible_child_name().as_deref(), Some("sound"));
        assert_eq!(nav.children().len(), pages().count());
        let mut offset = 0;
        for (title, group) in SECTIONS {
            for i in 0..group.len() {
                let row = nav.row_at_index(offset).unwrap();
                let labels = find::<gtk::Label>(row.upcast_ref());
                assert_eq!(labels.len(), 1);
                assert!(row.style_context().has_class("ku-side-mark"));
                assert!(labels[0].style_context().has_class("kanso-subtitle"));
                assert!(labels[0].is_line_wrap());
                let heading = row.header().and_downcast::<gtk::Label>();
                if i == 0 {
                    let heading = heading.unwrap();
                    assert_eq!(heading.text(), *title);
                    assert!(heading.style_context().has_class("kanso-body-medium"));
                    assert!(heading.style_context().has_class("ku-muted"));
                    assert!(heading.is_line_wrap());
                    assert!(heading.is_mapped() && !heading.can_focus());
                } else {
                    assert!(heading.is_none());
                }
                offset += 1;
            }
        }
        let sound = pages().position(|p| p.0 == "sound").unwrap();
        assert_eq!(nav.selected_row(), nav.row_at_index(sound as i32));
        let scope = find::<gtk::Label>(window.upcast_ref())
            .into_iter()
            .find(|l| l.style_context().has_class("studio-scope"))
            .unwrap();
        assert_eq!(scope.text(), "Examples");
        let index = pages().position(|p| p.0 == "menu-reference").unwrap();
        nav.select_row(nav.row_at_index(index as i32).as_ref());
        let link = find::<gtk::Button>(window.upcast_ref())
            .into_iter()
            .find(|b| b.label().as_deref() == Some("Compare variants"))
            .unwrap();
        assert!(link.is_visible());
        link.emit_clicked();
        assert_eq!(stack.visible_child_name().as_deref(), Some("menus"));
        assert_eq!(link.label().as_deref(), Some("View default"));
        link.emit_clicked();
        assert_eq!(
            stack.visible_child_name().as_deref(),
            Some("menu-reference")
        );
        let first = nav.row_at_index(0).unwrap();
        nav.select_row(Some(&first));
        assert!(!link.is_visible());
        first.grab_focus();
        let pointer = configure_focus(window.upcast_ref());
        set_active(&window, true);
        let send = keyboard(&window);
        let press = |value| {
            let mods = if value == key::ISO_Left_Tab {
                gdk::ModifierType::SHIFT_MASK
            } else {
                gdk::ModifierType::empty()
            };
            send(gdk::EventType::KeyPress, value, mods);
            send(gdk::EventType::KeyRelease, value, mods);
            window.focused_widget().unwrap()
        };
        assert_eq!(press(key::Up), first.upcast::<gtk::Widget>());
        for (i, (id, _, _)) in pages().enumerate() {
            if i > 0 {
                press(key::Down);
            }
            let start = nav.row_at_index(i as i32).unwrap().upcast::<gtk::Widget>();
            assert!(start.is_focus());
            let section = SECTIONS
                .iter()
                .find(|(_, group)| group.iter().any(|p| p.0 == id))
                .unwrap();
            assert_eq!(scope.text(), section.0);
            assert_eq!(stack.visible_child_name().as_deref(), Some(id));
            let page = stack.visible_child().unwrap();
            let entry = press(key::Right);
            assert!(entry == page || entry.is_ancestor(&page), "{id}");
            assert!(entry.has_visible_focus());
            assert_eq!(press(key::Escape), start);
            assert_eq!(press(key::Return), entry);
            assert_eq!(press(key::Escape), start);

            // Walk a full cycle in both directions. No Tab should change pages.
            let mut path = vec![start.clone()];
            loop {
                let w = press(key::Tab);
                if w == start {
                    break;
                }
                assert!(!path.contains(&w), "repeated stop on {id}");
                path.push(w);
            }
            assert_eq!(path[1].tooltip_text().as_deref(), Some("Smaller text"));
            assert!(path.contains(&entry));
            if id == "sound" {
                assert_eq!(path.iter().filter(|w| w.is::<gtk::Scale>()).count(), 1);
            }
            if id == "compare" {
                assert_eq!(path.iter().filter(|w| w.is::<gtk::ListBoxRow>()).count(), 3);
            }
            for w in path.into_iter().rev() {
                assert_eq!(press(key::ISO_Left_Tab), w, "{id}");
            }
            assert_eq!(stack.visible_child_name().as_deref(), Some(id));
        }
        let last = window.focused_widget().unwrap();
        assert_eq!(press(key::Down), last);
        assert!(press(key::Right).is::<gtk::ListBoxRow>());
        assert_eq!(press(key::Left), last);

        let choose = |name| {
            let i = pages().position(|p| p.0 == name).unwrap();
            let row = nav.row_at_index(i as i32).unwrap();
            nav.select_row(Some(&row));
            row.grab_focus();
            press(key::Right)
        };
        let seats = choose("specialized");
        assert_eq!(press(key::Up), seats);
        assert_eq!(
            seats
                .downcast_ref::<gtk::SpinButton>()
                .unwrap()
                .value_as_int(),
            9
        );
        assert_eq!(
            press(key::Tab)
                .accessible()
                .unwrap()
                .accessible_name()
                .as_deref(),
            Some("Sample password")
        );
        let recorder = find::<gtk::Button>(&stack.visible_child().unwrap())
            .into_iter()
            .find(|b| b.label().as_deref() == Some("Record shortcut"))
            .unwrap();
        recorder.emit_clicked();
        assert_eq!(press(key::Escape), recorder.clone().upcast::<gtk::Widget>());
        assert_eq!(recorder.label().as_deref(), Some("Record shortcut"));
        recorder.emit_clicked();
        for kind in [gdk::EventType::KeyPress, gdk::EventType::KeyRelease] {
            send(kind, key::k, gdk::ModifierType::CONTROL_MASK);
        }
        let saved = recorder.label().unwrap();
        assert!(saved.to_lowercase().ends_with('k'), "{saved}");
        recorder.emit_clicked();
        press(key::Tab);
        assert_eq!(recorder.label().unwrap(), saved);
        recorder.emit_clicked();
        press(key::BackSpace);
        assert_eq!(recorder.label().as_deref(), Some("Record shortcut"));
        let specialized = stack.visible_child().unwrap();
        let dates = find::<gtk::Button>(&specialized);
        let arrow = dates
            .iter()
            .find(|b| b.tooltip_text().as_deref() == Some("Previous year"))
            .unwrap();
        arrow.grab_focus();
        assert_eq!(
            press(key::Right).tooltip_text().as_deref(),
            Some("Previous month")
        );
        assert_eq!(
            press(key::Tab).tooltip_text().as_deref(),
            Some("Next month")
        );
        assert_eq!(press(key::Tab).tooltip_text().as_deref(), Some("Next year"));
        let selected = press(key::Tab);
        assert!(selected.style_context().has_class("chosen"));
        assert_eq!(
            dates
                .iter()
                .filter(|b| b.can_focus() && b.style_context().has_class("date-day"))
                .count(),
            1
        );
        let first_day = dates
            .iter()
            .find(|b| {
                let style = b.style_context();
                style.has_class("date-day")
                    && !style.has_class("outside")
                    && b.child().and_downcast::<gtk::Label>().unwrap().text() == "1"
            })
            .unwrap();
        first_day.emit_clicked();
        let pointer_press = || pointer.emit_by_name::<()>("pressed", &[&1i32, &0f64, &0f64]);
        pointer_press();
        assert!(!window.gets_focus_visible());
        let previous = press(key::Left);
        assert!(previous.has_visible_focus() && previous.style_context().has_class("chosen"));
        let day = find::<gtk::Label>(&previous)[0].text();
        assert!((28..=31).contains(&day.parse::<i32>().unwrap()));
        assert_eq!(press(key::Right), first_day.clone().upcast::<gtk::Widget>());
        assert!(press(key::Page_Down).style_context().has_class("chosen"));
        assert_eq!(press(key::Home), selected);
        assert!(!press(key::Tab).style_context().has_class("date-day"));
        choose("windows");
        let pane = &find::<gtk::Paned>(&stack.visible_child().unwrap())[0];
        pane.grab_focus();
        pointer_press();
        assert!(press(key::Right).has_visible_focus() && pane.is_focus());
        assert!(choose("content").is::<gtk::Expander>());
        assert!(press(key::Tab).is::<gtk::Expander>());
        let trips = press(key::Tab);
        assert!(trips.is::<gtk::ListBoxRow>());
        assert!(press(key::Tab).is::<gtk::Expander>());
        let saved = press(key::Tab).downcast::<gtk::ListBoxRow>().unwrap();
        let folders = find::<gtk::ListBox>(&stack.visible_child().unwrap());
        assert_eq!(saved.parent().as_ref(), Some(folders[1].upcast_ref()));
        folders[0].children().last().unwrap().grab_focus();
        assert!(press(key::Down).is::<gtk::Expander>());
        press(key::Down);
        assert!(saved.is_selected() && saved.is_focus());
        let first = choose("buttons");
        let second = press(key::Right);
        assert_ne!(first, second);
        assert_eq!(press(key::Left), first);
        let first = choose("compare");
        let comparison = stack.visible_child().unwrap();
        let columns = find::<gtk::ListBox>(&comparison);
        assert_eq!(columns.len(), 2);
        for (i, list) in columns.iter().enumerate() {
            let style = list.parent().unwrap().style_context();
            assert_eq!(style.has_class("studio-dense"), i == 1);
            assert_eq!(style.has_class("ku-panel"), i == 1);
        }
        let below = press(key::Down);
        assert_ne!(first, below);
        let peer = press(key::Right);
        assert_ne!(peer, below);
        assert!(!peer
            .downcast_ref::<gtk::ListBoxRow>()
            .unwrap()
            .is_selected());
        press(key::Tab);
        assert_eq!(press(key::ISO_Left_Tab), peer);
        assert_eq!(press(key::Left), below);
        assert_eq!(press(key::Up), first);
        let studies = &find::<gtk::Expander>(&comparison)[0];
        assert!(!studies.is_expanded());
        studies.set_expanded(true);
        window.check_resize();
        let reference = &find::<gtk::CheckButton>(&comparison)[0];
        reference.grab_focus();
        assert!(reference.is_inconsistent());
        press(key::space);
        assert!(reference.is_active() && !reference.is_inconsistent());
        let next = press(key::Right).downcast::<gtk::CheckButton>().unwrap();
        assert!(next.is_inconsistent());
        assert_eq!(press(key::Left), reference.clone().upcast::<gtk::Widget>());
        studies.set_expanded(false);
        let first = choose("scrolling")
            .downcast::<gtk::ScrolledWindow>()
            .unwrap();
        let second = press(key::Tab).downcast::<gtk::ScrolledWindow>().unwrap();
        let third = press(key::Tab).downcast::<gtk::ScrolledWindow>().unwrap();

        window.check_resize();
        for view in [&first, &second, &third] {
            use gtk::cairo::{Context, Format, ImageSurface};
            assert!(view.style_context().has_class("minimal"));
            assert!(view.style_context().has_class("ku-scroll"));
            assert!(!view.is_overlay_scrolling());
            let bar = view.vscrollbar().unwrap();
            assert_eq!(bar.allocated_width(), 14, "playlist scrollbar hit target");
            let render = || {
                window.check_resize();
                let mut surface = ImageSurface::create(
                    Format::ARgb32,
                    bar.allocated_width(),
                    bar.allocated_height(),
                )
                .unwrap();
                bar.draw(&Context::new(&surface).unwrap());
                let pixels = surface.data().unwrap().to_vec();
                pixels
            };
            let rest = render();
            assert!(rest.iter().any(|&v| v != 0));
            for state in [gtk::StateFlags::PRELIGHT, gtk::StateFlags::ACTIVE] {
                bar.set_state_flags(state, false);
                assert!(render() == rest, "scrollbar changed on {state:?}");
                bar.unset_state_flags(state);
            }
        }
        press(key::Down);
        assert!(third.vadjustment().value() > 0.);
        assert_eq!(second.vadjustment().value(), 0.);
        assert_eq!(first.vadjustment().value(), 0.);
        verify_scrollbar_drag(&window, &first);
        let recent = choose("navigation").downcast::<gtk::RadioButton>().unwrap();
        assert!(recent.is_active());
        let starred = press(key::Right).downcast::<gtk::RadioButton>().unwrap();
        assert!(starred.is_active() && !recent.is_active());
        let tiles = press(key::Down).downcast::<gtk::RadioButton>().unwrap();
        assert_eq!(tiles.label().as_deref(), Some("Tiles"));
        let grid = press(key::Right).downcast::<gtk::RadioButton>().unwrap();
        assert_eq!(grid.label().as_deref(), Some("Grid"));
        assert!(grid.is_active() && starred.is_active());
        press(key::Up);
        let back = press(key::Left).downcast::<gtk::RadioButton>().unwrap();
        assert!(back.is_active() && grid.is_active());
        let pause = choose("progress").downcast::<gtk::Button>().unwrap();
        if pause.label().as_deref() == Some("Resume") {
            pause.emit_clicked();
        }
        assert_eq!(pause.label().as_deref(), Some("Pause"));
        pause.emit_clicked();
        assert_eq!(pause.label().as_deref(), Some("Resume"));
        let restart = press(key::Tab).downcast::<gtk::Button>().unwrap();
        assert_eq!(restart.label().as_deref(), Some("Restart"));
        restart.emit_clicked();
        assert_eq!(pause.label().as_deref(), Some("Pause"));
        let open = choose("overlays");
        let dismiss = press(key::Down);
        let again = press(key::space);
        assert_eq!(
            again
                .downcast_ref::<gtk::Button>()
                .unwrap()
                .label()
                .as_deref(),
            Some("Show again")
        );
        assert_eq!(press(key::space), dismiss);
        assert_eq!(press(key::Up), open);
        let scale = choose("layouts")
            .ancestor(gtk::ComboBoxText::static_type())
            .unwrap()
            .downcast::<gtk::ComboBoxText>()
            .unwrap();
        let next_button = || press(key::Tab).downcast::<gtk::Button>().unwrap();
        let reset = next_button();
        let cancel = next_button();
        let apply = next_button();
        cancel.emit_clicked();
        assert_eq!(scale.active_text().as_deref(), Some("125%"));
        scale.set_active(Some(3));
        apply.emit_clicked();
        reset.emit_clicked();
        assert_eq!(scale.active_text().as_deref(), Some("100%"));
        cancel.emit_clicked();
        assert_eq!(scale.active_text().as_deref(), Some("175%"));

        let forget = next_button();
        let connect = next_button();
        connect.emit_clicked();
        assert_eq!(connect.label().as_deref(), Some("Disconnect"));
        forget.emit_clicked();
        assert!(!connect.is_sensitive());
        assert!(forget.has_visible_focus());
        forget.emit_clicked();
        assert!(connect.is_sensitive());
        assert_eq!(next_button(), connect);
        let discard = next_button();
        let keep = next_button();
        let save = next_button();
        for action in [&discard, &keep, &save] {
            action.emit_clicked();
            let reopen = window
                .focused_widget()
                .unwrap()
                .downcast::<gtk::Button>()
                .unwrap();
            assert_eq!(reopen.label().as_deref(), Some("Reopen dialog"));
            reopen.emit_clicked();
            assert!(save.has_visible_focus());
        }
        let all = choose("selection").downcast::<gtk::CheckButton>().unwrap();
        let indicators = find::<gtk::CheckButton>(&stack.visible_child().unwrap());
        assert_eq!(indicators.len(), 7);
        for item in indicators {
            assert!(std::iter::successors(item.parent(), |w| w.parent())
                .any(|w| w.style_context().has_class("extruded")));
        }
        verify_pointer(all.upcast_ref());
        assert!(all.is_inconsistent() && all.has_visible_focus());
        press(key::space);
        assert!(all.is_active() && !all.is_inconsistent());
        assert!(press(key::Right).is::<gtk::RadioButton>());
        assert_eq!(press(key::Left), all.upcast_ref::<gtk::Widget>().clone());
        let messages = press(key::Down).downcast::<gtk::CheckButton>().unwrap();
        assert!(messages.is_active());
        press(key::space);
        assert!(!messages.is_active() && all.is_inconsistent());
        press(key::Down);
        press(key::Down);
        let play = press(key::Tab).downcast::<gtk::RadioButton>().unwrap();
        verify_pointer(play.upcast_ref());
        assert!(play.is_active());
        let wait = press(key::Down).downcast::<gtk::RadioButton>().unwrap();
        assert!(wait.is_active() && !play.is_active());
        let sounds = press(key::Tab).downcast::<gtk::Switch>().unwrap();
        assert!(sounds.is_active());
        press(key::space);
        let repeat = press(key::Down).downcast::<gtk::Switch>().unwrap();
        assert!(!repeat.is_active());
        assert_eq!(repeat.allocated_width(), sounds.allocated_width());
        assert_eq!(repeat.allocated_height(), sounds.allocated_height());
        repeat.set_active(true);
        assert!(repeat.state_flags().contains(gtk::StateFlags::CHECKED));
        assert!(press(key::Down).is::<gtk::ListBoxRow>());
        let brightness = choose("examples").downcast::<gtk::Scale>().unwrap();
        brightness.set_value(82.);
        let value = brightness
            .parent()
            .unwrap()
            .downcast::<gtk::Box>()
            .unwrap()
            .children()[1]
            .clone()
            .downcast::<gtk::Label>()
            .unwrap();
        assert_eq!(value.text(), "82%");
        let name = choose("inputs");
        assert!(name.is::<gtk::Entry>());
        assert_eq!(press(key::Left), name);
        let entry = name.downcast_ref::<gtk::Entry>().unwrap();
        let trigger = press(key::Tab);
        assert_eq!(
            trigger.accessible().unwrap().accessible_name().as_deref(),
            Some("Profile")
        );
        verify_dropdown_focus(&window, &trigger);
        let header = trigger
            .downcast_ref::<gtk::Button>()
            .unwrap()
            .event_window()
            .unwrap();
        assert!(header.cursor().is_some());
        let profile = trigger
            .ancestor(gtk::ComboBoxText::static_type())
            .unwrap()
            .downcast::<gtk::ComboBoxText>()
            .unwrap();
        profile.set_active(Some(1));
        let popup = gtk::Menu::for_attach_widget(&profile)
            .remove(0)
            .downcast::<gtk::Menu>()
            .unwrap();
        assert!(popup.style_context().has_class("ku-popup"));
        assert_eq!(
            trigger
                .style_context()
                .style_property_for_state("border-radius", gtk::StateFlags::NORMAL)
                .get::<i32>()
                .unwrap(),
            10
        );
        for state in [gtk::StateFlags::NORMAL, gtk::StateFlags::CHECKED] {
            let opacity = trigger
                .style_context()
                .style_property_for_state("opacity", state)
                .get::<f64>()
                .unwrap();
            assert_eq!(opacity, 1.);
        }
        // Simulate GTK's row-dependent offsets without taking a seat grab.
        for index in [0, 2, 1] {
            profile.set_active(Some(index));
            popup.set_rect_anchor_dy(-18 - 36 * index as i32);
            popup.show();
            assert!(header.cursor().is_some());
            let height = profile.allocated_height();
            assert_eq!(height / 2 + popup.rect_anchor_dy(), height);
            popup.hide();
        }
        // Constrain the same trigger to the bottom of its window, then
        // restore the space below it. The two joining edges move together.
        for (height, above) in [(220, true), (600, false)] {
            window.set_size_request(850, height);
            window.check_resize();
            popup.show();
            assert_eq!(profile.style_context().has_class("ku-above"), above);
            assert_eq!(popup.style_context().has_class("ku-above"), above);
            let edge = popup.rect_anchor_dy() + profile.allocated_height() / 2;
            assert_eq!(
                edge,
                if above {
                    -popup.preferred_height().1
                } else {
                    profile.allocated_height()
                }
            );
            popup.hide();
        }
        let selected: Vec<_> = popup
            .children()
            .iter()
            .map(|item| item.style_context().has_class("ku-current"))
            .collect();
        assert_eq!(selected, [false, true, false]);
        assert_eq!(press(key::ISO_Left_Tab), name);
        entry.set_text("  ");
        assert!(entry.style_context().has_class("error"));
        assert!(!profile.is_sensitive());
        assert!(header.cursor().is_none());
        entry.set_text("Headphones");
        assert!(!entry.style_context().has_class("error"));
        assert!(profile.is_sensitive());
        assert!(header.cursor().is_some());
        assert_eq!(profile.active_text().as_deref(), Some("Mono"));
        press(key::Tab);
        press(key::Tab);
        let scale = press(key::Tab).downcast::<gtk::Scale>().unwrap();
        let level = scale.value();
        press(key::Right);
        assert!(scale.value() > level);
        press(key::Escape);
        assert_eq!(press(key::Right), scale.upcast::<gtk::Widget>());
        let inputs = stack.visible_child().unwrap();
        let search = &find::<gtk::SearchEntry>(&inputs)[0];
        search.grab_focus();
        search.set_text("unavailable");
        let devices = &find::<gtk::ListBox>(&inputs)[0];
        assert!(devices.children().iter().all(|row| !row.is_visible()));
        assert!(press(key::Escape).is::<gtk::SearchEntry>());
        assert!(search.text().is_empty());
        assert!(devices.children().iter().all(|row| row.is_visible()));
        assert_eq!(
            press(key::Escape),
            nav.selected_row().unwrap().upcast::<gtk::Widget>()
        );
        set_active(&window, false);
        window.hide();
        window.remove(&window.child().unwrap());
    }

    fn verify_dropdown_focus(window: &gtk::OffscreenWindow, trigger: &gtk::Widget) {
        use gtk::cairo::{Context, Format, ImageSurface};
        let draw = |visible| {
            window.set_focus_visible(visible);
            while gtk::events_pending() {
                gtk::main_iteration_do(false);
            }
            let w = trigger.allocated_width();
            let h = trigger.allocated_height();
            let mut surface = ImageSurface::create(Format::ARgb32, w, h).unwrap();
            trigger.draw(&Context::new(&surface).unwrap());
            let pixels = surface.data().unwrap();
            let sample = |x: i32, y: i32| {
                let offset = ((y * w + x) * 4) as usize;
                pixels[offset..offset + 4].to_vec()
            };
            // Compare the halo above the glyph, its tail and the old underline.
            let halo = [6, 12].map(|dy| sample(w - 19, h / 2 - dy));
            (halo, sample(w / 2, h - 4), w, h)
        };
        let pointer = draw(false);
        let keyboard = draw(true);
        let [near, far] = [0, 1].map(|i| {
            pointer.0[i]
                .iter()
                .zip(&keyboard.0[i])
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap()
        });
        assert!(
            near > far && near > 20 && near < 100,
            "expected a soft fade, got {near} and {far}"
        );
        assert_eq!(pointer.1, keyboard.1);
        assert_eq!((pointer.2, pointer.3), (keyboard.2, keyboard.3));
    }

    fn verify_button_shading(mode: Mode) {
        use gtk::cairo::{Context, Format, ImageSurface};
        use gtk::StateFlags as State;
        let render = |control: &gtk::Widget, state| {
            control.set_state_flags(state, false);
            // Leave room below the button for the cast shadow.
            let mut surface = ImageSurface::create(Format::ARgb32, 64, 44).unwrap();
            let cr = Context::new(&surface).unwrap();
            // The translucent secondary face needs a backing surface. Keep
            // the margin transparent so its shadow can be measured separately.
            let style = control.style_context();
            let backing = if style.has_class("combo") {
                "kanso_bg"
            } else {
                "kanso_bg_elevated"
            };
            let panel = style.lookup_color(backing).unwrap();
            cr.set_source_rgb(panel.red(), panel.green(), panel.blue());
            cr.rectangle(0., 0., 64., 36.);
            cr.fill().unwrap();
            gtk::render_background(&style, &cr, 0., 0., 64., 36.);
            drop(cr);
            let stride = surface.stride() as usize;
            let pixels = surface.data().unwrap();
            let pixel = |y: usize| {
                let offset = y * stride + 32 * 4;
                &pixels[offset..offset + 4]
            };
            let intensity = |y| pixel(y).iter().map(|&v| i32::from(v)).sum::<i32>();
            (intensity(1), intensity(4), intensity(18), intensity(39))
        };

        for entry in [
            gtk::Entry::new().upcast::<gtk::Widget>(),
            gtk::SearchEntry::new().upcast(),
        ] {
            entry.style_context().add_class("ku-entry");
            let resting = render(&entry, State::NORMAL);
            let border = |state| {
                entry
                    .style_context()
                    .style_property_for_state("border-top-color", state)
                    .get::<gdk::RGBA>()
                    .unwrap()
            };
            let edge = border(State::NORMAL);
            for state in [State::FOCUSED, State::FOCUSED | State::PRELIGHT] {
                assert_eq!(render(&entry, state), resting);
                assert_eq!(border(state), edge);
            }
            entry.style_context().add_class("error");
            assert_ne!(border(State::FOCUSED), edge);
        }

        let sample = |role, state| render(button("Action", role).upcast_ref(), state);
        let dropdown = |state| {
            let combo = menu(&["Balanced"]);
            let mut trigger = None;
            combo.forall(|child| {
                if let Some(container) = child.downcast_ref::<gtk::Container>() {
                    container.forall(|w| {
                        if w.style_context().has_class("combo") {
                            trigger = Some(w.clone());
                        }
                    });
                }
            });
            let trigger = trigger.expect("dropdown trigger");
            if state == State::CHECKED {
                // Compare the outside corners directly. The joined ends
                // should be square and fully covered by the same fill.
                trigger.set_state_flags(state, false);
                let popup = gtk::Menu::for_attach_widget(&combo).remove(0);
                let mut surface = ImageSurface::create(Format::ARgb32, 64, 72).unwrap();
                let cr = Context::new(&surface).unwrap();
                gtk::render_background(&trigger.style_context(), &cr, 0., 0., 64., 36.);
                gtk::render_background(&popup.style_context(), &cr, 0., 36., 64., 36.);
                drop(cr);
                let pixels = surface.data().unwrap();
                let alpha = |x, y| pixels[(y * 64usize + x) * 4 + 3];
                for x in 0..10 {
                    assert_eq!(alpha(x, 35), 255);
                    assert_eq!(alpha(x, 36), 255);
                    assert!(alpha(x, 0).abs_diff(alpha(x, 71)) <= 3);
                }
                assert_eq!(alpha(0, 0), 0);
            }
            render(&trigger, state)
        };
        let (top, _, face, shadow) = dropdown(State::NORMAL);
        assert!(
            top > face && shadow > 0,
            "dropdown needs top light and lift"
        );
        // A single highlight belongs at the top, never along the join.
        let combo = menu(&["Balanced"]);
        let popup = gtk::Menu::for_attach_widget(&combo).remove(0);
        let (rim, _, fill, _) = render(&popup, State::NORMAL);
        let (open_top, _, open_face, open_shadow) = dropdown(State::CHECKED);
        assert_eq!((open_top, open_face, open_shadow), (top, face, 0));
        assert_eq!((rim, fill), (face, face));
        assert!(dropdown(State::PRELIGHT).3 > shadow);
        assert_eq!(dropdown(State::ACTIVE).3, 0);
        assert_eq!(dropdown(State::INSENSITIVE).3, 0);

        let primary_rest = sample(Action::Primary, State::NORMAL).2;
        let (_, _, primary_hover, primary_shadow) = sample(Action::Primary, State::PRELIGHT);
        for role in [Action::Primary, Action::Secondary] {
            let rest = sample(role, State::NORMAL);
            let hover = sample(role, State::PRELIGHT);
            let (edge, upper, center, shadow) = sample(role, State::PRELIGHT | State::ACTIVE);
            let (_, _, face, base_shadow) = rest;
            let (_, _, lit, raised_shadow) = hover;
            assert!(raised_shadow > base_shadow, "hover should lift the button");
            assert_eq!(shadow, 0, "pressed buttons should lose the cast shadow");
            if matches!(role, Action::Primary) {
                for (top, below, middle, _) in [rest, hover] {
                    assert!(top > below && below > middle, "missing top light");
                }
                assert!(lit > face && face > center, "unexpected primary brightness");
                assert!(edge < upper && upper < center, "missing inset shading");
                if mode == Mode::Dark {
                    // The RGB sum should change by at least 20 levels per channel on average.
                    assert!(lit - face >= 60, "weak dark primary hover");
                }
            } else {
                // Secondary tint grows towards white in Dark and black in Light.
                let direction = if mode == Mode::Dark { 1 } else { -1 };
                assert!(
                    (lit - face).abs() < primary_hover - primary_rest,
                    "secondary hover tint competes with primary"
                );
                assert!(
                    direction * (lit - face) > 0 && direction * (center - lit) > 0,
                    "secondary tint should progress from rest through hover to press"
                );
                assert!(
                    raised_shadow * 2 < primary_shadow,
                    "secondary lift competes with primary"
                );
                assert!(edge < center, "missing secondary press feedback");
            }
            let (edge, upper, center, shadow) = sample(role, State::INSENSITIVE);
            assert_eq!((edge, upper, shadow), (center, center, 0));
        }
    }

    fn verify_focus_after_switch() {
        use gdk::keys::constants as key;
        use gdk::EventType::{KeyPress, KeyRelease};

        let window = gtk::OffscreenWindow::new();
        let list = focus::choices(
            &[
                ("audio-speakers-symbolic", "Sound"),
                ("view-dual-symbolic", "Compare"),
            ],
            0,
        );
        let layout = column(0);
        let next = button("Next", Action::Secondary);
        layout.add(&list);
        layout.add(&next);
        let volume = slider(50., "Volume");
        layout.add(&volume);
        window.add(&layout);
        window.show_all();
        let first = list.selected_row().unwrap();
        first.grab_focus();
        let pointer = configure_focus(window.upcast_ref());
        let send_key = keyboard(&window);
        let focus = |active| set_active(&window, active);
        let none = gdk::ModifierType::empty();
        let alt = gdk::ModifierType::MOD1_MASK;
        focus(true);
        send_key(KeyPress, key::Alt_L, none);
        assert!(!first.has_visible_focus());
        focus(false);
        focus(true);
        send_key(KeyRelease, key::Tab, alt);
        send_key(KeyRelease, key::Alt_L, alt);
        assert!(first.has_focus());
        assert!(!first.has_visible_focus());
        send_key(KeyPress, key::Down, none);
        let second = list.row_at_index(1).unwrap();
        assert!(second.has_visible_focus());
        send_key(KeyRelease, key::Down, none);
        send_key(KeyPress, key::a, none);
        send_key(KeyRelease, key::a, none);
        assert!(second.has_visible_focus());
        send_key(KeyPress, key::Alt_L, none);
        focus(false);
        focus(true);
        send_key(KeyRelease, key::Alt_L, alt);
        assert!(second.has_visible_focus());
        assert!(window.style_context().has_class("keyboard-focus"));
        pointer.emit_by_name::<()>("pressed", &[&1i32, &0f64, &0f64]);
        assert!(second.has_focus());
        assert!(!second.has_visible_focus());
        assert!(!window.style_context().has_class("keyboard-focus"));
        send_key(KeyPress, key::Tab, none);
        assert!(next.has_visible_focus());
        assert!(window.style_context().has_class("keyboard-focus"));
        pointer.emit_by_name::<()>("pressed", &[&1i32, &0f64, &0f64]);
        assert!(next.has_focus());
        assert!(!next.has_visible_focus());
        send_key(KeyRelease, key::Tab, none);
        for (k, mods) in [
            (key::a, none),
            (key::_5, none),
            (key::F5, none),
            (key::Control_L, none),
            (key::c, gdk::ModifierType::CONTROL_MASK),
            (key::space, none),
            (key::Return, none),
            (key::Left, alt),
        ] {
            for kind in [KeyPress, KeyRelease] {
                send_key(kind, k, mods);
                assert!(!window.gets_focus_visible(), "unexpected focus from {k:?}");
                assert!(!window.style_context().has_class("keyboard-focus"));
            }
        }
        send_key(KeyPress, key::Tab, none);
        assert!(volume.has_visible_focus());
        assert!(volume.style_context().has_class("ku-key-target"));
        assert!(window.style_context().has_class("keyboard-focus"));
        pointer.emit_by_name::<()>("pressed", &[&1i32, &0f64, &0f64]);
        assert!(volume.has_focus());
        assert!(!volume.has_visible_focus());
        assert!(!volume.style_context().has_class("ku-key-target"));
        assert!(!window.style_context().has_class("keyboard-focus"));
        send_key(KeyPress, key::Right, none);
        assert!(volume.has_visible_focus());
        assert!(volume.value() > 50.);
        focus(false);
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn gallery_interactions() {
        kanso_ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../configs/skel/.config/kanso");
        verify_file_error(&base);
        let preview = Preview::new(
            Sources {
                user: base.join("missing-user"),
                base,
                extra: None,
            },
            Mode::Dark,
        );
        preview.refresh();
        verify_focus_after_switch();
        verify_navigation(&preview);
        pages::verify_mute();
        gradients::verify_interactions();
        gradients::verify_states(0.30);
        verify_settings_layouts(&preview);
        verify_resizing(&preview);
        verify_button_shading(preview.mode.get());
        let dark = preview.provider.borrow().clone().unwrap();
        let controls = modes(&preview);
        focus::verify_coverage(controls.upcast_ref());
        let mode_buttons = find::<gtk::RadioButton>(controls.upcast_ref());
        let dark_btn = &mode_buttons[0];
        let light = &mode_buttons[1];
        light.set_active(true);
        assert_eq!(preview.mode.get(), Mode::Light);
        gradients::verify_states(0.36);
        verify_settings_layouts(&preview);
        verify_resizing(&preview);
        verify_button_shading(preview.mode.get());
        let good = preview.provider.borrow().clone().unwrap();
        assert_ne!(dark, good);
        preview.editor.set_text("button {\n bad-attribute: 123;\n}");
        preview.refresh();
        assert!(preview.error.is_visible());
        assert!(
            preview.error.text().contains("CSS lab, line 2"),
            "{}",
            preview.error.text()
        );
        dark_btn.set_active(true);
        assert!(light.is_active());
        assert_eq!(preview.mode.get(), Mode::Light);
        assert_eq!(*preview.provider.borrow(), Some(good.clone()));
        preview
            .editor
            .set_text("button.ku-button { border-radius: 0; }");
        preview.refresh();
        assert!(!preview.error.is_visible());
        assert_ne!(*preview.provider.borrow(), Some(good));

        let zoom = zoom();
        focus::verify_coverage(zoom.upcast_ref());
        let controls = zoom
            .children()
            .into_iter()
            .map(|w| w.downcast::<gtk::Button>().unwrap())
            .collect::<Vec<_>>();
        for _ in 0..6 {
            controls[2].emit_clicked();
        }
        assert_eq!(controls[1].label().as_deref(), Some("150%"));
        let window = gtk::OffscreenWindow::new();
        window.set_default_size(850, 600);
        for (id, _, _) in pages() {
            let child = scroll(&pages::build(id, &preview.editor));
            window.add(&child);
            window.show_all();
            while gtk::events_pending() {
                gtk::main_iteration_do(false);
            }
            assert!(child.allocated_height() > 0);
            focus::verify_coverage(child.upcast_ref());
            window.remove(&child);
        }
        controls[1].emit_clicked();
        assert_eq!(controls[1].label().as_deref(), Some("100%"));
    }

    #[test]
    #[ignore = "requires a GTK display"]
    fn sidebar_and_resizing_scrollbars() {
        kanso_ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../configs/skel/.config/kanso");
        let preview = Preview::new(
            Sources {
                user: base.join("missing-user"),
                base,
                extra: None,
            },
            Mode::Dark,
        );
        preview.refresh();
        verify_navigation(&preview);
        verify_resizing(&preview);
    }
}
