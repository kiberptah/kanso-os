//! A local cover editor with separate navigation and editing tools.
mod landscape;
use gtk::{
    gdk,
    glib::{self, clone, Propagation},
    prelude::*,
};
use kanso_studio_core::windows::{Album, Folder, PHOTOS};
use kanso_ui::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const SPLIT: i32 = 300;

fn group(buttons: &[&gtk::Button]) -> gtk::Box {
    let group = styled(row(), "album-tools");
    group.set_spacing(2);
    for b in buttons {
        group.add(*b);
    }
    group
}

fn switch_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.style_context().add_class(class);
    } else {
        widget.style_context().remove_class(class);
    }
}

fn cursor(list: &gtk::ListBox, name: &str) {
    if let Some(window) = list.window().filter(|_| list.has_window()) {
        window.set_cursor(gdk::Cursor::from_name(&window.display(), name).as_ref());
    }
}

struct Editor {
    album: RefCell<Album>,
    back: gtk::Button,
    forward: gtk::Button,
    undo: gtk::Button,
    redo: gtk::Button,
    apply: gtk::Button,
    crumbs: gtk::Box,
    browser: gtk::Stack,
    heading: gtk::Label,
    cover: gtk::DrawingArea,
    title: gtk::Label,
    marks: RefCell<Vec<(usize, gtk::Image)>>,
    hint: gtk::Label,
    target: gtk::Box,
    ghost: gtk::Box,
    drag: Cell<Option<(usize, i32, i32)>>,
}

impl Editor {
    fn selected(&self) -> Option<usize> {
        let list = self
            .browser
            .visible_child()?
            .downcast::<gtk::ListBox>()
            .ok()?;
        let index = list.selected_row()?.index();
        self.album
            .borrow()
            .location
            .current()
            .photos()
            .get(index as usize)
            .copied()
    }

    fn refresh(&self) {
        let cover = self.album.borrow().cover.current();
        self.title.set_text(PHOTOS[cover].0);
        for (id, mark) in self.marks.borrow().iter() {
            mark.set_opacity(if *id == cover { 1. } else { 0. });
        }
        self.cover.queue_draw();
        self.apply
            .set_sensitive(self.selected().is_some_and(|id| id != cover));
        let album = self.album.borrow();
        self.undo.set_sensitive(album.cover.can_step(-1));
        self.redo.set_sensitive(album.cover.can_step(1));
        self.back.set_sensitive(album.location.can_step(-1));
        self.forward.set_sensitive(album.location.can_step(1));
        self.hint
            .set_text(if album.location.current().photos().is_empty() {
                "Open a folder to choose a photo."
            } else {
                "Drag a photo here to change the cover."
            });
    }

    fn browse(self: &Rc<Self>) {
        let folder = self.album.borrow().location.current();
        for w in self.crumbs.children() {
            self.crumbs.remove(&w);
        }
        for &part in folder.path() {
            if part != Folder::Pictures {
                self.crumbs
                    .add(&styled(icon("pan-end-symbolic"), "ku-muted"));
            }
            if part == folder {
                self.crumbs
                    .add(&label(part.name(), "kanso-heading album-current"));
            } else {
                let crumb = button(part.name(), Action::Quiet);
                crumb.connect_clicked(clone!(@weak self as editor => move |_| editor.open(part)));
                self.crumbs.add(&crumb);
            }
        }
        self.crumbs.show_all();
        self.heading.set_text(if folder.photos().is_empty() {
            "Folders"
        } else {
            "Photos"
        });
        self.browser.set_visible_child_name(folder.name());
        self.refresh();
    }

    fn focus_item(&self) {
        let Some(view) = self.browser.visible_child() else {
            return;
        };
        if let Some(list) = view.downcast_ref::<gtk::ListBox>() {
            if let Some(item) = list.selected_row() {
                item.grab_focus();
            }
        } else {
            view.child_focus(gtk::DirectionType::TabForward);
        }
    }

    fn open(self: &Rc<Self>, folder: Folder) {
        self.album.borrow_mut().location.push(folder);
        self.browse();
        self.focus_item();
    }

