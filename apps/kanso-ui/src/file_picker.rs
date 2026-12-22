//! Desktop portal file selection. Configure filters and the initial location
//! on the picker before presenting it. Leave previews to the desktop backend.
use gtk::prelude::*;
use gtk::{FileChooserAction, ResponseType, Window};
use std::cell::Cell;
use std::path::{Path, PathBuf};

pub type Picker = gtk::FileChooserNative;

/// For direct starts outside the desktop session. Call only at process startup,
/// before GTK initialization and worker threads. Honor explicit user settings.
pub fn enable_portal() {
    if std::env::var_os("GTK_USE_PORTAL").is_none() {
        std::env::set_var("GTK_USE_PORTAL", "1");
    }
}

fn new(parent: &Window, title: &str, action: FileChooserAction, accept: &str) -> Picker {
    let picker = Picker::new(
        Some(title),
        Some(parent),
        action,
        Some(accept),
        Some("_Cancel"),
    );
    picker.set_local_only(true);
    picker.set_modal(true);
    picker
}

pub fn open(parent: &Window, title: &str, accept: &str) -> Picker {
    new(parent, title, FileChooserAction::Open, accept)
}

pub fn save(parent: &Window, title: &str, filename: &str) -> Picker {
    let picker = new(parent, title, FileChooserAction::Save, "_Save");
    picker.set_current_name(filename);
    picker
}

/// GTK3 sends a preselected file instead of a folder. A missing file should
/// still open its containing directory when that directory is available.
pub fn select_file(picker: &Picker, file: &Path) {
    if file.is_file() {
        picker.set_filename(file);
    } else if let Some(folder) = file.parent().filter(|dir| dir.is_dir()) {
        picker.set_current_folder(folder);
    }
}

/// Hold the native request until a response or the parent is destroyed.
/// Cancellation never submits an empty selection to the caller.
pub fn present(picker: &Picker, accept: impl Fn(Vec<PathBuf>) + 'static) {
    let parent = picker.transient_for().expect("file picker needs a parent");
    let chooser = picker.clone();
    let close = Cell::new(Some(parent.connect_destroy(move |_| chooser.destroy())));
    let parent = parent.downgrade();
    picker.connect_response(move |dialog, response| {
        if let (Some(parent), Some(id)) = (parent.upgrade(), close.take()) {
            parent.disconnect(id);
        }
        let paths = (response == ResponseType::Accept).then(|| dialog.filenames());
        dialog.destroy();
        if let Some(paths) = paths.filter(|paths| !paths.is_empty()) {
            accept(paths);
        }
    });
    picker.show();
}

/// For document workflows that must finish a save before deciding whether
/// an editor can close. The caller owns validation and the eventual write.
pub fn run_one(picker: Picker) -> Option<PathBuf> {
    let result = (picker.run() == ResponseType::Accept)
        .then(|| picker.filename())
        .flatten();
    picker.destroy();
    result
}
