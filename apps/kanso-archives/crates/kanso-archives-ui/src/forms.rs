use crate::{
    browser,
    engine::{self, Options, Replacement},
    window::*,
};
use gtk::{gio, prelude::*};
use kanso_ui::{self as ui, file_picker, Action};
use std::path::{Path, PathBuf};

fn space_hint(field: &gtk::Entry, heading: &gtk::Box, needed: u64, extract: &gtk::Button) {
    use gtk::glib;
    use std::time::Duration;
    if needed == 0 {
        return;
    }
    let warning = ui::label("", "kanso-body archive-space-warning");
    warning.set_ellipsize(gtk::pango::EllipsizeMode::End);
    warning.set_max_width_chars(1);
    warning.set_xalign(1.);
    heading.pack_start(&warning, true, true, 0);
    let pending = std::cell::RefCell::new(None::<glib::JoinHandle<()>>);
    let button = extract.downgrade();
    let refresh = move |entry: &gtk::Entry| {
        if let Some(old) = pending.take() {
            old.abort();
        }
        let Some(extract) = button.upgrade() else {
            return;
        };
        warning.set_text("");
        warning.set_tooltip_text(None);
        extract.set_sensitive(true);
        let path = PathBuf::from(entry.text().as_str());
        if !path.is_absolute() {
            return;
        }
        let label = warning.downgrade();
        let button = button.clone();
        pending.replace(Some(glib::MainContext::default().spawn_local(async move {
            glib::timeout_future(Duration::from_millis(150)).await;
            let file = gio::File::for_path(path);
            loop {
                if button.upgrade().is_none() {
                    return;
                }
                let free = file
                    .query_filesystem_info_future("filesystem::free", glib::Priority::DEFAULT)
                    .await
                    .ok()
                    .filter(|info| info.has_attribute("filesystem::free"))
                    .map(|info| info.attribute_uint64("filesystem::free"));
                let (Some(label), Some(extract)) = (label.upgrade(), button.upgrade()) else {
                    return;
                };
                let Some(free) = free.filter(|free| *free < needed) else {
                    label.set_text("");
                    label.set_tooltip_text(None);
                    extract.set_sensitive(true);
                    return;
                };
                let text = format!(
                    "⚠ Not enough space · {} needed, {} free",
                    size(needed),
                    size(free)
                );
                extract.set_sensitive(false);
                label.set_text(&text);
                label.set_tooltip_text(Some(&text));
                // Recheck only while blocked, without keeping the form alive.
                drop(label);
                drop(extract);
                glib::timeout_future(Duration::from_secs(2)).await;
            }
        })));
    };
    refresh(field);
    field.connect_changed(refresh);
}