    fn set_cover(&self, id: usize) {
        self.album.borrow_mut().cover.push(id);
        self.refresh();
    }

    fn fill(self: &Rc<Self>) {
        use Folder::*;
        for folder in [Pictures, Trips] {
            let folders = column(4);
            for &child in folder.children() {
                let b = styled(gtk::Button::new(), "ku-button ku-quiet album-folder");
                let line = row();
                line.add(&icon("folder-symbolic"));
                line.pack_start(&label(child.name(), "kanso-body-lg"), true, true, 0);
                line.add(&icon("go-next-symbolic"));
                b.add(&line);
                if let Some(a) = b.accessible() {
                    a.set_name(child.name());
                }
                b.connect_clicked(clone!(@weak self as editor => move |_| editor.open(child)));
                folders.add(&b);
            }
            self.browser.add_named(&folders, folder.name());
        }
        for folder in [Coast, Peaks, Favorites] {
            let list = styled(gtk::ListBox::new(), "ku-choices album-photos");
            list.set_selection_mode(gtk::SelectionMode::Browse);
            list.set_activate_on_single_click(false);
            for &id in folder.photos() {
                let item = gtk::ListBoxRow::new();
                if let Some(a) = item.accessible() {
                    a.set_name(PHOTOS[id].0);
                    a.set_description(PHOTOS[id].1);
                }
                let line = row();
                let image = gtk::DrawingArea::new();
                image.set_size_request(76, 46);
                image.set_valign(gtk::Align::Center);
                image.connect_draw(move |_, cr| {
                    landscape::paint(cr, id, 76., 46., 6.);
                    Propagation::Proceed
                });
                line.add(&image);
                let caption = column(3);
                caption.set_valign(gtk::Align::Center);
                caption.add(&label(PHOTOS[id].0, "kanso-body-medium"));
                caption.add(&label(PHOTOS[id].1, "kanso-caption ku-muted"));
                line.pack_start(&caption, true, true, 0);
                let mark = styled(icon("object-select-symbolic"), "album-check");
                line.add(&mark);
                self.marks.borrow_mut().push((id, mark));
                item.add(&line);
                item.connect_key_press_event(clone!(@weak self as editor => @default-return Propagation::Proceed, move |_,event| {
                    use gdk::keys::constants as key;
                    if matches!(event.keyval(), key::Return | key::KP_Enter) && editor.drag.get().is_none() {
                        editor.set_cover(id);
                        return Propagation::Stop;
                    }
                    Propagation::Proceed
                }));
                list.add(&item);
            }
            list.select_row(list.row_at_index(0).as_ref());
            crate::focus::mark_rows(&list);
            list.connect_row_selected(clone!(@weak self as editor => move |_,_| editor.refresh()));
            self.browser.add_named(&list, folder.name());
        }
        self.browser.show_all();
    }
}

fn split() -> gtk::Paned {
    let pane = styled(gtk::Paned::new(gtk::Orientation::Horizontal), "album-split");
    pane.set_wide_handle(true);
    pane.set_position(SPLIT);
    if let Some(a) = pane.accessible() {
        a.set_name("Resize photo list");
        a.set_description("Use Left and Right to resize the panes");
    }
    pane.connect_key_press_event(|pane, event| {
        use gdk::keys::constants as key;
        if !pane.is_focus() {
            return Propagation::Proceed;
        }
        let delta = match event.keyval() {
            key::Left | key::KP_Left => -16,
            key::Right | key::KP_Right => 16,
            _ => return Propagation::Proceed,
        };
        let dir = if pane.direction() == gtk::TextDirection::Rtl {
            -1
        } else {
            1
        };
        pane.set_position(
            (pane.position() + dir * delta).clamp(pane.min_position(), pane.max_position()),
        );
        Propagation::Stop
    });
    pane
}

