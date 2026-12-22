//! Edit the same preferences the launcher watches. Only committed changes
//! enter history. A dialog keeps partial shortcuts out of the live daemon.
use super::{
    bind_setting_label_highlight, make_page_scaffold_with_undo, make_section, make_setting_row,
    BuiltPage, PageUndoHandle, UndoFooter,
};
use gtk::{prelude::*, Box as GtkBox, Button};
use kanso_search_config::{default_languages, language_name, Language, SearchConfig, WebEngine};
use kanso_settings_core::{history::UndoStack, paths::KansoPaths};
use kanso_ui::{self as ui, Action};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
};

// A single snapshot allows each binder to use the same field selector for
// displaying and committing a setting. Never mutate the history during refresh.
type SyncControl = Box<dyn Fn(&mut SearchConfig)>;

struct Page {
    dir: PathBuf,
    history: RefCell<UndoStack<SearchConfig>>,
    footer: UndoFooter,
    controls: RefCell<Vec<SyncControl>>,
    syncing: Cell<bool>,
}

impl Page {
    fn current(&self) -> SearchConfig {
        self.history.borrow().current().clone()
    }

    fn refresh(&self) {
        self.syncing.set(true);
        let history = self.history.borrow();
        self.footer
            .update_sensitivity(history.can_undo(), history.can_redo());
        let mut snapshot = history.current().clone();
        for sync in self.controls.borrow().iter() {
            sync(&mut snapshot);
        }
        self.syncing.set(false);
    }

    fn reload(&self) {
        match SearchConfig::load(&self.dir) {
            Ok(cfg) => {
                self.history.borrow_mut().reset(cfg);
                self.footer.set_status_ok("Changes apply to the launcher.");
            }
            Err(err) => self.footer.set_status_warn(&err),
        }
        self.refresh();
    }

    fn persist(&self, before: &SearchConfig, after: &SearchConfig) -> Result<(), String> {
        if SearchConfig::load(&self.dir)? != *before {
            return Err("Search preferences changed elsewhere. Reopen Settings to reload.".into());
        }
        if before != after {
            after.save(&self.dir)?;
        }
        Ok(())
    }

    fn save(&self, cfg: SearchConfig) -> Result<(), String> {
        self.persist(self.history.borrow().current(), &cfg)?;
        self.history.borrow_mut().record(cfg);
        self.footer.set_status_ok("Saved search preferences.");
        self.refresh();
        Ok(())
    }

    fn change(&self, edit: impl FnOnce(&mut SearchConfig)) {
        let mut cfg = self.current();
        edit(&mut cfg);
        if let Err(err) = self.save(cfg) {
            self.footer.set_status_warn(&err);
            self.refresh();
        }
    }

    fn step(&self, undo: bool) -> bool {
        let mut history = self.history.borrow_mut();
        let before = history.current().clone();
        let Some(next) = (if undo { history.undo() } else { history.redo() }) else {
            return false;
        };
        if let Err(err) = self.persist(&before, &next) {
            if undo {
                history.redo();
            } else {
                history.undo();
            }
            self.footer.set_status_warn(&err);
            return false;
        }
        drop(history);
        self.footer.set_status_ok(if undo {
            "Undid search change."
        } else {
            "Redid search change."
        });
        self.refresh();
        true
    }

    fn toggle(
        self: &Rc<Self>,
        group: &GtkBox,
        title: &str,
        detail: &str,
        field: fn(&mut SearchConfig) -> &mut bool,
    ) {
        let (row, controls) = make_setting_row(title, detail);
        let switch = ui::settings::toggle(false);
        let page = Rc::downgrade(self);
        switch.connect_active_notify(move |sw| {
            if let Some(page) = page.upgrade().filter(|p| !p.syncing.get()) {
                page.change(|cfg| *field(cfg) = sw.is_active());
            }
        });
        controls.add(&switch);
        group.add(&row);
        self.controls.borrow_mut().push(Box::new(move |cfg| {
            switch.set_active(*field(cfg));
        }));
    }

