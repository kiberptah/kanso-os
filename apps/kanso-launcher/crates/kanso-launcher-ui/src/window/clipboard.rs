use super::*;
use gtk::gdk_pixbuf::Pixbuf;
use kanso_launcher_core::clipboard::{Content, History};

pub(super) struct ClipboardPane {
    pub button: Toggle,
    pub entry: SearchEntry,
    pub pages: gtk::Stack,
    pub fields: gtk::Stack,
    back: Button,
    clear: Button,
    cancel: Button,
    confirm: Button,
    header: gtk::Stack,
    list: ListBox,
    scroll: ScrolledWindow,
    message: Label,
    history: History,
    ids: Vec<u64>,
    thumbnails: std::collections::HashMap<u64, Pixbuf>,
}

impl ClipboardPane {
    pub fn new(apps: &GtkBox, search: &SearchEntry) -> Self {
        let button = Toggle::icon_only("edit-paste-symbolic", "Clipboard history (Super+V)", false)
            .compact();
        let fields = gtk::Stack::new();
        fields.set_hexpand(true);
        let entry = ui::styled(SearchEntry::new(), "ku-entry kanso-body kanso-search-entry");
        entry.set_placeholder_text(Some("Search clipboard history"));
        if let Some(a) = entry.accessible() {
            a.set_name("Search clipboard history")
        }
        fields.add_named(search, "apps");
        fields.add_named(&entry, "clips");
        let pages = gtk::Stack::new();
        pages.add_named(apps, "apps");
        let pane = GtkBox::new(Orientation::Vertical, 8);
        pane.set_margin_start(12);
        pane.set_margin_end(12);
        pages.add_named(&pane, "clips");
        let header = gtk::Stack::new();
        let bar = GtkBox::new(Orientation::Horizontal, 8);
        let back = ui::icon_button("go-previous-symbolic", "Back to apps");
        let clear = ui::button("Clear recent…", Action::Quiet);
        let title = ui::styled(Label::new(Some("Clipboard history")), "kanso-title-4");
        title.set_xalign(0.);
        bar.pack_start(&back, false, false, 0);
        bar.pack_start(&title, true, true, 0);
        bar.pack_end(&clear, false, false, 0);
        header.add_named(&bar, "main");
        let prompt = GtkBox::new(Orientation::Horizontal, 8);
        let cancel = ui::button("Cancel", Action::Quiet);
        let confirm = ui::button("Clear recent", Action::Quiet);
        let question = Label::new(Some("Clear all unpinned clips?"));
        question.set_line_wrap(true);
        prompt.pack_start(&question, true, true, 0);
        prompt.pack_end(&confirm, false, false, 0);
        prompt.pack_end(&cancel, false, false, 0);
        header.add_named(&prompt, "confirm");
        pane.pack_start(&header, false, false, 0);
        let scroll = launcher_scroll(true);
        let list = ui::styled(ListBox::new(), "ku-choices kanso-app-list");
        list.set_header_func(Some(Box::new(|row, prev| {
            let pinned = |r: &ListBoxRow| r.style_context().has_class("clip-pinned");
            if prev.is_none_or(|r| pinned(r) != pinned(row)) {
                let label = category::group(if pinned(row) { "Pinned" } else { "Recent" });
                label.set_margin_start(10);
                label.set_margin_top(6);
                label.set_margin_bottom(4);
                label.show();
                row.set_header(Some(&label));
            } else {
                row.set_header(Widget::NONE)
            }
        })));
        list.set_selection_mode(SelectionMode::Single);
        list.set_activate_on_single_click(true);
        let message = ui::styled(Label::new(None), "kanso-body ku-muted");
        list.set_placeholder(Some(&message));
        message.show();
        scroll.add(&list);
        pane.pack_start(&scroll, true, true, 0);
        pane.pack_end(
            &ui::styled(
                Label::new(Some("↑ ↓  Navigate       Enter  Copy       Esc  Back")),
                "kanso-caption ku-muted",
            ),
            false,
            false,
            8,
        );
        Self {
            button,
            entry,
            pages,
            fields,
            back,
            clear,
            cancel,
            confirm,
            header,
            list,
            scroll,
            message,
            history: History::default(),
            ids: vec![],
            thumbnails: Default::default(),
        }
    }
    /// Keep independent toggle semantics but paint the same well and face as A–Z/Categories.
    pub(super) fn rail_control(&self) -> GtkBox {
        let well = ui::styled(
            GtkBox::new(Orientation::Horizontal, 0),
            "ku-segmented ku-compact ku-icon-only",
        );
        well.set_halign(Align::Center);
        well.set_valign(Align::Center);
        let strip = self.button.widget();
        strip.style_context().remove_class("ku-toggle");
        strip.style_context().add_class("ku-segmented-strip");
        // The compact segmented well adds 2 px on each side of the 36 px rail control.
        self.button.button().set_size_request(32, 32);
        let weak = strip.downgrade();
        self.button.connect_toggled(move |active| {
            if let Some(strip) = weak.upgrade() {
                set_css_class(&strip, "ku-segment-face", active);
            }
        });
        well.add(strip);
        well
    }