pub fn page() -> gtk::Box {
    let page = column(20);
    let controls = row();
    controls.add(&label("Window state", "kanso-subtitle"));
    let states = styled(row(), "file-views");
    states.set_homogeneous(true);
    states.set_spacing(0);
    let active = gtk::RadioButton::with_label("Active");
    let inactive = gtk::RadioButton::with_label_from_widget(&active, "Inactive");
    for b in [&active, &inactive] {
        b.set_mode(false);
        states.add(&styled(b.clone(), "ku-button kanso-body-medium"));
    }
    crate::tabs::sliding_face(&states);
    let well = styled(column(0), "segment-well");
    well.add(&states);
    controls.add(&well);
    let reset = button("Reset", Action::Secondary);
    reset.set_valign(gtk::Align::Center);
    controls.pack_end(&reset, false, false, 0);
    page.add(&controls);

    let frame = styled(column(0), "album-frame");
    let toolbar = styled(row(), "album-bar");
    let split = split();
    let overlay = gtk::Overlay::new();
    overlay.add(&split);
    frame.add(&toolbar);
    frame.add(&overlay);
    page.add(&frame);
    inactive.connect_toggled(
        clone!(@weak frame => move |b| switch_class(&frame,"inactive",b.is_active())),
    );
    let editor = Rc::new(Editor {
        album: RefCell::new(Album::default()),
        back: icon_button("go-previous-symbolic", "Back"),
        forward: icon_button("go-next-symbolic", "Forward"),
        undo: icon_button("edit-undo-symbolic", "Undo cover change"),
        redo: icon_button("edit-redo-symbolic", "Redo cover change"),
        apply: button("Set cover", Action::Primary),
        crumbs: styled(row(), "album-path"),
        browser: gtk::Stack::new(),
        heading: label("", "kanso-subtitle"),
        cover: gtk::DrawingArea::new(),
        title: label("", "kanso-heading"),
        marks: RefCell::new(Vec::new()),
        hint: supporting(""),
        target: styled(column(12), "album-target"),
        // The overlay passes events through its own window. A child with a
        // separate GDK window would still intercept clicks across both panes.
        ghost: column(0),
        drag: Cell::new(None),
    });

    editor.crumbs.set_spacing(0);
    toolbar.add(&group(&[&editor.back, &editor.forward]));
    toolbar.pack_start(&editor.crumbs, true, true, 0);
    toolbar.add(&group(&[&editor.undo, &editor.redo]));
    editor.apply.set_valign(gtk::Align::Center);
    toolbar.add(&editor.apply);

    let left = styled(column(12), "album-pane");
    left.add(&editor.heading);
    left.add(&editor.browser);
    split.pack1(&left, false, false);
    let right = styled(column(12), "album-pane");
    right.add(&label("Album cover", "kanso-subtitle"));
    editor.cover.set_size_request(220, 190);
    editor.cover.connect_draw(clone!(@weak editor => @default-return Propagation::Proceed, move |area,cr| {
        landscape::paint(cr,editor.album.borrow().cover.current(),area.allocated_width().into(),area.allocated_height().into(),10.);
        Propagation::Proceed
    }));
    let picture = styled(column(0), "album-image");
    picture.pack_start(&editor.cover, true, true, 0);
    editor.target.pack_start(&picture, true, true, 0);
    let details = column(4);
    details.add(&editor.title);
    details.add(&editor.hint);
    editor.target.add(&details);
    right.pack_start(&editor.target, true, true, 0);
    split.pack2(&right, true, false);
    page.add(&supporting(
        "Drag the divider to resize the panes. Use Back and Forward to revisit folders.",
    ));

    editor.fill();
    editor.browse();
    for (b, delta) in [(&editor.back, -1), (&editor.forward, 1)] {
        b.connect_clicked(clone!(@weak editor => move |b| {
            editor.album.borrow_mut().location.step(delta);
            editor.browse();
            if !b.is_sensitive() {editor.focus_item();}
        }));
    }
    for (b, delta) in [(&editor.undo, -1), (&editor.redo, 1)] {
        b.connect_clicked(clone!(@weak editor => move |b| {
            editor.album.borrow_mut().cover.step(delta);
            editor.refresh();
            if !b.is_sensitive() {
                if delta < 0 {editor.redo.grab_focus();} else {editor.undo.grab_focus();}
            }
        }));
    }
    editor
        .apply
        .connect_clicked(clone!(@weak editor => move |_| {
            if let Some(id) = editor.selected() {
                editor.set_cover(id);
                editor.focus_item();
            }
        }));
    reset.connect_clicked(clone!(@weak editor => move |_| {
        split.set_position(SPLIT);
        active.set_active(true);
        *editor.album.borrow_mut() = Album::default();
        for child in editor.browser.children() {
            if let Some(list) = child.downcast_ref::<gtk::ListBox>() {
                list.select_row(list.row_at_index(0).as_ref());
            }
        }
        editor.browse();
    }));
    overlay.add_overlay(&editor.ghost);
    overlay.set_overlay_pass_through(&editor.ghost, true);
    editor.enable_drag();
    page.connect_unmap(move |_| editor.cancel_drag());
    page
}