fn destination(app: &App, folder: &Path, extraction: Option<(u64, &gtk::Button)>) -> gtk::Entry {
    let line = ui::row();
    let field = ui::entry();
    field.set_text(&folder.to_string_lossy());
    field.set_hexpand(true);
    line.add(&field);
    let w = app.win.clone();
    let entry = field.clone();
    line.add(&action("Browse…", Action::Secondary, move || {
        let picker = file_picker::open(&w, "Destination", "Select");
        picker.set_action(gtk::FileChooserAction::SelectFolder);
        picker.set_current_folder(entry.text().as_str());
        if let Some(dir) = file_picker::run_one(picker) {
            entry.set_text(&dir.to_string_lossy())
        }
    }));
    let heading = ui::row();
    heading.add(&ui::body("Destination"));
    if let Some((bytes, button)) = extraction {
        space_hint(&field, &heading, bytes, button);
    }
    app.page.add(&heading);
    app.page.add(&line);
    field
}
fn password(value: &str) -> gtk::Entry {
    let field = ui::entry();
    field.set_visibility(false);
    let side = gtk::EntryIconPosition::Secondary;
    field.set_icon_from_icon_name(side, Some("view-reveal-symbolic"));
    field.set_icon_tooltip_text(side, Some("Show password"));
    field.connect_icon_press(move |entry, _, _| {
        let show = !gtk::prelude::EntryExt::is_visible(entry);
        entry.set_visibility(show);
        entry.set_icon_from_icon_name(
            side,
            Some(if show {
                "view-conceal-symbolic"
            } else {
                "view-reveal-symbolic"
            }),
        );
        entry.set_icon_tooltip_text(
            side,
            Some(if show {
                "Hide password"
            } else {
                "Show password"
            }),
        );
    });
    field.set_input_purpose(gtk::InputPurpose::Password);
    field.set_placeholder_text(Some("Archive password (if encrypted)"));
    field.set_tooltip_text(Some(
        "Enter the password used to encrypt the archive. Leave blank for unencrypted files.",
    ));
    field.set_text(value);
    field
}
pub fn advanced(parent: &gtk::Box) -> gtk::Box {
    let expander = gtk::Expander::new(Some("Advanced options"));
    let content = ui::column(ui::GAP);
    expander.add(&content);
    parent.add(&expander);
    content
}
fn buttons(app: &App, go: &gtk::Button) -> gtk::Box {
    let w = app.win.clone();
    action_row(
        app,
        go,
        action("Cancel", Action::Secondary, move || w.close()),
    )
}
fn action_row(app: &App, go: &gtk::Button, secondary: gtk::Button) -> gtk::Box {
    let row = ui::row();
    row.pack_end(go, false, false, 0);
    row.pack_end(&secondary, false, false, 0);
    app.page.pack_end(&row, false, false, 0);
    go.set_can_default(true);
    app.win.set_default(Some(go));
    row
}
fn completion_actions(app: &App, row: &gtk::Box, location: &Path) {
    let a = app.clone();
    let dir = if location.is_dir() {
        location
    } else {
        location.parent().unwrap_or(location)
    }
    .to_owned();
    row.add(&action("Show in Files", Action::Secondary, move || {
        let uri = gio::File::for_path(&dir).uri();
        if let Err(e) = gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>) {
            a.message(&e.to_string());
        }
    }));
    let w = app.win.clone();
    let close = action("Done", Action::Primary, move || w.close());
    row.pack_end(&close, false, false, 0);
    close.set_can_default(true);
    app.win.set_default(Some(&close));
    row.show_all();
    close.grab_focus();
}
fn write(app: &App, paths: Vec<PathBuf>, dest: PathBuf, options: Options) {
    app.run(
        "Creating archive…",
        move |j| engine::create(&paths, &dest, &options, j),
        |app, path| {
            app.reset("Kanso Archives", false);
            app.page.add(&ui::label("Archive created", "kanso-heading"));
            app.message(&path.display().to_string());
            app.bar.set_fraction(1.);
            let row = ui::row();
            let a = app.clone();
            let file = path.clone();
            row.add(&action("Open Archive", Action::Secondary, move || {
                browser::open(&a, Some(file.clone()), String::new())
            }));
            app.page.add(&row);
            app.show();
            completion_actions(app, &row, &path);
        },
    );
}
fn conflict(app: &App, button: &gtk::Button, paths: Vec<PathBuf>, dest: PathBuf, options: Options) {
    let card = ui::dialog::card(true);
    card.add(&ui::label("An item already exists", "kanso-heading"));
    let Ok(proposed) = engine::suggested_path(&dest) else {
        app.message("No available numbered filename.");
        return;
    };
    let next = proposed.file_name().unwrap().to_string_lossy();
    let label = short(&format!("Save as {next} to keep both items."));
    label.set_width_chars(44);
    label.set_tooltip_text(Some(&proposed.display().to_string()));
    card.add(&label);
    let line = ui::row();
    let cancel = ui::button("Cancel", Action::Secondary);
    let keep = ui::button("Save as New", Action::Primary);
    line.add(&cancel);
    if let Ok(identity) = Replacement::capture(&dest) {
        let a = app.clone();
        let files = paths.clone();
        let target = dest.clone();
        let opt = Options {
            replace: Some(identity),
            ..options.clone()
        };
        let replace = ui::button("Replace", Action::Destructive);
        replace.set_tooltip_text(Some("Move the existing file to Trash"));
        replace.connect_clicked(move |b| {
            b.toplevel()
                .unwrap()
                .downcast::<gtk::Window>()
                .unwrap()
                .close();
            write(&a, files.clone(), target.clone(), opt.clone());
        });
        line.add(&replace);
    }
    let a = app.clone();
    keep.connect_clicked(move |_| write(&a, paths.clone(), dest.clone(), options.clone()));
    line.pack_end(&keep, false, false, 0);
    card.add(&line);
    ui::dialog::present(
        button,
        "Name conflict",
        &card,
        &cancel,
        &keep,
        false,
        keep.upcast_ref(),
    );
}
pub fn quantity(field: &gtk::Entry, unit: u64) -> Option<u64> {
    field
        .text()
        .trim()
        .parse::<u64>()
        .ok()?
        .checked_mul(unit)
        .filter(|n| *n > 0)
}
pub fn create(app: &App, folder: PathBuf, paths: Vec<PathBuf>) {
    app.reset("Create Archive", false);
    let field = ui::entry();
    let name = if paths.len() == 1 {
        paths[0]
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string()
    } else {
        "Archive".into()
    };
    field.set_text(&name);
    field.set_hexpand(true);
    field.set_activates_default(true);
    let single = paths.len() == 1 && paths[0].is_file();
    let formats = if single {
        engine::FORMATS
    } else {
        &engine::FORMATS[..7]
    };
    let format = ui::menu(formats);
    format.set_width_request(150);
    format.set_active(Some(0));
    let row = ui::row();
    row.add(&field);
    row.add(&format);
    app.page.add(&ui::body("Archive name and format"));
    app.page.add(&row);
    let dir = destination(app, &folder, None);
    let level = ui::menu(&["Fast", "Balanced", "Maximum"]);
    level.set_active(Some(1));
    let pw = password("");
    let confirm = password("");
    pw.set_placeholder_text(Some("Password (optional)"));
    for field in [&pw, &confirm] {
        field.set_tooltip_text(Some("Set a password to encrypt the archive. Leave both fields blank to create it without encryption."));
    }
    confirm.set_placeholder_text(Some("Confirm password"));
    confirm.set_activates_default(true);
    let settings = ui::row();
    for field in [&pw, &confirm] {
        field.set_hexpand(true);
        settings.add(field);
    }
    app.page.add(&settings);
    let advanced = advanced(&app.page);
    advanced.add(&ui::setting("Compression level", &level));
    let volume = ui::entry();
    volume.set_placeholder_text(Some("Single file"));
    volume.set_input_purpose(gtk::InputPurpose::Digits);
    volume.set_tooltip_text(Some(
        "Leave empty for one file. Split ZIP or 7z parts are saved together in a new folder.",
    ));
    advanced.add(&ui::setting("Split into parts (MiB)", &volume));
    let split = volume.clone();
    let pass = settings.clone();
    let combo = level.clone();
    format.connect_changed(move |f| {
        split.set_sensitive(matches!(f.active(), Some(0 | 1)));
        pass.set_sensitive(matches!(f.active(), Some(0 | 1)));
        combo.set_sensitive(f.active() != Some(2));
    });
    let go = ui::button("Create", Action::Primary);
    buttons(app, &go);
    let a = app.clone();
    let inputs = paths.clone();
    go.connect_clicked(move |b| {
        if pw.is_sensitive() && pw.text() != confirm.text() {
            a.message("Passwords do not match. Re-enter the confirmation.");
            confirm.grab_focus();
            return;
        }
        let name = field.text();
        let base = name.trim();
        if base.is_empty() || base.contains('/') || matches!(base, "." | "..") {
            a.message("Enter a valid archive name.");
            return;
        }
        let ext = format.active_text().unwrap();
        let suffix = format!(".{ext}");
        let filename = if base.to_lowercase().ends_with(&suffix) {
            base.into()
        } else {
            format!("{base}{suffix}")
        };
        let dest = Path::new(dir.text().as_str()).join(filename);
        if !dest.is_absolute() {
            a.message("Choose an absolute destination folder.");
            return;
        }
        let volume_size = if volume.is_sensitive() && !volume.text().trim().is_empty() {
            let Some(n) = quantity(&volume, 1 << 20) else {
                a.message("Enter a positive whole number of MiB.");
                return;
            };
            Some(n)
        } else {
            None
        };
        let options = Options {
            volume_size,
            password: if pw.is_sensitive() {
                pw.text().to_string()
            } else {
                String::new()
            },
            level: [1, 5, 9][level.active().unwrap() as usize],
            ..Default::default()
        };
        if volume_size.is_none() && dest.symlink_metadata().is_ok() {
            conflict(&a, b, inputs.clone(), dest, options)
        } else {
            write(&a, inputs.clone(), dest, options)
        }
    });
    app.show();
    app.run(
        "Measuring selection…",
        move |j| engine::estimate(&paths, j),
        |a, (n, bytes)| {
            a.info.set_text(&format!(
                "{n} items   •   {} before compression",
                size(bytes)
            ))
        },
    );
}
pub fn prompt_password(
    app: &App,
    path: PathBuf,
    ready: impl FnOnce(&App, String, Vec<engine::Item>, u64) + 'static,
) {
    use std::{cell::RefCell, rc::Rc};
    app.reset("Unlock Archive", false);
    app.page.add(&short(
        &path.file_name().unwrap_or_default().to_string_lossy(),
    ));
    let field = password("");
    field.set_placeholder_text(Some("Archive password"));
    field.set_tooltip_text(Some("Enter the password used to encrypt this archive."));
    field.set_activates_default(true);
    app.page.add(&field);
    let go = ui::button("Unlock", Action::Primary);
    buttons(app, &go);
    let ready = Rc::new(RefCell::new(Some(ready)));
    let a = app.clone();
    let pass = field.clone();
    go.connect_clicked(move |_| {
        let pw = pass.text().to_string();
        if pw.is_empty() {
            a.message("Enter the archive password.");
            return;
        }
        let path = path.clone();
        let ready = ready.clone();
        pass.select_region(0, -1);
        a.run(
            "Checking password…",
            move |job| {
                use anyhow::Context;
                // Keep member names off the unlock screen.
                job.progress = Box::new(|_, _, _| {});
                let (items, packed) = engine::unlock(&path, &pw, job).context(
                    "Could not unlock the archive. Check the password or archive integrity.",
                )?;
                Ok((pw, items, packed))
            },
            move |app, (pw, items, packed)| {
                if let Some(done) = ready.borrow_mut().take() {
                    done(app, pw, items, packed);
                }
            },
        );
    });
    app.show();
    field.grab_focus();
}