    fn shortcut(
        self: &Rc<Self>,
        group: &GtkBox,
        title: &'static str,
        example: fn(&SearchConfig) -> String,
        field: fn(&mut SearchConfig) -> &mut Vec<String>,
    ) {
        let (row, controls, sample) = shortcut_row(title);
        let edit = ui::button("Off", Action::Secondary);
        edit.set_valign(gtk::Align::Center);
        edit.set_tooltip_text(Some(&format!("Edit {title}")));
        let value = edit.child().and_downcast::<gtk::Label>().unwrap();
        value.set_ellipsize(gtk::pango::EllipsizeMode::End);
        value.set_max_width_chars(20);
        let page = Rc::downgrade(self);
        edit.connect_clicked(move |opener| {
            let Some(page) = page.upgrade() else { return };
            let aliases = field(&mut page.current()).join(", ");
            page.dialog(
                opener,
                title,
                "Separate shortcuts with commas. Clear the field to turn this shortcut off.",
                &[("Shortcuts", aliases)],
                move |cfg, values| *field(cfg) = words(&values[0]),
            );
        });
        controls.add(&edit);
        group.add(&row);
        self.controls.borrow_mut().push(Box::new(move |cfg| {
            let example = example(cfg);
            let aliases = field(cfg);
            if let Some(first) = aliases.first() {
                value.set_text(&aliases.join(", "));
                sample.set_text(&format!("{first} {example}"));
            } else {
                value.set_text("Off");
                sample.set_text("Add a shortcut to enable this action.");
            }
            if let Some(a) = edit.accessible() {
                a.set_name(&format!("Edit {title} shortcuts, {}", value.text()));
            }
        }));
    }

    fn dialog(
        self: &Rc<Self>,
        opener: &Button,
        title: &str,
        help: &str,
        fields: &[(&str, String)],
        edit: impl Fn(&mut SearchConfig, &[String]) + 'static,
    ) {
        let card = ui::dialog::card(true);
        let form = ui::column(ui::GAP);
        form.add(&ui::label(title, "kanso-subtitle"));
        form.add(&ui::supporting(help));
        let mut entries = Vec::new();
        for (label, value) in fields {
            let entry = ui::entry();
            entry.set_width_chars(28);
            entry.set_activates_default(true);
            entry.set_text(value);
            let (row, controls) = make_setting_row(label, "");
            controls.add(&entry);
            form.add(&row);
            entries.push(entry);
        }
        let error = ui::styled(ui::supporting(""), "ku-error");
        error.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
        error.set_no_show_all(true);
        form.add(&error);
        card.add(&form);
        let actions = ui::row();
        actions.set_halign(gtk::Align::End);
        let cancel = ui::button("Cancel", Action::Secondary);
        let save = ui::button("Save", Action::Primary);
        actions.add(&cancel);
        actions.add(&save);
        card.add(&actions);

        let base = self.current();
        let fields = Rc::new(entries);
        let draft = {
            let fields = fields.clone();
            let base = base.clone();
            Rc::new(move || {
                let values: Vec<_> = fields.iter().map(|e| e.text().trim().to_owned()).collect();
                let mut cfg = base.clone();
                edit(&mut cfg, &values);
                cfg
            })
        };
        for entry in fields.iter() {
            let check = Rc::downgrade(&draft);
            let save = save.downgrade();
            let error = error.clone();
            let entries = Rc::downgrade(&fields);
            entry.connect_changed(move |entry| {
                let (Some(check), Some(save)) = (check.upgrade(), save.upgrade()) else {
                    return;
                };
                let result = check().validate();
                if let Some(entries) = entries.upgrade() {
                    for e in entries.iter() {
                        e.style_context().remove_class("error");
                    }
                }
                save.set_sensitive(result.is_ok());
                error.set_visible(result.is_err());
                if let Err(err) = result {
                    error.set_text(&err);
                    entry.style_context().add_class("error");
                }
            });
        }
        save.set_sensitive(draft().validate().is_ok());
        let page = self.clone();
        save.connect_clicked(move |button| {
            let result = if page.current() != base {
                Err("The settings changed. Cancel and reopen this editor.".into())
            } else {
                page.save(draft())
            };
            if let Err(err) = result {
                button.stop_signal_emission_by_name("clicked");
                error.set_text(&err);
                error.show();
            }
        });
        ui::dialog::present(
            opener,
            title,
            &card,
            &cancel,
            &save,
            false,
            fields[0].upcast_ref(),
        );
    }
}

// These rows can contain arbitrary engine names and long single-word
// shortcuts. Allow text to wrap while keeping the action buttons in view.
fn shortcut_row(title: &str) -> (GtkBox, GtkBox, gtk::Label) {
    let row = ui::row();
    row.set_height_request(56);
    let labels = ui::column(3);
    labels.set_valign(gtk::Align::Center);
    let name = ui::label(title, "kanso-body-lg kanso-setting-title");
    name.set_line_wrap(true);
    name.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
    let sample = ui::supporting("");
    sample.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
    labels.add(&name);
    labels.add(&sample);
    row.pack_start(&labels, true, true, 0);
    let controls = ui::row();
    controls.set_spacing(8);
    controls.set_valign(gtk::Align::Center);
    bind_setting_label_highlight(&name, &controls);
    row.add(&controls);
    (row, controls, sample)
}