    pub fn active(&self) -> bool {
        self.pages.visible_child_name().as_deref() == Some("clips")
    }
    fn selected(&self) -> Option<u64> {
        self.ids
            .get(self.list.selected_row()?.index() as usize)
            .copied()
    }
    fn select(&self, i: i32) {
        if let Some(row) = self.list.row_at_index(i) {
            self.list.select_row(Some(&row));
            let a = row.allocation();
            self.scroll
                .vadjustment()
                .clamp_page(a.y() as f64, (a.y() + a.height()) as f64);
        }
    }
    fn render(&mut self, weak: Weak<RefCell<LauncherDaemon>>, keep: Option<u64>) {
        for row in self.list.children() {
            self.list.remove(&row)
        }
        self.ids.clear();
        self.thumbnails
            .retain(|id, _| self.history.get(*id).is_some());
        let query = self.entry.text();
        let clips = self.history.matches(&query);
        self.message.set_text(if query.is_empty() {
            "Copied text and images will appear here."
        } else {
            "No matching clips. Clear the search to see all clips."
        });
        let selected = clips
            .iter()
            .position(|c| Some(c.id) == keep)
            .or_else(|| clips.iter().position(|c| !c.pinned))
            .unwrap_or(0);

        for c in clips {
            let id = c.id;
            let row = ListBoxRow::new();
            let line = GtkBox::new(Orientation::Horizontal, 8);
            line.set_margin_start(10);
            line.set_margin_end(6);
            line.set_size_request(-1, 54);
            let icon = match &c.content {
                Content::Text(s) => {
                    ui::icon(if s.starts_with("https://") || s.starts_with("http://") {
                        "insert-link-symbolic"
                    } else {
                        "text-x-generic-symbolic"
                    })
                }
                Content::Png(_) => Image::from_pixbuf(self.thumbnails.get(&id)),
            };
            icon.set_size_request(32, -1);
            line.pack_start(&icon, false, false, 0);
            let labels = GtkBox::new(Orientation::Vertical, 2);
            labels.set_valign(Align::Center);
            let preview: String = c
                .content
                .label()
                .chars()
                .take(256)
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .collect();
            let label = ui::styled(Label::new(Some(&preview)), "kanso-body");
            label.set_xalign(0.);
            label.set_ellipsize(EllipsizeMode::End);
            label.set_max_width_chars(1);
            label.set_hexpand(true);
            labels.add(&label);
            let minutes = c.time.elapsed().as_secs() / 60;
            let age = match minutes {
                0 => "Just now".into(),
                1..60 => format!("{minutes} min ago"),
                _ => format!("{} h ago", minutes / 60),
            };
            let meta = ui::styled(Label::new(Some(&age)), "kanso-caption ku-muted");
            meta.set_xalign(0.);
            labels.add(&meta);
            line.pack_start(&labels, true, true, 0);
            for pin in [true, false] {
                let b = if pin {
                    ui::icon_button(
                        if c.pinned {
                            "object-select-symbolic"
                        } else {
                            "view-pin-symbolic"
                        },
                        if c.pinned { "Unpin" } else { "Pin" },
                    )
                } else {
                    ui::icon_button("window-close-symbolic", "Remove from history")
                };
                let weak = weak.clone();
                b.connect_clicked(move |_| {
                    if let Some(d) = weak.upgrade() {
                        let mut s = d.borrow_mut();
                        if pin {
                            s.clips.history.pin(id)
                        } else {
                            s.clips.history.remove(id)
                        }
                        s.clips.render(weak.clone(), Some(id));
                        s.clips.entry.grab_focus_without_selecting();
                    }
                });
                line.pack_start(&b, false, false, 0);
            }
            row.add(&line);
            self.ids.push(id);
            set_css_class(&row, "clip-pinned", c.pinned);
            self.list.add(&row);
        }
        self.list.show_all();
        self.select(selected as i32);
    }
}