#[derive(Default)]
struct ExtractionPlan {
    passwords: Vec<String>,
    needed: u64,
}

pub fn extract(app: &App, folder: PathBuf, paths: Vec<PathBuf>, immediate: bool, named: bool) {
    prepare(
        app,
        folder,
        engine::unique_archives(&paths),
        ExtractionPlan::default(),
        immediate,
        named,
    )
}

fn prepare(
    app: &App,
    folder: PathBuf,
    paths: Vec<PathBuf>,
    mut plan: ExtractionPlan,
    immediate: bool,
    named: bool,
) {
    if paths.len() == plan.passwords.len() {
        let source = if named {
            ExtractionSource::Quick
        } else {
            ExtractionSource::Standalone
        };
        extraction_form(app, folder, paths, vec![], plan, immediate, source);
        return;
    }
    app.reset("Reading Archives", false);
    let heading = short("Checking archives…");
    app.page.add(&heading);
    if app.win.is_visible() {
        app.show();
    } else {
        browser::show_if_slow(app, &heading);
    }
    app.run(
        "Reading archive…",
        move |job| {
            for path in &paths[plan.passwords.len()..] {
                let Some((items, _)) = engine::probe(path, job)? else {
                    break;
                };
                plan.needed = plan
                    .needed
                    .saturating_add(engine::predicted_size(&items, &[]));
                plan.passwords.push(String::new());
            }
            Ok((paths, plan))
        },
        move |a, (paths, mut plan)| {
            if let Some(path) = paths.get(plan.passwords.len()) {
                prompt_password(a, path.clone(), move |a, pw, items, _| {
                    plan.needed = plan
                        .needed
                        .saturating_add(engine::predicted_size(&items, &[]));
                    plan.passwords.push(pw);
                    prepare(a, folder, paths, plan, immediate, named);
                });
            } else {
                prepare(a, folder, paths, plan, immediate, named);
            }
        },
    );
}
#[derive(Debug)]
struct ExtractionFailure {
    path: PathBuf,
    written: usize,
}