fn words(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Providers {
    Web,
    Assistants,
}

impl Providers {
    fn list(self, cfg: &mut SearchConfig) -> &mut Vec<WebEngine> {
        match self {
            Self::Web => &mut cfg.engines,
            Self::Assistants => &mut cfg.assistants,
        }
    }
}

fn engine_dialog(kind: Providers, page: &Rc<Page>, opener: &Button, index: Option<usize>) {
    let mut cfg = page.current();
    let engines = kind.list(&mut cfg);
    let engine = index.map(|i| &engines[i]);
    let ai = kind == Providers::Assistants;
    page.dialog(
        opener,
        match (ai, engine.is_some()) {
            (true,true) => "Edit assistant", (true,false) => "Add assistant",
            (false,true) => "Edit search engine", (false,false) => "Add search engine",
        },
        if ai { "Include {query} once to send the prompt in the URL. Omit it to copy and open. Use HTTPS or local HTTP. Separate shortcuts with commas or clear them to disable." } else {
        "Include {query} in the HTTPS address. Separate shortcuts with commas or clear them to turn this engine off." },
        &[
            ("Name", engine.map_or_else(String::new, |e| e.name.clone())),
            ("Shortcuts", engine.map_or_else(String::new, |e| e.aliases.join(", "))),
            (if ai { "Assistant URL" } else { "Search URL" }, engine.map_or_else(String::new, |e| e.url.clone())),
        ],
        move |cfg, v| {
            let engine = WebEngine { name: v[0].clone(), aliases: words(&v[1]), url: v[2].clone() };
            if let Some(i) = index {
                if ai {
                    cfg.set_assistant(i, Some(engine));
                } else {
                    cfg.engines[i] = engine;
                }
            } else {
                kind.list(cfg).push(engine);
            }
        },
    );
}

fn web_search(page: &Rc<Page>) -> GtkBox {
    let group = make_section(
        "Web search",
        Some("Type a shortcut and your query. Press Enter to open the results in your browser."),
    );
    page.toggle(
        &group,
        "Offer a web search",
        "When nothing matches locally, suggest the first enabled engine.",
        |cfg| &mut cfg.web_fallback,
    );
    provider_list(page, &group, Providers::Web);
    group
}

fn assistants(page: &Rc<Page>) -> GtkBox {
    let group = make_section("AI assistants", Some("Enter opens your browser. Direct links may submit immediately and appear in browser history. Copy and open replaces the clipboard so you can paste with Ctrl+V."));
    page.shortcut(
        &group,
        "Default shortcut",
        |_| "explain snapshots".into(),
        |c| &mut c.ai,
    );
    let (row, controls) = make_setting_row(
        "Default assistant",
        "Choose None to keep the default shortcut unassigned.",
    );
    let picker = ui::Dropdown::new(&[], "");
    picker.set_width(180);
    controls.add(&picker.button);
    group.add(&row);
    let target = Rc::downgrade(page);
    picker.connect_selected(move |i, _| {
        if let Some(page) = target.upgrade().filter(|p| !p.syncing.get()) {
            page.change(|cfg| {
                cfg.default_assistant = i.checked_sub(1).and_then(|n| {
                    cfg.assistants
                        .iter()
                        .filter_map(|a| a.aliases.first())
                        .nth(n)
                        .cloned()
                });
            });
        }
    });
    page.controls.borrow_mut().push(Box::new(move |cfg| {
        let mut names = vec!["None".to_string()];
        names.extend(
            cfg.assistants
                .iter()
                .filter(|a| !a.aliases.is_empty())
                .map(|a| a.name.clone()),
        );
        picker.button.set_sensitive(names.len() > 1);
        picker.set_options(
            &names,
            cfg.selected_assistant().map_or("None", |a| a.name.as_str()),
        );
    }));
    provider_list(page, &group, Providers::Assistants);
    group
}

fn provider_list(page: &Rc<Page>, group: &GtkBox, kind: Providers) {
    let ai = kind == Providers::Assistants;
    let list = ui::column(4);
    let add = ui::button(
        if ai {
            "Add assistant"
        } else {
            "Add search engine"
        },
        Action::Secondary,
    );
    add.set_halign(gtk::Align::Start);
    let weak = Rc::downgrade(page);
    add.connect_clicked(move |b| {
        if let Some(page) = weak.upgrade() {
            engine_dialog(kind, &page, b, None);
        }
    });
    group.add(&list);
    group.add(&add);

    let weak = Rc::downgrade(page);
    let previous = RefCell::new(Vec::new());
    page.controls.borrow_mut().push(Box::new(move |cfg| {
        let engines = kind.list(cfg);
        if *previous.borrow() == *engines {
            return;
        }
        previous.replace(engines.clone());
        for child in list.children() {
            list.remove(&child);
        }
        for (i, engine) in engines.iter().enumerate() {
            let detail = if engine.aliases.is_empty() {
                "Off".into()
            } else {
                engine.aliases.join(", ")
            };
            let (row, controls, sample) = shortcut_row(&engine.name);
            if ai && !engine.aliases.is_empty() {
                let mode = if engine.direct() {
                    "Direct link"
                } else {
                    "Copy and open"
                };
                sample.set_text(&format!("{detail} · {mode}"));
            } else {
                sample.set_text(&detail);
            }
            let edit = ui::icon_button("document-edit-symbolic", &format!("Edit {}", engine.name));
            let remove =
                ui::icon_button("list-remove-symbolic", &format!("Remove {}", engine.name));
            let target = weak.clone();
            edit.connect_clicked(move |b| {
                if let Some(page) = target.upgrade() {
                    engine_dialog(kind, &page, b, Some(i));
                }
            });
            let target = weak.clone();
            remove.connect_clicked(move |_| {
                if let Some(page) = target.upgrade() {
                    page.change(|cfg| {
                        if ai {
                            cfg.set_assistant(i, None);
                        } else {
                            cfg.engines.remove(i);
                        }
                    });
                }
            });
            if !ai && i > 0 && !engine.aliases.is_empty() {
                let first = ui::icon_button(
                    "go-top-symbolic",
                    &format!("Move {} to the top", engine.name),
                );
                let target = weak.clone();
                first.connect_clicked(move |_| {
                    if let Some(page) = target.upgrade() {
                        page.change(|cfg| cfg.engines[..=i].rotate_right(1));
                    }
                });
                controls.add(&first);
            }
            controls.add(&edit);
            controls.add(&remove);
            list.add(&row);
        }
        list.show_all();
    }));
}

fn language_dialog(page: &Rc<Page>, opener: &Button, index: Option<usize>) {
    let cfg = page.current();
    let item = index.map(|i| &cfg.languages[i]);
    page.dialog(
        opener,
        if item.is_some() { "Edit language" } else { "Add language" },
        "Use a language tag like ja or pt-BR. Aliases follow the translation shortcut. Direct shortcuts like !ja work on their own. Separate names with commas.",
        &[
            ("Target tag", item.map_or_else(String::new, |l| l.code.clone())),
            ("Aliases", item.map_or_else(String::new, |l| l.aliases.join(", "))),
            ("Direct shortcuts", item.map_or_else(String::new, |l| l.shortcuts.join(", "))),
        ],
        move |cfg, v| {
            let language = Language { code: v[0].clone(), aliases: words(&v[1]), shortcuts: words(&v[2]) };
            if let Some(i) = index {
                cfg.languages[i] = language;
            } else {
                cfg.languages.push(language);
            }
        },
    );
}

fn language_picker(page: &Rc<Page>, group: &GtkBox) {
    let filter = ui::styled(gtk::SearchEntry::new(), "ku-entry kanso-body");
    filter.set_placeholder_text(Some("Name or code"));
    let (filter_row, filter_controls) = make_setting_row("Language shortcuts", "");
    filter_controls.add(&filter);
    group.add(&filter_row);

    let dropdown = ui::Dropdown::new(&[], "");
    dropdown.set_width(210);
    let (row, controls) = make_setting_row("Target language", "");
    let edit = ui::icon_button("document-edit-symbolic", "Edit language shortcuts");
    let reset = ui::icon_button("edit-undo-symbolic", "Restore language defaults");
    let remove = ui::icon_button("list-remove-symbolic", "Remove language");
    let add = ui::button("Add language", Action::Secondary);
    add.set_halign(gtk::Align::Start);
    controls.add(&dropdown.button);
    controls.add(&edit);
    controls.add(&reset);
    controls.add(&remove);
    group.add(&row);
    let preview = ui::supporting("");
    preview.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
    group.add(&preview);
    group.add(&add);

    let selected = Rc::new(RefCell::new("ja".to_string()));
    let options = Rc::new(RefCell::new(Vec::<String>::new()));
    let target = Rc::downgrade(page);
    let active = selected.clone();
    let codes = options.clone();
    dropdown.connect_selected(move |i, _| {
        if let Some(page) = target.upgrade() {
            active.replace(codes.borrow()[i].clone());
            page.refresh();
        }
    });
    let target = Rc::downgrade(page);
    let active = selected.clone();
    filter.connect_changed(move |filter| {
        if let Some(page) = target.upgrade() {
            let query = filter.text().trim().to_lowercase();
            for language in &page.history.borrow().current().languages {
                if language.code.to_lowercase() == query
                    || language
                        .aliases
                        .iter()
                        .chain(&language.shortcuts)
                        .any(|a| a.to_lowercase() == query)
                {
                    active.replace(language.code.clone());
                    break;
                }
            }
            page.refresh();
        }
    });
    let target = Rc::downgrade(page);
    add.connect_clicked(move |b| {
        if let Some(page) = target.upgrade() {
            language_dialog(&page, b, None);
        }
    });
    let target = Rc::downgrade(page);
    let active = selected.clone();
    edit.connect_clicked(move |b| {
        if let Some(page) = target.upgrade() {
            if let Some(i) = page
                .current()
                .languages
                .iter()
                .position(|l| l.code == *active.borrow())
            {
                language_dialog(&page, b, Some(i));
            }
        }
    });
    let target = Rc::downgrade(page);
    let active = selected.clone();
    remove.connect_clicked(move |_| {
        if let Some(page) = target.upgrade() {
            page.change(|cfg| cfg.languages.retain(|l| l.code != *active.borrow()));
        }
    });
    let target = Rc::downgrade(page);
    let active = selected.clone();
    reset.connect_clicked(move |_| {
        if let Some(page) = target.upgrade() {
            if let Some(default) = default_languages()
                .into_iter()
                .find(|l| l.code.eq_ignore_ascii_case(&active.borrow()))
            {
                page.change(|cfg| {
                    if let Some(lang) = cfg
                        .languages
                        .iter_mut()
                        .find(|l| l.code.eq_ignore_ascii_case(&default.code))
                    {
                        *lang = default;
                    }
                });
            }
        }
    });

    page.controls.borrow_mut().push(Box::new(move |cfg| {
        let query = filter.text().trim().to_lowercase();
        let mut matches = Vec::new();
        for lang in &cfg.languages {
            let title = language_name(&lang.code).map_or_else(
                || lang.code.clone(),
                |name| format!("{name} ({})", lang.code),
            );
            if title.to_lowercase().contains(&query)
                || lang
                    .aliases
                    .iter()
                    .chain(&lang.shortcuts)
                    .any(|s| s.to_lowercase().contains(&query))
            {
                matches.push((title, lang));
            }
        }
        matches.sort_by(|a, b| a.0.cmp(&b.0));
        options.replace(matches.iter().map(|(_, l)| l.code.clone()).collect());
        let labels: Vec<_> = matches.iter().map(|(title, _)| title.clone()).collect();
        controls.set_sensitive(!labels.is_empty());
        let Some((title, lang)) = matches
            .iter()
            .find(|(_, l)| l.code == *selected.borrow())
            .or_else(|| matches.first())
        else {
            dropdown.set_options(&[], "");
            preview.set_text("No languages match. Clear the filter or add a language.");
            return;
        };
        selected.replace(lang.code.clone());
        dropdown.set_options(&labels, title);
        reset.set_sensitive(language_name(&lang.code).is_some());
        let mut examples = Vec::new();
        if let (Some(trigger), Some(alias)) = (cfg.translate.first(), lang.aliases.first()) {
            examples.push(format!("“{trigger} {alias} hello”"));
        }
        if let Some(shortcut) = lang.shortcuts.first() {
            examples.push(format!("“{shortcut} hello”"));
        }
        let mut text = if examples.is_empty() {
            "No active shortcut.".into()
        } else {
            format!("Try {}.", examples.join(" or "))
        };
        if !lang.aliases.is_empty() {
            text.push_str(&format!(" Aliases include {}.", lang.aliases.join(", ")));
        }
        if !lang.shortcuts.is_empty() {
            text.push_str(&format!(
                " Direct shortcuts include {}.",
                lang.shortcuts.join(", ")
            ));
        }
        preview.set_text(&text);
    }));
}

fn translation(page: &Rc<Page>) -> GtkBox {
    let group = make_section(
        "Translation",
        Some("Choose where to translate text and which shortcuts select each language."),
    );
    for (title, inline) in [("Browser translation", false), ("Inline translation", true)] {
        let (row, controls) = make_setting_row(
            title,
            if inline {
                "When enabled, sends text to LibreTranslate as you type a translation. Ctrl+Enter opens it in your browser."
            } else {
                "Choose the website that opens for translations."
            },
        );
        let button = ui::button("", Action::Secondary);
        let target = Rc::downgrade(page);
        button.connect_clicked(move |opener| {
            let Some(page) = target.upgrade() else { return };
            let cfg = page.current();
            if inline {
                page.dialog(opener, title, "LibreTranslate receives text as you type a translation. Use HTTPS or a local server like http://localhost:5000/translate. Leave blank to turn it off.",
                    &[("Endpoint", cfg.inline_url)], |cfg, v| cfg.inline_url.clone_from(&v[0]));
            } else {
                page.dialog(opener, title, "Include {lang} for the target language and {query} for the text in the HTTPS address.",
                    &[("Translation URL", cfg.translation_url)], |cfg, v| cfg.translation_url.clone_from(&v[0]));
            }
        });
        controls.add(&button);
        group.add(&row);
        page.controls.borrow_mut().push(Box::new(move |cfg| {
            let url = if inline {
                &cfg.inline_url
            } else {
                &cfg.translation_url
            };
            let host = url
                .split_once("://")
                .and_then(|(_, path)| path.split(['/', '?', '#']).next())
                .unwrap_or("Off");
            button.set_label(host);
            if let Some(label) = button.child().and_downcast::<gtk::Label>() {
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                label.set_max_width_chars(22);
            }
            button.set_tooltip_text(Some(&format!("Edit {}", title.to_lowercase())));
        }));
    }
    language_picker(page, &group);
    group
}

pub fn build_launcher_page(paths: &KansoPaths) -> BuiltPage {
    let (root, scroller, body, footer) = make_page_scaffold_with_undo(
        "Launcher Search",
        &[
            ("Shortcuts", "launcher#shortcuts"),
            ("Web search", "launcher#web"),
            ("AI assistants", "launcher#ai"),
            ("Translation", "launcher#translation"),
            ("Search results", "launcher#sources"),
        ],
        "",
    );
    let page = Rc::new(Page {
        dir: paths.xdg_kanso_dir(),
        history: RefCell::new(UndoStack::new(SearchConfig::default())),
        footer,
        controls: RefCell::new(Vec::new()),
        syncing: Cell::new(false),
    });
    let shortcuts = make_section(
        "Shortcuts",
        Some("Type a shortcut and a space in the launcher. Select a shortcut here to edit it."),
    );
    page.shortcut(
        &shortcuts,
        "Find files in Home",
        |_| "report.pdf".into(),
        |c| &mut c.files,
    );
    page.shortcut(
        &shortcuts,
        "Translate",
        |cfg| {
            let target = cfg
                .languages
                .iter()
                .find(|l| l.code == "ja" && !l.aliases.is_empty())
                .or_else(|| cfg.languages.iter().find(|l| !l.aliases.is_empty()));
            target.map_or_else(|| "…".into(), |l| format!("{} hello", l.aliases[0]))
        },
        |c| &mut c.translate,
    );
    page.shortcut(
        &shortcuts,
        "Calculator",
        |_| "3 * 12".into(),
        |c| &mut c.calculator,
    );
    page.shortcut(
        &shortcuts,
        "World clock",
        |_| "Tokyo".into(),
        |c| &mut c.time,
    );
    page.shortcut(
        &shortcuts,
        "Run a command",
        |_| "foot".into(),
        |c| &mut c.command,
    );
    body.add(&shortcuts);
    let web = web_search(&page);
    body.add(&web);
    let ai = assistants(&page);
    body.add(&ai);
    let translation = translation(&page);
    body.add(&translation);
    let sources = make_section(
        "Search results",
        Some("Choose what the launcher can find alongside apps."),
    );
    page.toggle(&sources, "Settings", "", |c| &mut c.settings);
    page.toggle(&sources, "Open windows", "", |c| &mut c.windows);
    page.toggle(&sources, "System actions", "", |c| &mut c.actions);
    page.toggle(&sources, "Places", "", |c| &mut c.places);
    page.toggle(&sources, "Recent files", "", |c| &mut c.recent);
    page.toggle(
        &sources,
        "Learn from app launches",
        "Use local app history to rank matches.",
        |c| &mut c.history,
    );
    page.toggle(
        &sources,
        "Calculate as you type",
        "Try 15% of 340 or 72f to c.",
        |c| &mut c.math,
    );
    page.toggle(&sources, "Color conversion", "Try #3b82f6.", |c| {
        &mut c.colors
    });
    page.toggle(
        &sources,
        "File and folder paths",
        "Open a path like ~/Downloads.",
        |c| &mut c.paths,
    );
    page.toggle(
        &sources,
        "Web addresses",
        "Open HTTP and HTTPS links in your browser.",
        |c| &mut c.urls,
    );
    body.add(&sources);

    let reset = ui::button("Restore search defaults", Action::Secondary);
    reset.set_halign(gtk::Align::End);
    let target = Rc::downgrade(&page);
    reset.connect_clicked(move |_| {
        if let Some(page) = target.upgrade() {
            page.change(|cfg| *cfg = SearchConfig::default());
        }
    });
    body.add(&reset);
    for (button, undo) in [
        (&page.footer.undo_btn, true),
        (&page.footer.redo_btn, false),
    ] {
        let target = Rc::downgrade(&page);
        button.connect_clicked(move |_| {
            if let Some(page) = target.upgrade() {
                page.step(undo);
            }
        });
    }
    page.reload();
    let undo = page.clone();
    let redo = page.clone();
    let clear = page.clone();
    BuiltPage {
        root: root.upcast(),
        scroller,
        undo: Some(PageUndoHandle::new(
            move || undo.step(true),
            move || redo.step(false),
            move || {
                let cfg = clear.current();
                clear.history.borrow_mut().reset(cfg);
                clear.footer.update_sensitivity(false, false);
            },
        )),
        reload: Some(Rc::new(move || page.reload())),
        anchors: Default::default(),
    }
    .with_anchor("sources", &sources)
    .with_anchor("shortcuts", &shortcuts)
    .with_anchor("web", &web)
    .with_anchor("ai", &ai)
    .with_anchor("translation", &translation)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descendants<T: IsA<gtk::Widget>>(root: &gtk::Widget) -> Vec<T> {
        let mut out = Vec::new();
        if let Ok(item) = root.clone().downcast::<T>() {
            out.push(item);
        } else if let Some(container) = root.downcast_ref::<gtk::Container>() {
            for child in container.children() {
                out.extend(descendants::<T>(&child));
            }
        }
        out
    }

    fn button(root: &gtk::Widget, label: &str) -> Button {
        descendants::<Button>(root)
            .into_iter()
            .find(|b| {
                b.label().as_deref() == Some(label) || b.tooltip_text().as_deref() == Some(label)
            })
            .unwrap_or_else(|| panic!("missing button {label}"))
    }

    fn open(opener: &Button) -> (Vec<gtk::Entry>, Button, Button) {
        opener.emit_clicked();
        let dialog = gtk::Window::list_toplevels()
            .into_iter()
            .find(|w| w.is_visible() && w.style_context().has_class("ku-dialog-window"))
            .unwrap();
        (
            descendants(&dialog),
            button(&dialog, "Save"),
            button(&dialog, "Cancel"),
        )
    }

    fn click(button: Button) {
        button.emit_clicked();
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn edit_search_preferences() {
        ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let paths = KansoPaths::new(KansoPaths::from_env().home.join("search-test"), "/");
        let dir = paths.xdg_kanso_dir();
        let config = || SearchConfig::load(&dir).unwrap();
        let page = build_launcher_page(&paths);
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        let host = gtk::Overlay::new();
        host.add(&page.root);
        window.add(&host);
        window.show_all();

        let files = &descendants::<Button>(&page.anchors["shortcuts"])[0];
        let (fields, save, cancel) = open(files);
        fields[0].set_text("!YT");
        assert!(!save.is_sensitive());
        click(cancel);
        assert!(!dir.join(kanso_search_config::FILE_NAME).exists());
        let (fields, save, _) = open(files);
        fields[0].set_text("find, files");
        assert!(save.is_sensitive());
        click(save);
        assert_eq!(config().files, ["find", "files"]);
        let history = page.undo.as_ref().unwrap();
        assert!(history.undo());
        assert_eq!(config().files, ["f"]);
        assert!(history.redo());
        assert_eq!(config().files, ["find", "files"]);
        let (fields, save, _) = open(files);
        fields[0].set_text("");
        click(save);
        assert!(config().files.is_empty());
        assert!(history.undo());
        let first_source = &descendants::<gtk::Switch>(&page.anchors["sources"])[0];
        first_source.set_active(false);
        assert!(!config().settings);
        assert!(history.undo());
        assert!(first_source.is_active());

        let translation = &page.anchors["translation"];
        let filter = &descendants::<gtk::SearchEntry>(translation)[0];
        filter.set_text("jp");
        let (fields, save, _) = open(&button(translation, "Edit language shortcuts"));
        assert_eq!(fields[0].text(), "ja");
        fields[1].set_text("ja, japanese, nippon, jp");
        fields[2].set_text("files");
        assert!(!save.is_sensitive());
        fields[2].set_text("!ja, !jp");
        assert!(save.is_sensitive());
        click(save);
        let jp = config()
            .languages
            .into_iter()
            .find(|l| l.code == "ja")
            .unwrap();
        assert_eq!(jp.shortcuts, ["!ja", "!jp"]);
        assert!(jp.aliases.contains(&"nippon".to_string()));
        click(button(translation, "Restore language defaults"));
        assert_eq!(config().languages, default_languages());
        let (fields, save, _) = open(&button(translation, "Add language"));
        fields[0].set_text("fr-CA");
        fields[1].set_text("fr-ca, québécois");
        fields[2].set_text("!frca");
        assert!(save.is_sensitive());
        click(save);
        filter.set_text("québécois");
        let (fields, _, cancel) = open(&button(translation, "Edit language shortcuts"));
        assert_eq!(fields[0].text(), "fr-CA");
        click(cancel);
        click(button(translation, "Remove language"));
        assert_eq!(config().languages, default_languages());
        let (fields, save, _) = open(&button(translation, "Edit inline translation"));
        fields[0].set_text("http://example.org/translate");
        assert!(!save.is_sensitive());
        fields[0].set_text("http://localhost:5000/translate");
        assert!(save.is_sensitive());
        click(save);
        assert_eq!(config().inline_url, "http://localhost:5000/translate");
        assert!(history.undo());
        assert!(config().inline_url.is_empty());

        let ai = &page.anchors["ai"];
        let picker = &descendants::<gtk::ComboBoxText>(ai)[0];
        assert_eq!(picker.active_text().as_deref(), Some("None"));
        picker.set_active(Some(2));
        assert_eq!(config().selected_assistant().unwrap().name, "Grok");
        picker.set_active(Some(0));
        assert!(config().selected_assistant().is_none());
        let (fields, save, _) = open(&button(ai, "Add assistant"));
        fields[0].set_text("Local");
        fields[1].set_text("!gpt");
        fields[2].set_text("http://localhost:8080/?q={query}");
        assert!(!save.is_sensitive());
        fields[1].set_text("!mine, !local");
        assert!(save.is_sensitive());
        click(save);
        assert!(config().assistants.last().unwrap().direct());
        picker.set_active(Some(config().assistants.len() as u32));
        assert_eq!(config().selected_assistant().unwrap().name, "Local");
        let (fields, save, _) = open(&button(ai, "Edit Local"));
        fields[2].set_text("http://localhost:8080/");
        click(save);
        assert!(!config().assistants.last().unwrap().direct());
        click(button(ai, "Remove Local"));
        assert!(config().default_assistant.is_none());
        assert_eq!(picker.active_text().as_deref(), Some("None"));
        assert_eq!(config().assistants, SearchConfig::default().assistants);
        let web = &page.anchors["web"];
        let (fields, save, _) = open(&button(web, "Add search engine"));
        fields[0].set_text("Example");
        fields[1].set_text("!e, !ex");
        fields[2].set_text("https://example.org/");
        assert!(!save.is_sensitive());
        fields[2].set_text("https://example.org/?q={query}");
        assert!(save.is_sensitive());
        click(save);
        click(button(web, "Move Example to the top"));
        assert_eq!(config().engines[0].aliases, ["!e", "!ex"]);
        click(button(web, "Remove Example"));
        assert_eq!(config().engines, SearchConfig::default().engines);

        let mut external = config();
        external.recent = false;
        external.save(&dir).unwrap();
        assert!(!history.undo());
        assert_eq!(config(), external);
        page.reload.unwrap()();
        assert_eq!(config(), external);
        assert!(!history.undo());
        window.close();
    }
}