impl LauncherDaemon {
    pub(super) fn watch_clips(d: &Rc<RefCell<Self>>) {
        let (tx, rx) = async_channel::bounded(2);
        std::thread::spawn(move || capture::watch(tx));
        let weak = Rc::downgrade(d);
        glib::MainContext::default().spawn_local(async move {
            while let Ok(captured) = rx.recv().await {
                let Some(d) = weak.upgrade() else { break };
                let mut s = d.borrow_mut();
                let c = &mut s.clips;
                let Some(id) = c.history.add(captured.content) else {
                    continue;
                };
                c.thumbnails.retain(|id, _| c.history.get(*id).is_some());
                if let Some(bytes) = captured.thumbnail {
                    if let Ok(pix) = Pixbuf::from_read(std::io::Cursor::new(bytes)) {
                        c.thumbnails.insert(id, pix);
                    }
                }
                if s.clips.active() && s.visible {
                    let id = s.clips.selected();
                    s.clips.render(weak.clone(), id);
                }
            }
        });
    }
    pub(super) fn wire_clips(&self) {
        let c = &self.clips;
        let weak = self.self_weak.clone();
        c.button.connect_toggled(move |active| {
            if let Some(d) = weak.upgrade() {
                if let Ok(mut s) = d.try_borrow_mut() {
                    s.clip_mode(active)
                }
            }
        });
        let weak = self.self_weak.clone();
        c.back.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.borrow_mut().clip_mode(false)
            }
        });
        let weak = self.self_weak.clone();
        c.entry.connect_changed(move |_| {
            if let Some(d) = weak.upgrade() {
                if let Ok(mut s) = d.try_borrow_mut() {
                    s.clips.render(weak.clone(), None)
                }
            }
        });
        let weak = self.self_weak.clone();
        c.entry.connect_activate(move |_| {
            if let Some(d) = weak.upgrade() {
                let mut s = d.borrow_mut();
                if let Some(id) = s.clips.selected() {
                    s.copy_clip(id)
                }
            }
        });
        let weak = self.self_weak.clone();
        c.list.connect_row_activated(move |_, row| {
            if let Some(d) = weak.upgrade() {
                let mut s = d.borrow_mut();
                if let Some(&id) = s.clips.ids.get(row.index() as usize) {
                    s.copy_clip(id)
                }
            }
        });
        for (b, action) in [(&c.clear, 0), (&c.cancel, 1), (&c.confirm, 2)] {
            let weak = self.self_weak.clone();
            b.connect_clicked(move |_| {
                if let Some(d) = weak.upgrade() {
                    let mut s = d.borrow_mut();
                    let c = &mut s.clips;
                    if action == 0 {
                        c.header.set_visible_child_name("confirm");
                        c.cancel.grab_focus()
                    } else {
                        if action == 2 {
                            c.history.clear_recent();
                            c.render(weak.clone(), None)
                        }
                        c.header.set_visible_child_name("main");
                        c.entry.grab_focus();
                    }
                }
            });
        }
    }
    fn copy_clip(&mut self, id: u64) {
        let Some(c) = self.clips.history.get(id) else {
            return;
        };
        let clipboard = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
        match &c.content {
            Content::Text(s) => clipboard.set_text(s),
            Content::Png(bytes) => {
                let bytes = bytes.clone();
                let png = gtk::TargetEntry::new("image/png", gtk::TargetFlags::empty(), 0);
                if !clipboard.set_with_data(&[png], move |_, data, _| {
                    data.set(&data.target(), 8, &bytes)
                }) {
                    return;
                }
            }
        }
        self.hide(false);
    }
    pub(super) fn clip_mode(&mut self, active: bool) {
        let c = &mut self.clips;
        let name = if active { "clips" } else { "apps" };
        c.pages.set_visible_child_name(name);
        c.fields.set_visible_child_name(name);
        c.button.set_active(active);
        c.header.set_visible_child_name("main");
        c.entry.set_text("");
        if active {
            c.render(self.self_weak.clone(), None);
            c.scroll.vadjustment().set_value(0.);
            c.entry.grab_focus();
        } else {
            self.focus_search()
        }
    }
    pub(super) fn clip_key(&mut self, key: gtk::gdk::keys::Key) -> glib::Propagation {
        let c = &self.clips;
        if key == keys::Escape {
            if c.header.visible_child_name().as_deref() == Some("confirm") {
                c.header.set_visible_child_name("main");
                c.entry.grab_focus();
            } else if !c.entry.text().is_empty() {
                c.entry.set_text("");
                self.clips.render(self.self_weak.clone(), None);
                self.clips.entry.grab_focus();
            } else {
                self.clip_mode(false)
            }
            return glib::Propagation::Stop;
        }
        if c.entry.has_focus() {
            let delta = match key {
                keys::Up | keys::KP_Up => -1,
                keys::Down | keys::KP_Down => 1,
                _ => return glib::Propagation::Proceed,
            };
            if let Some(row) = c.list.selected_row() {
                c.select(row.index() + delta)
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    }
}