impl std::fmt::Display for ExtractionFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} ({} items already extracted)",
            self.path.display(),
            self.written
        )
    }
}

pub fn space_warning(app: &App, error: &anyhow::Error) -> bool {
    let Some(failure) = error.downcast_ref::<ExtractionFailure>() else {
        return false;
    };
    let sizes = error.downcast_ref::<engine::InsufficientSpace>();
    if sizes.is_none()
        && !error.chain().any(|cause| {
            cause
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::StorageFull)
        })
    {
        return false;
    }
    let title = "Not enough disk space";
    app.message(title);
    // A fast desktop extraction can fail before the parent is mapped.
    if !app.win.is_visible() {
        app.show();
    }
    let card = ui::dialog::card(false);
    let heading = ui::row();
    heading.add(&ui::icon("dialog-warning-symbolic"));
    heading.add(&ui::label(title, "kanso-heading"));
    card.add(&heading);
    let name = short(
        &failure
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy(),
    );
    name.set_width_chars(32);
    name.set_tooltip_text(Some(&failure.path.display().to_string()));
    card.add(&name);
    if let Some(space) = sizes {
        let rows = ui::column(ui::GAP);
        for (label, bytes) in [
            ("Required", space.needed),
            ("Available", space.available),
            (
                "Space to free",
                space.needed.saturating_sub(space.available),
            ),
        ] {
            let value = gtk::glib::format_size_full(bytes, gtk::glib::FormatSizeFlags::IEC_UNITS);
            let row = ui::row();
            row.pack_start(&ui::body(label), true, true, 0);
            row.pack_end(&ui::body(&value), false, false, 0);
            rows.add(&row);
        }
        card.add(&rows);
    }
    if failure.written == 1 {
        card.add(&ui::supporting("1 item already extracted"));
    } else if failure.written > 1 {
        card.add(&ui::supporting(&format!(
            "{} items already extracted",
            failure.written
        )));
    }
    let hint = ui::body("Free up space or choose another destination.");
    hint.set_line_wrap(true);
    hint.set_max_width_chars(30);
    card.add(&hint);
    let ok = ui::button("OK", Action::Primary);
    ok.set_halign(gtk::Align::End);
    card.add(&ok);
    let cancel = ui::button("Close", Action::Secondary);
    cancel.set_no_show_all(true);
    card.add(&cancel);
    let opener = app
        .win
        .default_widget()
        .and_then(|w| w.downcast::<gtk::Button>().ok())
        .unwrap_or_else(|| app.stop.clone());
    ui::dialog::present(&opener, title, &card, &cancel, &ok, false, ok.upcast_ref());
    true
}

