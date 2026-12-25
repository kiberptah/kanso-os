use crate::{
    browser,
    engine::{self, Options, Replacement},
    window::*,
};
use gtk::{gio, prelude::*};
use kanso_ui::{self as ui, file_picker, Action};
use std::path::{Path, PathBuf};

fn destination(app: &App, folder: &Path) -> gtk::Entry {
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
    app.page.add(&ui::body("Destination"));
    app.page.add(&line);
    field
}
pub fn password(value: &str) -> gtk::Entry {
    let field = ui::entry();
    field.set_visibility(false);
    field.set_input_purpose(gtk::InputPurpose::Password);
    field.set_placeholder_text(Some("Password (optional)"));
    field.set_text(value);
    field
}
fn buttons(app: &App, go: &gtk::Button) {
    let row = ui::row();
    let w = app.win.clone();
    row.pack_end(go, false, false, 0);
    row.pack_end(
        &action("Cancel", Action::Secondary, move || w.close()),
        false,
        false,
        0,
    );
    app.page.pack_end(&row, false, false, 0);
    go.set_can_default(true);
    app.win.set_default(Some(go));
}
fn complete(app: &App, title: &str, location: &Path, archive: bool) {
    app.reset("Kanso Archives", false);
    app.page.add(&ui::label(title, "kanso-heading"));
    app.message(&location.display().to_string());
    app.bar.set_fraction(1.);
    let row = ui::row();
    let a = app.clone();
    let file = location.to_owned();
    if archive {
        row.add(&action("Open Archive", Action::Secondary, move || {
            browser::open(&a, Some(file.clone()), String::new())
        }));
    }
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
    app.page.add(&row);
    app.show();
    close.grab_focus();
}
fn write(app: &App, paths: Vec<PathBuf>, dest: PathBuf, options: Options) {
    app.run(
        "Creating archive…",
        move |j| engine::create(&paths, &dest, &options, j),
        |app, path| {
            complete(app, "Archive created", &path, true);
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
pub fn limit_entry() -> gtk::Entry {
    let field = ui::entry();
    field.set_width_chars(7);
    field.set_text(&(engine::DEFAULT_LIMIT >> 30).to_string());
    field.set_input_purpose(gtk::InputPurpose::Digits);
    field.set_tooltip_text(Some("Maximum decoded size in GiB for this operation"));
    field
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
    let dir = destination(app, &folder);
    let level = ui::menu(&["Fast", "Balanced", "Maximum"]);
    level.set_active(Some(1));
    let pw = password("");
    let settings = ui::row();
    settings.add(&level);
    pw.set_hexpand(true);
    settings.add(&pw);
    app.page.add(&ui::body("Compression and encryption"));
    app.page.add(&settings);
    let volume = ui::entry();
    volume.set_placeholder_text(Some("Single file"));
    volume.set_input_purpose(gtk::InputPurpose::Digits);
    volume.set_tooltip_text(Some(
        "Leave empty for one file. Split ZIP or 7z parts are saved together in a new folder.",
    ));
    app.page
        .add(&ui::setting("Split into parts (MiB)", &volume));
    let split = volume.clone();
    let pass = pw.clone();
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
pub fn extract(
    app: &App,
    folder: PathBuf,
    paths: Vec<PathBuf>,
    selection: Vec<PathBuf>,
    password_value: String,
    immediate: bool,
) {
    let paths = engine::unique_archives(&paths);
    app.reset("Extract Archives", false);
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
    let dir = destination(app, &folder);
    let separate = ui::checkbox("Keep each archive in its own folder");
    separate.set_active(true);
    let preserve = ui::checkbox("Preserve folder structure");
    preserve.set_active(true);
    let show = ui::checkbox("Open destination when finished");
    for c in [&separate, &preserve, &show] {
        app.page.add(c);
    }
    let limit = limit_entry();
    app.page.add(&ui::setting("Decode limit (GiB)", &limit));
    let pw = password(&password_value);
    pw.set_activates_default(true);
    app.page.add(&pw);
    app.info
        .set_text("Existing items are kept. Conflicts get a numbered name.");
    let go = ui::button("Extract", Action::Primary);
    buttons(app, &go);
    let a = app.clone();
    go.connect_clicked(move |_| {
        let dest = PathBuf::from(dir.text().as_str());
        if !dest.is_absolute() {
            a.message("Choose an absolute destination folder.");
            return;
        }
        let opts = Options {
            password: pw.text().into(),
            flatten: !preserve.is_active(),
            separate: separate.is_active(),
            selected: selection.clone(),
            ..Default::default()
        };
        let Some(max) = quantity(&limit, 1 << 30) else {
            a.message("Enter a positive whole number of GiB.");
            return;
        };
        let open = show.is_active();
        let archives = paths.clone();
        a.run(
            "Extracting…",
            move |job| {
                job.limit = max;
                let mut written = vec![];
                for path in archives {
                    use anyhow::Context;
                    written.extend(engine::extract(&path, &dest, &opts, job).with_context(
                        || {
                            format!(
                                "{} ({} items already extracted)",
                                path.display(),
                                written.len()
                            )
                        },
                    )?);
                }
                Ok((dest, written))
            },
            move |app, (dir, files)| {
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
                    app.win.close()
                } else {
                    let location = if files.len() == 1 { &files[0] } else { &dir };
                    complete(app, "Extraction complete", location, false);
                }
            },
        );
    });
    app.show();
    if immediate {
        go.emit_clicked()
    }
}
pub fn extract_from_browser(app: &App, path: PathBuf, selected: Vec<PathBuf>, pw: String) {
    let dir = path.parent().unwrap().to_owned();
    extract(app, dir, vec![path.clone()], selected, pw.clone(), false);
    let a = app.clone();
    let back = action("Back to Archive", Action::Quiet, move || {
        browser::open(&a, Some(path.clone()), pw.clone())
    });
    app.page.add(&back);
    back.show();
}