impl Editor {
    fn cancel_drag(&self) {
        if self.drag.take().is_some() {
            if let Some(list) = self.browser.visible_child().and_downcast::<gtk::ListBox>() {
                cursor(&list, "grab");
            }
            switch_class(&self.browser, "album-dragging", false);
            switch_class(&self.target, "ready", false);
            switch_class(&self.target, "reject", false);
            self.ghost.queue_draw();
            self.refresh();
        }
    }

    fn over_cover(&self, x: i32, y: i32) -> bool {
        self.ghost
            .translate_coordinates(&self.target, x, y)
            .is_some_and(|(x, y)| {
                (0..self.target.allocated_width()).contains(&x)
                    && (0..self.target.allocated_height()).contains(&y)
            })
    }

    fn update_drag(&self, id: usize, x: i32, y: i32) {
        self.drag.set(Some((id, x, y)));
        switch_class(&self.browser, "album-dragging", true);
        let over = self.over_cover(x, y);
        let same = id == self.album.borrow().cover.current();
        switch_class(&self.target, "ready", over && !same);
        switch_class(&self.target, "reject", over && same);
        self.hint.set_text(match (over, same) {
            (true, true) => "Already the album cover",
            (true, false) => "Release to set the cover",
            _ => "Drop on the cover or press Esc to cancel",
        });
        self.ghost.queue_draw();
    }

    // One capture gesture per list. Never offer a file or a URI to other apps.
    fn enable_drag(self: &Rc<Self>) {
        self.ghost.connect_draw(
            clone!(@weak self as editor => @default-return Propagation::Proceed, move |area,cr| {
                if let Some((id,x,y)) = editor.drag.get() {
                    let x = (x+12).clamp(0, (area.allocated_width()-100).max(0));
                    let y = (y+12).clamp(0, (area.allocated_height()-60).max(0));
                    cr.translate(x.into(),y.into());
                    landscape::drag_image(cr,id);
                }
                Propagation::Proceed
            }),
        );
        for child in self.browser.children() {
            let Ok(list) = child.downcast::<gtk::ListBox>() else {
                continue;
            };
            list.connect_map(|list| cursor(list, "grab"));
            let gesture = gtk::GestureDrag::new(&list);
            gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
            gesture.connect_drag_update(clone!(@weak self as editor, @weak list => move |g,dx,dy| {
                let Some((sx,sy)) = g.start_point() else { return };
                let (x,y) = ((sx+dx) as i32,(sy+dy) as i32);
                if editor.drag.get().is_none() {
                    if !list.drag_check_threshold(sx as i32,sy as i32,x,y) {return;}
                    let Some(item) = list.row_at_y(sy as i32) else {return};
                    g.set_state(gtk::EventSequenceState::Claimed);
                    list.select_row(Some(&item));
                    item.grab_focus();
                    cursor(&list, "grabbing");
                }
                if let (Some((x,y)),Some(id)) = (list.translate_coordinates(&editor.ghost,x,y),editor.selected()) {
                    editor.update_drag(id,x,y);
                }
            }));
            gesture.connect_drag_end(clone!(@weak self as editor, @weak list => move |g,dx,dy| {
                if let Some((id,_,_)) = editor.drag.get() {
                    let pos = g.start_point().and_then(|(sx,sy)| list.translate_coordinates(&editor.ghost,(sx+dx) as i32,(sy+dy) as i32));
                    if pos.is_some_and(|(x,y)| editor.over_cover(x,y)) {
                        editor.set_cover(id);
                    }
                    editor.cancel_drag();
                }
            }));
            gesture.connect_cancel(clone!(@weak self as editor => move |_,_| editor.cancel_drag()));
            list.connect_key_press_event(clone!(@weak self as editor, @weak gesture => @default-return Propagation::Proceed, move |_,event| {
                if editor.drag.get().is_none() { return Propagation::Proceed; }
                if event.keyval() == gdk::keys::constants::Escape {
                    editor.cancel_drag();
                    gesture.reset();
                }
                Propagation::Stop
            }));
            list.connect_unmap(move |_| gesture.reset());
        }
    }
}