enum ExtractionSource {
    Standalone,
    Quick,
    Browser(PathBuf),
}

fn extraction_form(
    app: &App,
    folder: PathBuf,
    paths: Vec<PathBuf>,
    selection: Vec<PathBuf>,
    plan: ExtractionPlan,
    immediate: bool,
    source: ExtractionSource,
) {
    let named_folder = matches!(source, ExtractionSource::Quick);

    // Remap with the compact size hints before the compositor can retain
    // the browser geometry for the first extraction.
    if matches!(source, ExtractionSource::Browser(_)) {
        app.win.hide();
    }
    app.reset("Extract Archives", false);
    app.win.unmaximize();
    app.win.resize(1, 1);
    let summary = if selection.is_empty() {
        if paths.len() == 1 {
            paths[0]
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string()
        } else {
            format!("{} archives", paths.len())
        }
    } else {
        format!("{} selected items", selection.len())
    };
    app.page.add(&short(&summary));
    let go = ui::button("Extract", Action::Primary);
    let dir = destination(app, &folder, Some((plan.needed, &go)));
    let separate = ui::checkbox(if named_folder {
        "Use the archive name for the output folder"
    } else if paths.len() == 1 {
        "Ensure new folder"
    } else {
        "Extract each archive into a separate folder"
    });
    separate.set_tooltip_text(Some(if named_folder {
        "Use the archive name for the output folder."
    } else {
        "Create a folder only when the archive does not already contain a single top-level folder."
    }));
    separate.set_active(true);
    let show = ui::checkbox("Open destination when finished");
    for c in [&separate, &show] {
        app.page.add(c);
    }
    let passwords = plan.passwords;
    let needed = plan.needed;

    let fields = app
        .page
        .children()
        .into_iter()
        .map(|w| w.downgrade())
        .collect::<Vec<_>>();
    let actions = if let ExtractionSource::Browser(folder) = source {
        let a = app.clone();
        let path = paths[0].clone();
        let password_value = passwords[0].clone();
        let back = action("Return", Action::Secondary, move || {
            browser::open_at(
                &a,
                Some(path.clone()),
                password_value.clone(),
                folder.clone(),
            )
        });
        action_row(app, &go, back)
    } else {
        buttons(app, &go)
    };
    app.extraction_actions(&actions);
    let actions = actions.downgrade();
    let a = app.clone();
    go.connect_clicked(move |_| {
        let dest = PathBuf::from(dir.text().as_str());
        if !dest.is_absolute() {
            a.message("Choose an absolute destination folder.");
            return;
        }
        let mut opts = Options {
            named_folder,
            separate: separate.is_active(),
            selected: selection.clone(),
            ..Default::default()
        };
        let open = show.is_active();
        let archives = paths.clone();
        let passwords = passwords.clone();
        let actions = actions.clone();
        let fields = fields.clone();
        a.run(
            "Extracting…",
            move |job| {
                if immediate {
                    job.resolve = None;
                }
                use anyhow::Context;
                if archives.len() > 1 {
                    engine::check_space(&dest, needed).with_context(|| ExtractionFailure {
                        path: PathBuf::from(format!("{} archives", archives.len())),
                        written: 0,
                    })?;
                }
                let mut written = vec![];
                for (path, password) in archives.into_iter().zip(passwords) {
                    opts.password = password;
                    written.extend(engine::extract(&path, &dest, &opts, job).with_context(
                        || ExtractionFailure {
                            path,
                            written: written.len(),
                        },
                    )?);
                }
                Ok((dest, written, job.skipped))
            },
            move |app, (dir, files, skipped)| {
                if open {
                    let uri = gio::File::for_path(&dir).uri();
                    if let Err(e) =
                        gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>)
                    {
                        app.message(&e.to_string());
                        return;
                    }
                }
                if immediate {
                    if app.win.is_visible() {
                        app.win.close()
                    } else {
                        gtk::main_quit()
                    }
                } else {
                    let location = if files.len() == 1 { &files[0] } else { &dir };
                    // Preserve the form and its allocation.
                    for field in fields.iter().filter_map(|w| w.upgrade()) {
                        field.set_sensitive(false);
                    }
                    app.info.set_text("✓  Extraction complete");
                    app.message(&location.display().to_string());
                    app.bar.set_fraction(1.);
                    app.bar.set_opacity(1.);
                    if let Some(row) = actions.upgrade() {
                        for child in row.children() {
                            row.remove(&child);
                        }
                        completion_actions(app, &row, location);
                    }
                    if skipped > 0 {
                        app.info
                            .set_text(&format!("{} saved • {skipped} skipped", files.len()))
                    }
                }
            },
        );
    });
    if immediate {
        go.emit_clicked();
        if app.win.is_visible() {
            app.show();
            return;
        }
        // Keep fast unattended extractions silent.
        let app = app.clone();
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
            if app.busy.get() {
                app.show();
            }
        });
    } else {
        app.show();
    }
}
pub fn extract_from_browser(
    app: &App,
    path: PathBuf,
    selected: Vec<PathBuf>,
    items: &[engine::Item],
    pw: String,
    folder: PathBuf,
) {
    let needed = engine::predicted_size(items, &selected);
    let dir = path.parent().unwrap().to_owned();
    extraction_form(
        app,
        dir,
        vec![path],
        selected,
        ExtractionPlan {
            passwords: vec![pw],
            needed,
        },
        false,
        ExtractionSource::Browser(folder),
    );
}

pub fn quick(app: &App, mode: &str, folder: PathBuf, paths: Vec<PathBuf>) {
    match mode {
        "--quick-extract" => extract(app, folder, paths, true, true),
        "--quick-zip" => {
            let name = if paths.len() == 1 {
                paths[0]
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string()
            } else {
                "Archive".into()
            };
            let dest = folder.join(format!("{name}.zip"));
            app.reset("Compress to ZIP", false);
            app.page.add(&short(&dest.display().to_string()));
            let (a, inputs) = (app.clone(), paths.clone());
            app.page
                .add(&action("Choose options…", Action::Secondary, move || {
                    create(&a, folder.clone(), inputs.clone())
                }));
            app.show();
            app.run(
                "Creating archive…",
                move |j| engine::create(&paths, &dest, &Options::default(), j),
                |a, _| a.win.close(),
            );
        }
        _ => {
            app.reset("Test Archive", false);
            let archives = engine::unique_archives(&paths);
            app.page.add(&short(&archives[0].display().to_string()));
            let pass = password("");
            app.page.add(&pass);
            let a = app.clone();
            let go = action("Test", Action::Primary, move || {
                let (files, pw) = (archives.clone(), pass.text().to_string());
                a.run(
                    "Testing archive…",
                    move |j| {
                        use anyhow::Context;
                        for path in files {
                            engine::test(&path, &pw, j)
                                .with_context(|| path.display().to_string())?;
                        }
                        Ok(())
                    },
                    |a, ()| a.message("✓  Integrity test passed."),
                );
            });
            buttons(app, &go);
            app.show();
            go.emit_clicked()
        }
    }
}