#[cfg(test)]
pub fn verify(view: &gtk::ScrolledWindow) {
    use crate::find;
    let root = view.upcast_ref();
    let get = |name: &str| {
        find::<gtk::Button>(root)
            .into_iter()
            .find(|b| {
                b.is_mapped()
                    && (b.label().as_deref() == Some(name)
                        || b.tooltip_text().as_deref() == Some(name)
                        || b.accessible().and_then(|a| a.name()).as_deref() == Some(name))
            })
            .unwrap_or_else(|| panic!("missing {name}"))
    };
    let cover = find::<gtk::Box>(root)
        .into_iter()
        .find(|b| b.style_context().has_class("album-target"))
        .unwrap();
    let title = find::<gtk::Label>(cover.upcast_ref()).remove(0);
    let frame = find::<gtk::Box>(root)
        .into_iter()
        .find(|b| b.style_context().has_class("album-frame"))
        .unwrap();
    let split = find::<gtk::Paned>(root).remove(0);
    let win = view
        .toplevel()
        .and_downcast::<gtk::OffscreenWindow>()
        .unwrap();
    let key = crate::tests::keyboard(&win);
    let press = |k| {
        for kind in [gdk::EventType::KeyPress, gdk::EventType::KeyRelease] {
            key(kind, k, gdk::ModifierType::empty());
        }
    };
    verify_drag(view, &press);
    assert!(!get("Set cover").is_sensitive());
    get("Undo cover change").emit_clicked();
    assert_eq!(title.text(), "Last light");
    get("Redo cover change").emit_clicked();
    assert_eq!(title.text(), "High tide");
    get("Trips").emit_clicked();
    assert!(!get("Set cover").is_sensitive());
    win.check_resize();
    let overlay = split.parent().and_downcast::<gtk::Overlay>().unwrap();
    let ghost = overlay
        .children()
        .into_iter()
        .find(|w| !w.is::<gtk::Paned>())
        .unwrap();
    assert!(overlay.is_overlay_pass_through(&ghost) && !ghost.has_window());
    let peaks = get("Peaks");
    let click = pointer(peaks.event_window().unwrap());
    click(gdk::EventType::ButtonPress, 45, 20);
    click(gdk::EventType::ButtonRelease, 45, 20);
    assert!(get("Set cover").is_sensitive());
    press(gdk::keys::constants::a);
    assert!(!win.gets_focus_visible());
    press(gdk::keys::constants::Return);
    assert_eq!(title.text(), "First snow");
    get("Undo cover change").emit_clicked();
    get("Set cover").emit_clicked();
    assert_eq!(title.text(), "First snow");
    get("Back").emit_clicked();
    assert!(!get("Set cover").is_sensitive());
    get("Forward").emit_clicked();
    assert_eq!(title.text(), "First snow");
    verify_split(&split, &win);
    split.grab_focus();
    press(gdk::keys::constants::Right);
    assert_eq!(split.position(), SPLIT + 16);
    get("Inactive").emit_clicked();
    assert!(frame.style_context().has_class("inactive"));
    get("Active").emit_clicked();
    assert!(!frame.style_context().has_class("inactive"));
    get("Pictures").emit_clicked();
    get("Favorites").emit_clicked();
    assert!(get("Set cover").is_sensitive());
    get("Reset").emit_clicked();
    assert!(!frame.style_context().has_class("inactive"));
    assert_eq!(split.position(), SPLIT);
    assert_eq!(title.text(), "Last light");
    assert!(!get("Undo cover change").is_sensitive());
    win.check_resize();
}

#[cfg(test)]
fn verify_drag(view: &gtk::ScrolledWindow, press: &impl Fn(gdk::keys::Key)) {
    use crate::find;
    use gdk::EventType::*;
    let list = find::<gtk::ListBox>(view.upcast_ref())
        .into_iter()
        .find(|l| l.is_mapped())
        .unwrap();
    let target = find::<gtk::Box>(view.upcast_ref())
        .into_iter()
        .find(|b| b.style_context().has_class("album-target"))
        .unwrap();
    let title = find::<gtk::Label>(target.upcast_ref()).remove(0);
    let send = pointer(list.window().unwrap());
    let (x, y) = target.translate_coordinates(&list, 80, 60).unwrap();
    let (_, row) = list
        .row_at_index(1)
        .unwrap()
        .translate_coordinates(&list, 20, 20)
        .unwrap();
    assert_eq!(title.text(), "Last light");
    send(ButtonPress, 20, row);
    send(MotionNotify, x, y);
    assert!(target.style_context().has_class("ready"), "no drag hover");
    send(MotionNotify, 35, row);
    assert!(!target.style_context().has_class("ready"));
    send(ButtonRelease, 35, row);
    send(ButtonPress, 20, row);
    send(MotionNotify, x, y);
    press(gdk::keys::constants::Escape);
    assert!(
        !target.style_context().has_class("ready"),
        "Escape must cancel the drag"
    );
    send(ButtonRelease, x, y);
    assert_eq!(title.text(), "Last light");
    send(ButtonPress, 20, row);
    send(MotionNotify, x, y);
    send(ButtonRelease, x, y);
    assert_eq!(title.text(), "High tide");
    assert!(!target.style_context().has_class("ready"));
    send(ButtonPress, 20, row);
    send(MotionNotify, x, y);
    assert!(target.style_context().has_class("reject"));
    send(ButtonRelease, x, y);
    assert!(!target.style_context().has_class("reject"));
}

#[cfg(test)]
fn verify_split(split: &gtk::Paned, win: &gtk::OffscreenWindow) {
    use gdk::EventType::*;
    win.check_resize();
    let send = pointer(split.handle_window().unwrap());
    let left = split.child1().unwrap();
    let w = left.allocated_width();
    send(ButtonPress, 5, 90);
    send(MotionNotify, 65, 90);
    send(ButtonRelease, 65, 90);
    win.check_resize();
    assert!(left.allocated_width() > w, "split handle drag failed");
    split.set_position(SPLIT);
    win.check_resize();
}

#[cfg(test)]
fn pointer(window: gdk::Window) -> impl Fn(gdk::EventType, i32, i32) {
    use glib::translate::ToGlibPtr;
    let device = window.display().default_seat().unwrap().pointer();
    move |kind, x, y| {
        let mut event = gdk::Event::new(kind);
        event.set_device(device.as_ref());
        if let Some(motion) = event.downcast_mut::<gdk::EventMotion>() {
            let m = motion.as_mut();
            m.window = window.to_glib_full();
            m.x = x.into();
            m.y = y.into();
            m.state = gdk::ModifierType::BUTTON1_MASK.bits();
        } else {
            let b = event.downcast_mut::<gdk::EventButton>().unwrap().as_mut();
            b.window = window.to_glib_full();
            b.button = 1;
            b.x = x.into();
            b.y = y.into();
        }
        gtk::main_do_event(&mut event);
    }
}
