use crate::pages::{make_section, make_setting_row, UndoFooter};
use gdk::prelude::GdkContextExt;
use gtk::cairo;
use gtk::gdk_pixbuf::{Colorspace, Pixbuf};
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, DestDefaults, DrawingArea, EventBox, FileChooserAction,
    FileChooserDialog, FileFilter, Image, Label, Orientation, Overlay, ReliefStyle, ResponseType,
    StateFlags, TargetEntry, TargetFlags, Window,
};
use kanso_settings_core::acrylic::read_current_wallpaper;
use kanso_settings_core::paths::KansoPaths;
use kanso_settings_core::wallpaper::{
    apply_wallpaper_with_fit, is_builtin_wallpaper, is_supported_wallpaper_file, parse_uri_list,
    read_wallpaper_fit, wallpaper_display_name, wallpaper_source_hint, WallpaperEntry,
    WallpaperFit, WallpaperLibrary,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const HERO_WIDTH: i32 = 224;
const HERO_HEIGHT: i32 = 126;
const TILE_MIN_WIDTH: i32 = 120;
const TILE_HEIGHT: i32 = 114;
const DECODE_MAX_WIDTH: i32 = 448;
const DECODE_MAX_HEIGHT: i32 = 280;
const GRID_COLUMNS: usize = 3;

#[derive(Clone)]
struct CachedWallpaper {
    pixbuf: Option<Pixbuf>,
    orig_width: i32,
    orig_height: i32,
    format_name: String,
}

struct DecodedPayload {
    path: PathBuf,
    pixels: Option<DecodedPixels>,
    orig_width: i32,
    orig_height: i32,
    format_name: String,
}

struct DecodedPixels {
    bytes: Vec<u8>,
    has_alpha: bool,
    bits_per_sample: i32,
    width: i32,
    height: i32,
    rowstride: i32,
}

impl DecodedPixels {
    fn from_pixbuf(pb: &Pixbuf) -> Self {
        Self {
            bytes: pb.read_pixel_bytes().to_vec(),
            has_alpha: pb.has_alpha(),
            bits_per_sample: pb.bits_per_sample(),
            width: pb.width(),
            height: pb.height(),
            rowstride: pb.rowstride(),
        }
    }

    fn into_pixbuf(self) -> Pixbuf {
        let data = glib::Bytes::from_owned(self.bytes);
        Pixbuf::from_bytes(
            &data,
            Colorspace::Rgb,
            self.has_alpha,
            self.bits_per_sample,
            self.width,
            self.height,
            self.rowstride,
        )
    }
}

fn decode_wallpaper_off_thread(path: &Path) -> DecodedPayload {
    let (format_name, orig_width, orig_height) = match Pixbuf::file_info(path) {
        Some((fmt, w, h)) => {
            let name = fmt
                .name()
                .map(|s| s.to_ascii_uppercase())
                .unwrap_or_else(|| fallback_ext_label(path));
            (name, w, h)
        }
        None => (fallback_ext_label(path), 0, 0),
    };

    let pixels = Pixbuf::from_file_at_scale(path, DECODE_MAX_WIDTH, DECODE_MAX_HEIGHT, true)
        .ok()
        .map(|pb| DecodedPixels::from_pixbuf(&pb));

    DecodedPayload {
        path: path.to_path_buf(),
        pixels,
        orig_width,
        orig_height,
        format_name,
    }
}

fn fallback_ext_label(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_uppercase())
        .unwrap_or_else(|| "IMG".to_string())
}

fn format_hero_meta(paths: &KansoPaths, path: &Path, cached: Option<&CachedWallpaper>) -> String {
    let source = wallpaper_source_hint(paths, path);
    if let Some(info) = cached {
        if info.orig_width > 0 && info.orig_height > 0 {
            return format!(
                "{} × {} · {} · {}",
                info.orig_width, info.orig_height, info.format_name, source
            );
        }
        return format!("{} · {}", info.format_name, source);
    }
    format!("{} · {}", fallback_ext_label(path), source)
}

type SyncWallpaperFn = Rc<dyn Fn(&Path, WallpaperFit)>;
type ApplySelectionFn = Rc<dyn Fn(&Path, WallpaperFit, bool)>;
type RebuildSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

struct TileHandle {
    path: PathBuf,
    builtin: bool,
    button: Button,
    canvas: DrawingArea,
    remove_btn: Option<Button>,
}

#[derive(Clone)]
pub struct WallpaperSection {
    pub section: GtkBox,
    pub presets_row: GtkBox,
    pub custom_row: GtkBox,
    paths: KansoPaths,
    sync_fn: SyncWallpaperFn,
}

impl WallpaperSection {
    pub fn sync(&self, path: &Path, fit: WallpaperFit) {
        (self.sync_fn)(path, fit);
    }

    pub fn reload(&self) -> (PathBuf, WallpaperFit) {
        let latest = read_current_wallpaper(&self.paths);
        let fit = read_wallpaper_fit(&self.paths);
        self.sync(&latest, fit);
        (latest, fit)
    }
}

pub fn build_wallpaper_section<F>(
    paths: KansoPaths,
    footer: UndoFooter,
    on_applied: F,
) -> WallpaperSection
where
    F: Fn(&Path, WallpaperFit) + 'static,
{
    let initial_wp = read_current_wallpaper(&paths);
    let initial_fit = read_wallpaper_fit(&paths);
    let mut initial_library = WallpaperLibrary::load(&paths);
    if initial_library.remember(&paths, &initial_wp) {
        let _ = initial_library.save(&paths, false);
    }

    let current_wp = Rc::new(RefCell::new(initial_wp.clone()));
    let current_fit = Rc::new(RefCell::new(initial_fit));
    let library = Rc::new(RefCell::new(initial_library));
    let drop_hover = Rc::new(Cell::new(false));
    let cache: Rc<RefCell<HashMap<PathBuf, CachedWallpaper>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let inflight: Rc<RefCell<HashSet<PathBuf>>> = Rc::new(RefCell::new(HashSet::new()));

    let section = make_section(
        "Wallpaper",
        Some("Desktop and lock screen share the same image. Drop an image here to apply it."),
    );

    // ── Hero Preview Card ───────────────────────────────────────────
    let hero_box = kanso_ui::styled(
        GtkBox::new(Orientation::Horizontal, 16),
        "kanso-wallpaper-hero",
    );
    hero_box.set_valign(Align::Center);

    let hero_canvas = DrawingArea::new();
    hero_canvas.set_size_request(HERO_WIDTH, HERO_HEIGHT);
    hero_canvas.set_valign(Align::Center);
    hero_canvas
        .style_context()
        .add_class("kanso-wallpaper-preview");
    hero_canvas.set_tooltip_text(Some("Click to choose a wallpaper image"));

    let hero_click = EventBox::new();
    hero_click.set_visible_window(false);
    hero_click.add(&hero_canvas);
    hero_click.add_events(
        gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::ENTER_NOTIFY_MASK
            | gdk::EventMask::LEAVE_NOTIFY_MASK,
    );
    hero_click.connect_enter_notify_event(|w, ev| {
        if let Some(win) = ev.window() {
            let cursor = gdk::Cursor::from_name(&win.display(), "pointer");
            win.set_cursor(cursor.as_ref());
        }
        w.queue_draw();
        glib::Propagation::Proceed
    });
    hero_click.connect_leave_notify_event(|w, ev| {
        if let Some(win) = ev.window() {
            win.set_cursor(None);
        }
        w.queue_draw();
        glib::Propagation::Proceed
    });

    {
        let current_wp = current_wp.clone();
        let current_fit = current_fit.clone();
        let cache = cache.clone();
        let drop_hover = drop_hover.clone();
        hero_canvas.connect_draw(move |area, cr| {
            let alloc = area.allocation();
            let w = alloc.width() as f64;
            let h = alloc.height() as f64;
            let wp = current_wp.borrow().clone();
            let fit = *current_fit.borrow();
            let cached = cache.borrow().get(&wp).cloned();
            draw_hero_preview(area, cr, w, h, cached.as_ref(), fit, drop_hover.get());
            glib::Propagation::Proceed
        });
    }

    let meta_col = GtkBox::new(Orientation::Vertical, 4);
    meta_col.set_valign(Align::Center);
    meta_col.set_hexpand(true);

    let active_name = Label::new(Some(&wallpaper_display_name(&initial_wp)));
    active_name.set_halign(Align::Start);
    active_name.set_xalign(0.0);
    active_name.set_ellipsize(pango::EllipsizeMode::End);
    active_name.set_max_width_chars(34);
    active_name.style_context().add_class("kanso-body-lg");
    active_name.style_context().add_class("kanso-setting-title");
    active_name.set_tooltip_text(Some(&initial_wp.to_string_lossy()));

    let active_meta = Label::new(Some(&format_hero_meta(&paths, &initial_wp, None)));
    active_meta.set_halign(Align::Start);
    active_meta.set_xalign(0.0);
    active_meta.set_ellipsize(pango::EllipsizeMode::End);
    active_meta.style_context().add_class("kanso-caption");
    active_meta.style_context().add_class("kanso-muted");
    active_meta.set_tooltip_text(Some(&initial_wp.to_string_lossy()));

    let hero_actions = GtkBox::new(Orientation::Horizontal, 8);
    hero_actions.set_margin_top(6);
    let choose_btn = kanso_ui::button("Choose Image…", kanso_ui::Action::Secondary);
    let open_folder_btn = kanso_ui::icon_button("folder-open-symbolic", "Show in Files");
    open_folder_btn.style_context().add_class("ku-compact");
    open_folder_btn.set_tooltip_text(Some("Show in Files"));
    open_folder_btn.set_no_show_all(true);
    open_folder_btn.set_visible(!is_builtin_wallpaper(&paths, &initial_wp));

    hero_actions.pack_start(&choose_btn, false, false, 0);
    hero_actions.pack_start(&open_folder_btn, false, false, 0);

    meta_col.pack_start(&active_name, false, false, 0);
    meta_col.pack_start(&active_meta, false, false, 0);
    meta_col.pack_start(&hero_actions, false, false, 0);

    hero_box.pack_start(&hero_click, false, false, 0);
    hero_box.pack_start(&meta_col, true, true, 0);
    section.pack_start(&hero_box, false, false, 0);

    // ── Unified 3-Column Wallpaper Gallery ──────────────────────────
    let presets_row = GtkBox::new(Orientation::Vertical, 10);
    presets_row.set_hexpand(true);
    section.pack_start(&presets_row, false, false, 0);
    let tile_handles: Rc<RefCell<Vec<TileHandle>>> = Rc::new(RefCell::new(Vec::new()));

    // ── Image Fit Row ───────────────────────────────────────────────
    let (custom_row, fit_ctrl) =
        make_setting_row("Image Fit", "How the wallpaper scales to your display.");
    fit_ctrl.set_spacing(4);
    let mut fit_buttons: Vec<(WallpaperFit, Button)> = Vec::new();
    for fit in WallpaperFit::ALL {
        let btn = super::choice_button(fit.label());
        super::set_current(&btn, fit == initial_fit);
        fit_ctrl.pack_start(&btn, false, false, 0);
        fit_buttons.push((fit, btn));
    }
    section.pack_start(&custom_row, false, false, 0);

    // Helper: update hero labels, folder button visibility, and fit button selection.
    let refresh_hero: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let current_wp = current_wp.clone();
        let current_fit = current_fit.clone();
        let cache = cache.clone();
        let active_name = active_name.clone();
        let active_meta = active_meta.clone();
        let open_folder_btn = open_folder_btn.clone();
        let hero_canvas = hero_canvas.clone();
        let fit_buttons = fit_buttons.clone();
        Rc::new(move || {
            let wp = current_wp.borrow().clone();
            let fit = *current_fit.borrow();
            let cached = cache.borrow().get(&wp).cloned();
            active_name.set_text(&wallpaper_display_name(&wp));
            active_name.set_tooltip_text(Some(&wp.to_string_lossy()));
            active_meta.set_text(&format_hero_meta(&paths, &wp, cached.as_ref()));
            active_meta.set_tooltip_text(Some(&wp.to_string_lossy()));
            open_folder_btn.set_visible(!is_builtin_wallpaper(&paths, &wp));
            for (mode, btn) in &fit_buttons {
                super::set_current(btn, *mode == fit);
            }
            hero_canvas.queue_draw();
        })
    };

    // Helper: decode any uncached image paths on a background worker thread and trigger redraws.
    let request_decode: Rc<dyn Fn(Vec<PathBuf>)> = {
        let cache = cache.clone();
        let inflight = inflight.clone();
        let grid_weak = presets_row.downgrade();
        let refresh_hero = refresh_hero.clone();
        Rc::new(move |candidates: Vec<PathBuf>| {
            let mut to_decode = Vec::new();
            {
                let c = cache.borrow();
                let mut inf = inflight.borrow_mut();
                for path in candidates {
                    if !c.contains_key(&path) && inf.insert(path.clone()) {
                        to_decode.push(path);
                    }
                }
            }
            if to_decode.is_empty() {
                return;
            }
            let (tx, rx) = mpsc::channel::<DecodedPayload>();
            thread::spawn(move || {
                for path in to_decode {
                    let payload = decode_wallpaper_off_thread(&path);
                    if tx.send(payload).is_err() {
                        break;
                    }
                }
            });
            let cache = cache.clone();
            let inflight = inflight.clone();
            let grid_weak = grid_weak.clone();
            let refresh_hero = refresh_hero.clone();
            glib::timeout_add_local(Duration::from_millis(16), move || {
                let mut updated = false;
                let mut disconnected = false;
                loop {
                    match rx.try_recv() {
                        Ok(payload) => {
                            inflight.borrow_mut().remove(&payload.path);
                            let pb = payload.pixels.map(DecodedPixels::into_pixbuf);
                            cache.borrow_mut().insert(
                                payload.path,
                                CachedWallpaper {
                                    pixbuf: pb,
                                    orig_width: payload.orig_width,
                                    orig_height: payload.orig_height,
                                    format_name: payload.format_name,
                                },
                            );
                            updated = true;
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
                if updated {
                    refresh_hero();
                    if let Some(g) = grid_weak.upgrade() {
                        g.queue_draw();
                    }
                }
                if disconnected {
                    glib::ControlFlow::Break
                } else {
                    glib::ControlFlow::Continue
                }
            });
        })
    };

    // Forward-declared closures so grid tiles, chooser, DnD, and remove actions share one source of truth.
    let rebuild_grid_slot: RebuildSlot = Rc::new(RefCell::new(None));
    let on_applied: SyncWallpaperFn = Rc::new(on_applied);

    let apply_selection: ApplySelectionFn = {
        let paths = paths.clone();
        let current_wp = current_wp.clone();
        let current_fit = current_fit.clone();
        let library = library.clone();
        let footer = footer.clone();
        let on_applied = on_applied.clone();
        let refresh_hero = refresh_hero.clone();
        let rebuild_grid_slot = rebuild_grid_slot.clone();
        Rc::new(move |wp: &Path, fit: WallpaperFit, record: bool| {
            match apply_wallpaper_with_fit(&paths, wp, fit, false) {
                Ok(_) => {
                    *current_wp.borrow_mut() = wp.to_path_buf();
                    *current_fit.borrow_mut() = fit;
                    let added_to_lib = library.borrow_mut().remember(&paths, wp);
                    if added_to_lib {
                        let _ = library.borrow().save(&paths, false);
                    }
                    refresh_hero();
                    if let Some(rebuild) = rebuild_grid_slot.borrow().as_ref() {
                        rebuild();
                    }
                    if record {
                        on_applied(wp, fit);
                    }
                    footer.set_status_ok(&format!(
                        "Applied wallpaper: {} ({}).",
                        wallpaper_display_name(wp),
                        fit.label()
                    ));
                }
                Err(err) => {
                    footer.set_status_warn(&format!("Wallpaper error: {err}"));
                }
            }
        })
    };

    let open_chooser: Rc<dyn Fn(&gtk::Widget)> = {
        let paths = paths.clone();
        let current_wp = current_wp.clone();
        let current_fit = current_fit.clone();
        let library = library.clone();
        let apply_selection = apply_selection.clone();
        let rebuild_grid_slot = rebuild_grid_slot.clone();
        Rc::new(move |anchor: &gtk::Widget| {
            let parent_win = anchor.toplevel().and_then(|w| w.downcast::<Window>().ok());
            let initial_dir = initial_chooser_dir(&paths, &current_wp.borrow());
            let picked = run_preview_file_chooser(parent_win.as_ref(), initial_dir.as_deref());
            if picked.is_empty() {
                return;
            }
            // Add any extra selected images to the library first so the first picked image lands at the front.
            let mut lib_changed = false;
            {
                let mut lib = library.borrow_mut();
                for extra in picked.iter().skip(1).rev() {
                    if is_supported_wallpaper_file(extra) && lib.remember(&paths, extra) {
                        lib_changed = true;
                    }
                }
                if lib_changed {
                    let _ = lib.save(&paths, false);
                }
            }
            if let Some(first) = picked.first() {
                let fit = *current_fit.borrow();
                apply_selection(first, fit, true);
            } else if lib_changed {
                if let Some(rebuild) = rebuild_grid_slot.borrow().as_ref() {
                    rebuild();
                }
            }
        })
    };

    // Build or update in-place the 3-column thumbnail gallery + "+ Add image" tile.
    // Updating selection in-place preserves keyboard focus and avoids widget churn on clicks/Undo.
    let rebuild_grid: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let presets_row = presets_row.clone();
        let tile_handles = tile_handles.clone();
        let current_wp = current_wp.clone();
        let current_fit = current_fit.clone();
        let library = library.clone();
        let cache = cache.clone();
        let request_decode = request_decode.clone();
        let apply_selection = apply_selection.clone();
        let open_chooser = open_chooser.clone();
        let footer = footer.clone();
        let rebuild_grid_slot = rebuild_grid_slot.clone();
        Rc::new(move || {
            let active_wp = current_wp.borrow().clone();
            let entries = library.borrow().all_entries(&paths, &active_wp);
            let mut decode_queue = Vec::with_capacity(entries.len() + 1);
            decode_queue.push(active_wp.clone());
            for entry in &entries {
                decode_queue.push(entry.path.clone());
            }

            let same_entries = {
                let handles = tile_handles.borrow();
                handles.len() == entries.len()
                    && handles
                        .iter()
                        .zip(entries.iter())
                        .all(|(h, e)| h.path == e.path && h.builtin == e.builtin)
            };

            if same_entries {
                for h in tile_handles.borrow().iter() {
                    let is_active = h.path == active_wp;
                    super::set_current(&h.button, is_active);
                    if let Some(rm) = h.remove_btn.as_ref() {
                        rm.set_visible(!h.builtin && !is_active);
                    }
                    h.canvas.queue_draw();
                }
                request_decode(decode_queue);
                return;
            }

            for child in presets_row.children() {
                presets_row.remove(&child);
            }
            tile_handles.borrow_mut().clear();

            let mut cells: Vec<gtk::Widget> = Vec::with_capacity(entries.len() + 1);
            for entry in &entries {
                let (tile_widget, handle) = build_gallery_tile(
                    entry,
                    &current_wp,
                    &cache,
                    {
                        let path = entry.path.clone();
                        let current_fit = current_fit.clone();
                        let apply_selection = apply_selection.clone();
                        move || {
                            let fit = *current_fit.borrow();
                            apply_selection(&path, fit, true);
                        }
                    },
                    if !entry.builtin {
                        let path = entry.path.clone();
                        let label = entry.label.clone();
                        let paths = paths.clone();
                        let library = library.clone();
                        let footer = footer.clone();
                        let rebuild_grid_slot = rebuild_grid_slot.clone();
                        Some(Box::new(move || {
                            if library.borrow_mut().remove(&path) {
                                let _ = library.borrow().save(&paths, false);
                                if let Some(rebuild) = rebuild_grid_slot.borrow().as_ref() {
                                    rebuild();
                                }
                                footer.set_status_ok(&format!(
                                    "Removed '{label}' from saved wallpapers."
                                ));
                            }
                        }) as Box<dyn Fn()>)
                    } else {
                        None
                    },
                );
                tile_handles.borrow_mut().push(handle);
                cells.push(tile_widget.upcast());
            }

            // Final tile: "+ Add image"
            let add_tile = build_add_image_tile({
                let open_chooser = open_chooser.clone();
                move |btn| open_chooser(btn.upcast_ref())
            });
            cells.push(add_tile.upcast());

            for chunk in cells.chunks(GRID_COLUMNS) {
                let row_box = GtkBox::new(Orientation::Horizontal, 10);
                row_box.set_homogeneous(true);
                row_box.set_hexpand(true);
                for cell in chunk {
                    row_box.pack_start(cell, true, true, 0);
                }
                for _ in chunk.len()..GRID_COLUMNS {
                    let spacer = GtkBox::new(Orientation::Horizontal, 0);
                    spacer.set_hexpand(true);
                    row_box.pack_start(&spacer, true, true, 0);
                }
                presets_row.pack_start(&row_box, false, false, 0);
            }

            presets_row.show_all();
            request_decode(decode_queue);
        })
    };
    *rebuild_grid_slot.borrow_mut() = Some(rebuild_grid.clone());

    // Wire Hero actions & Image Fit buttons.
    {
        let open_chooser = open_chooser.clone();
        choose_btn.connect_clicked(move |btn| open_chooser(btn.upcast_ref()));
    }
    {
        let open_chooser = open_chooser.clone();
        hero_click.connect_button_press_event(move |evbox, ev| {
            if ev.button() == 1 {
                open_chooser(evbox.upcast_ref());
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }
    {
        let current_wp = current_wp.clone();
        let footer = footer.clone();
        open_folder_btn.connect_clicked(move |_| {
            let wp = current_wp.borrow().clone();
            if let Some(parent) = wp.parent() {
                if let Err(err) = Command::new("xdg-open")
                    .arg(parent)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    footer.set_status_warn(&format!("Could not open folder: {err}"));
                }
            }
        });
    }
    for (fit, btn) in &fit_buttons {
        let fit = *fit;
        let current_wp = current_wp.clone();
        let current_fit = current_fit.clone();
        let apply_selection = apply_selection.clone();
        btn.connect_clicked(move |_| {
            if *current_fit.borrow() == fit {
                return;
            }
            let wp = current_wp.borrow().clone();
            apply_selection(&wp, fit, true);
        });
    }

    // Wire Drag-and-Drop onto the entire Wallpaper section.
    let drop_targets = [TargetEntry::new("text/uri-list", TargetFlags::OTHER_APP, 0)];
    section.drag_dest_set(DestDefaults::ALL, &drop_targets, gdk::DragAction::COPY);
    {
        let drop_hover = drop_hover.clone();
        let hero_box = hero_box.clone();
        let hero_canvas = hero_canvas.clone();
        section.connect_drag_motion(move |_, _, _, _, _| {
            if !drop_hover.get() {
                drop_hover.set(true);
                hero_box
                    .style_context()
                    .add_class("kanso-wallpaper-drop-active");
                hero_canvas.queue_draw();
            }
            true
        });
    }
    {
        let drop_hover = drop_hover.clone();
        let hero_box = hero_box.clone();
        let hero_canvas = hero_canvas.clone();
        section.connect_drag_leave(move |_, _, _| {
            if drop_hover.get() {
                drop_hover.set(false);
                hero_box
                    .style_context()
                    .remove_class("kanso-wallpaper-drop-active");
                hero_canvas.queue_draw();
            }
        });
    }
    {
        let paths = paths.clone();
        let drop_hover = drop_hover.clone();
        let hero_box = hero_box.clone();
        let hero_canvas = hero_canvas.clone();
        let current_fit = current_fit.clone();
        let library = library.clone();
        let apply_selection = apply_selection.clone();
        let footer = footer.clone();
        section.connect_drag_data_received(move |_, _, _, _, data, _, _| {
            drop_hover.set(false);
            hero_box
                .style_context()
                .remove_class("kanso-wallpaper-drop-active");
            hero_canvas.queue_draw();

            let raw_text = data
                .text()
                .map(|s| s.to_string())
                .or_else(|| String::from_utf8(data.data()).ok())
                .unwrap_or_default();
            let valid: Vec<PathBuf> = parse_uri_list(&raw_text)
                .into_iter()
                .filter(|p| is_supported_wallpaper_file(p))
                .collect();

            if valid.is_empty() {
                footer.set_status_warn("Drop a PNG, JPEG, WebP, GIF, or BMP image file.");
                return;
            }

            {
                let mut lib = library.borrow_mut();
                let mut changed = false;
                for extra in valid.iter().skip(1).rev() {
                    if lib.remember(&paths, extra) {
                        changed = true;
                    }
                }
                if changed {
                    let _ = lib.save(&paths, false);
                }
            }
            let fit = *current_fit.borrow();
            apply_selection(&valid[0], fit, true);
        });
    }

    // External sync handler (called on Undo/Redo, Dark/Light switch, or daemon reload).
    let sync_fn: SyncWallpaperFn = {
        let paths = paths.clone();
        let current_wp = current_wp.clone();
        let current_fit = current_fit.clone();
        let library = library.clone();
        let refresh_hero = refresh_hero.clone();
        let rebuild_grid = rebuild_grid.clone();
        Rc::new(move |wp: &Path, fit: WallpaperFit| {
            let wp_changed = *current_wp.borrow() != wp;
            let fit_changed = *current_fit.borrow() != fit;
            *current_wp.borrow_mut() = wp.to_path_buf();
            *current_fit.borrow_mut() = fit;
            *library.borrow_mut() = WallpaperLibrary::load(&paths);
            if library.borrow_mut().remember(&paths, wp) {
                let _ = library.borrow().save(&paths, false);
            }
            if wp_changed || fit_changed {
                refresh_hero();
                rebuild_grid();
            } else {
                refresh_hero();
            }
        })
    };

    // Initial render
    refresh_hero();
    rebuild_grid();

    WallpaperSection {
        section,
        presets_row,
        custom_row,
        paths,
        sync_fn,
    }
}

fn build_gallery_tile<F>(
    entry: &WallpaperEntry,
    current_wp: &Rc<RefCell<PathBuf>>,
    cache: &Rc<RefCell<HashMap<PathBuf, CachedWallpaper>>>,
    on_click: F,
    on_remove: Option<Box<dyn Fn()>>,
) -> (Overlay, TileHandle)
where
    F: Fn() + 'static,
{
    let is_initially_active = *current_wp.borrow() == entry.path;

    let wrap = Overlay::new();
    wrap.style_context().add_class("kanso-wallpaper-tile-wrap");
    wrap.set_hexpand(true);

    let btn = kanso_ui::styled(
        Button::new(),
        "kanso-wallpaper-tile kanso-wallpaper-tile-btn",
    );
    btn.set_relief(ReliefStyle::None);
    btn.set_hexpand(true);
    btn.set_tooltip_text(Some(&entry.path.to_string_lossy()));
    super::set_current(&btn, is_initially_active);
    if let Some(a) = btn.accessible() {
        a.set_name(&entry.label);
    }

    let canvas = DrawingArea::new();
    canvas.set_size_request(TILE_MIN_WIDTH, TILE_HEIGHT);
    canvas.set_hexpand(true);

    {
        let path = entry.path.clone();
        let label = entry.label.clone();
        let current_wp = current_wp.clone();
        let cache = cache.clone();
        let btn_weak = btn.downgrade();
        canvas.connect_draw(move |area, cr| {
            let alloc = area.allocation();
            let w = alloc.width() as f64;
            let h = alloc.height() as f64;
            let is_active = *current_wp.borrow() == path;
            let hovered = btn_weak
                .upgrade()
                .is_some_and(|b| b.state_flags().contains(StateFlags::PRELIGHT));
            let cached = cache.borrow().get(&path).cloned();
            draw_gallery_tile(area, cr, w, h, cached.as_ref(), &label, is_active, hovered);
            glib::Propagation::Proceed
        });
    }

    btn.add(&canvas);
    btn.connect_clicked(move |_| on_click());
    wrap.add(&btn);

    let remove_btn = on_remove.map(|remove_cb| {
        let rm = kanso_ui::styled(Button::new(), "kanso-wallpaper-remove-btn");
        rm.set_relief(ReliefStyle::None);
        rm.set_halign(Align::End);
        rm.set_valign(Align::Start);
        rm.set_margin_top(6);
        rm.set_margin_end(6);
        rm.set_tooltip_text(Some("Remove from saved wallpapers"));
        rm.set_no_show_all(true);
        rm.set_visible(!entry.builtin && !is_initially_active);
        if let Some(a) = rm.accessible() {
            a.set_name(&format!("Remove {}", entry.label));
        }
        let icon = Image::from_icon_name(Some("window-close-symbolic"), gtk::IconSize::Menu);
        icon.set_pixel_size(12);
        icon.show();
        rm.set_image(Some(&icon));
        rm.set_always_show_image(true);
        rm.connect_clicked(move |_| remove_cb());
        wrap.add_overlay(&rm);
        wrap.set_overlay_pass_through(&rm, false);
        rm
    });

    let handle = TileHandle {
        path: entry.path.clone(),
        builtin: entry.builtin,
        button: btn,
        canvas,
        remove_btn,
    };

    (wrap, handle)
}

fn build_add_image_tile<F>(on_click: F) -> Button
where
    F: Fn(&Button) + 'static,
{
    let btn = kanso_ui::styled(Button::new(), "kanso-wallpaper-add-tile");
    btn.set_relief(ReliefStyle::None);
    btn.set_hexpand(true);
    btn.set_size_request(TILE_MIN_WIDTH, TILE_HEIGHT);
    btn.set_tooltip_text(Some("Browse or drop a custom wallpaper image"));
    if let Some(a) = btn.accessible() {
        a.set_name("Add image");
    }

    let inner = GtkBox::new(Orientation::Vertical, 6);
    inner.set_halign(Align::Center);
    inner.set_valign(Align::Center);

    let icon = Image::from_icon_name(Some("list-add-symbolic"), gtk::IconSize::LargeToolbar);
    icon.set_pixel_size(20);
    icon.style_context().add_class("kanso-muted");

    let lbl = Label::new(Some("Add image"));
    lbl.style_context().add_class("kanso-body-medium");
    lbl.style_context().add_class("kanso-muted");

    inner.pack_start(&icon, false, false, 0);
    inner.pack_start(&lbl, false, false, 0);
    btn.add(&inner);

    btn.connect_clicked(move |b| on_click(b));
    btn
}

fn initial_chooser_dir(paths: &KansoPaths, current: &Path) -> Option<PathBuf> {
    if !is_builtin_wallpaper(paths, current) {
        if let Some(parent) = current.parent() {
            if parent.is_dir() {
                return Some(parent.to_path_buf());
            }
        }
    }
    let wallpapers_dir = paths.user_pictures_dir().join("Wallpapers");
    if wallpapers_dir.is_dir() {
        return Some(wallpapers_dir);
    }
    let pictures = paths.user_pictures_dir();
    if pictures.is_dir() {
        return Some(pictures);
    }
    let downloads = paths.home.join("Downloads");
    if downloads.is_dir() {
        return Some(downloads);
    }
    None
}

fn run_preview_file_chooser(
    parent_win: Option<&Window>,
    initial_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let dialog = FileChooserDialog::with_buttons(
        Some("Choose Wallpaper"),
        parent_win,
        FileChooserAction::Open,
        &[
            ("Cancel", ResponseType::Cancel),
            ("Apply", ResponseType::Accept),
        ],
    );
    dialog.set_select_multiple(true);
    if let Some(dir) = initial_dir {
        let _ = dialog.set_current_folder(dir);
    }

    let img_filter = FileFilter::new();
    img_filter.set_name(Some("Images (PNG, JPEG, WebP, GIF, BMP)"));
    for mime in [
        "image/png",
        "image/jpeg",
        "image/webp",
        "image/gif",
        "image/bmp",
        "image/tiff",
    ] {
        img_filter.add_mime_type(mime);
    }
    for pat in [
        "*.png", "*.PNG", "*.jpg", "*.JPG", "*.jpeg", "*.JPEG", "*.webp", "*.WEBP", "*.gif",
        "*.GIF", "*.bmp", "*.BMP", "*.qoi", "*.QOI",
    ] {
        img_filter.add_pattern(pat);
    }
    dialog.add_filter(img_filter);

    let all_filter = FileFilter::new();
    all_filter.set_name(Some("All Files"));
    all_filter.add_pattern("*");
    dialog.add_filter(all_filter);

    // Live image preview sidebar inside the file chooser.
    let preview_box = GtkBox::new(Orientation::Vertical, 8);
    preview_box.set_valign(Align::Center);
    preview_box.set_margin_start(12);
    preview_box.set_margin_end(12);
    preview_box.set_size_request(236, -1);

    let preview_img = Image::new();
    preview_img.set_size_request(220, 148);
    let preview_meta = Label::new(None);
    preview_meta.style_context().add_class("kanso-caption");
    preview_meta.style_context().add_class("kanso-muted");
    preview_meta.set_halign(Align::Center);

    preview_box.pack_start(&preview_img, false, false, 0);
    preview_box.pack_start(&preview_meta, false, false, 0);
    preview_box.show_all();

    dialog.set_preview_widget(&preview_box);
    dialog.set_use_preview_label(false);
    dialog.set_preview_widget_active(false);

    {
        let preview_img = preview_img.clone();
        let preview_meta = preview_meta.clone();
        dialog.connect_update_preview(move |chooser| {
            let Some(file) = chooser.preview_filename() else {
                chooser.set_preview_widget_active(false);
                return;
            };
            if !file.is_file() {
                chooser.set_preview_widget_active(false);
                return;
            }
            if let Ok(pb) = Pixbuf::from_file_at_scale(&file, 220, 148, true) {
                preview_img.set_from_pixbuf(Some(&pb));
                if let Some((fmt, w, h)) = Pixbuf::file_info(&file) {
                    let fmt_name = fmt
                        .name()
                        .map(|s| s.to_ascii_uppercase())
                        .unwrap_or_else(|| fallback_ext_label(&file));
                    preview_meta.set_text(&format!("{w} × {h} · {fmt_name}"));
                } else {
                    preview_meta.set_text("");
                }
                chooser.set_preview_widget_active(true);
            } else {
                chooser.set_preview_widget_active(false);
            }
        });
    }

    let picked = if dialog.run() == ResponseType::Accept {
        dialog.filenames()
    } else {
        Vec::new()
    };
    dialog.close();
    picked
}

// ── Cairo Rendering Helpers ─────────────────────────────────────────────────

fn rounded_rect_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI * 0.5);
    cr.arc(x + r, y + h - r, r, PI * 0.5, PI);
    cr.arc(x + r, y + r, r, PI, PI * 1.5);
    cr.close_path();
}

fn lookup_rgba(
    area: &DrawingArea,
    token: &str,
    fallback: (f64, f64, f64, f64),
) -> (f64, f64, f64, f64) {
    area.style_context()
        .lookup_color(token)
        .map(|c| (c.red(), c.green(), c.blue(), c.alpha()))
        .unwrap_or(fallback)
}

fn draw_pixbuf_with_fit(
    cr: &cairo::Context,
    pb: &Pixbuf,
    w: f64,
    h: f64,
    fit: WallpaperFit,
    orig_w: i32,
    orig_h: i32,
) {
    let pw = pb.width().max(1) as f64;
    let ph = pb.height().max(1) as f64;

    let _ = cr.save();
    match fit {
        WallpaperFit::Crop => {
            let scale = (w / pw).max(h / ph);
            let draw_w = pw * scale;
            let draw_h = ph * scale;
            let ox = (w - draw_w) * 0.5;
            let oy = (h - draw_h) * 0.5;
            cr.translate(ox, oy);
            cr.scale(scale, scale);
            cr.set_source_pixbuf(pb, 0.0, 0.0);
            let _ = cr.paint();
        }
        WallpaperFit::Fit => {
            let scale = (w / pw).min(h / ph);
            let draw_w = pw * scale;
            let draw_h = ph * scale;
            let ox = (w - draw_w) * 0.5;
            let oy = (h - draw_h) * 0.5;
            cr.translate(ox, oy);
            cr.scale(scale, scale);
            cr.set_source_pixbuf(pb, 0.0, 0.0);
            let _ = cr.paint();
        }
        WallpaperFit::Stretch => {
            cr.scale(w / pw, h / ph);
            cr.set_source_pixbuf(pb, 0.0, 0.0);
            let _ = cr.paint();
        }
        WallpaperFit::No => {
            // Simulate unscaled centering relative to a 1920x1080 display so users see the effect clearly.
            let ref_w = if orig_w > 0 { orig_w as f64 } else { pw };
            let ref_h = if orig_h > 0 { orig_h as f64 } else { ph };
            let target_w = (ref_w / 1920.0) * w;
            let target_h = (ref_h / 1080.0) * h;
            let sx = target_w / pw;
            let sy = target_h / ph;
            let ox = (w - target_w) * 0.5;
            let oy = (h - target_h) * 0.5;
            cr.translate(ox, oy);
            cr.scale(sx, sy);
            cr.set_source_pixbuf(pb, 0.0, 0.0);
            let _ = cr.paint();
        }
    }
    let _ = cr.restore();
}

fn draw_hero_preview(
    area: &DrawingArea,
    cr: &cairo::Context,
    w: f64,
    h: f64,
    cached: Option<&CachedWallpaper>,
    fit: WallpaperFit,
    drop_active: bool,
) {
    if w <= 2.0 || h <= 2.0 {
        return;
    }
    let radius = 8.0;
    let bg = lookup_rgba(area, "kanso_bg_recessed", (0.12, 0.12, 0.12, 1.0));
    let border = lookup_rgba(area, "kanso_border_hi", (1.0, 1.0, 1.0, 0.18));
    let accent = lookup_rgba(area, "kanso_accent", (0.89, 0.89, 0.91, 1.0));

    let _ = cr.save();
    rounded_rect_path(cr, 0.5, 0.5, w - 1.0, h - 1.0, radius);
    cr.clip();

    // Theme-matched backdrop (visible in Fit/Center modes or while decoding).
    cr.set_source_rgba(bg.0, bg.1, bg.2, 1.0);
    let _ = cr.paint();

    if let Some(info) = cached {
        if let Some(pb) = info.pixbuf.as_ref() {
            draw_pixbuf_with_fit(cr, pb, w, h, fit, info.orig_width, info.orig_height);
        }
    }

    if drop_active {
        cr.set_source_rgba(0.06, 0.06, 0.06, 0.58);
        let _ = cr.paint();
        cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
        cr.set_font_size(12.5);
        let prompt = "Drop image to apply";
        if let Ok(ext) = cr.text_extents(prompt) {
            let tx = (w - ext.width()) * 0.5 - ext.x_bearing();
            let ty = (h - ext.height()) * 0.5 - ext.y_bearing();
            cr.move_to(tx, ty);
            cr.set_source_rgba(0.96, 0.96, 0.96, 0.96);
            let _ = cr.show_text(prompt);
        }
    }

    let _ = cr.restore();

    // Crisp outer border
    rounded_rect_path(cr, 0.75, 0.75, w - 1.5, h - 1.5, radius);
    if drop_active {
        cr.set_source_rgba(accent.0, accent.1, accent.2, 0.95);
        cr.set_line_width(2.0);
    } else {
        cr.set_source_rgba(border.0, border.1, border.2, border.3.max(0.18));
        cr.set_line_width(1.0);
    }
    let _ = cr.stroke();
}

#[allow(clippy::too_many_arguments)]
fn draw_gallery_tile(
    area: &DrawingArea,
    cr: &cairo::Context,
    w: f64,
    h: f64,
    cached: Option<&CachedWallpaper>,
    label: &str,
    is_active: bool,
    hovered: bool,
) {
    if w <= 2.0 || h <= 2.0 {
        return;
    }
    let inset = if is_active { 1.5 } else { 0.5 };
    let radius = 10.0;
    let bg = lookup_rgba(area, "kanso_bg_recessed", (0.14, 0.14, 0.14, 1.0));
    let border = lookup_rgba(area, "kanso_border", (1.0, 1.0, 1.0, 0.12));
    let border_hi = lookup_rgba(area, "kanso_border_hi", (1.0, 1.0, 1.0, 0.24));
    let accent = lookup_rgba(area, "kanso_accent", (0.89, 0.89, 0.91, 1.0));
    let accent_fg = lookup_rgba(area, "kanso_accent_fg", (0.08, 0.08, 0.08, 1.0));

    let _ = cr.save();
    rounded_rect_path(cr, inset, inset, w - inset * 2.0, h - inset * 2.0, radius);
    cr.clip();

    cr.set_source_rgba(bg.0, bg.1, bg.2, 1.0);
    let _ = cr.paint();

    if let Some(info) = cached {
        if let Some(pb) = info.pixbuf.as_ref() {
            draw_pixbuf_with_fit(
                cr,
                pb,
                w,
                h,
                WallpaperFit::Crop,
                info.orig_width,
                info.orig_height,
            );
        }
    }

    // Subtle interactive lift on hover
    if hovered && !is_active {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.06);
        let _ = cr.paint();
    }

    // Bottom gradient scrim for guaranteed caption legibility over both Dark and Light artwork
    let scrim = cairo::LinearGradient::new(0.0, h * 0.48, 0.0, h);
    scrim.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
    scrim.add_color_stop_rgba(0.55, 0.0, 0.0, 0.0, 0.34);
    scrim.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.72);
    let _ = cr.set_source(&scrim);
    cr.rectangle(0.0, h * 0.48, w, h * 0.52);
    let _ = cr.fill();

    // Caption text inside bottom scrim
    let pad_x = 10.0;
    cr.select_font_face(
        "Sans",
        cairo::FontSlant::Normal,
        if is_active {
            cairo::FontWeight::Bold
        } else {
            cairo::FontWeight::Normal
        },
    );
    cr.set_font_size(12.0);
    let shown = truncate_for_width(cr, label, (w - pad_x * 2.0).max(20.0));
    let baseline_y = (h - 10.0).max(16.0);

    // Subtle dark text shadow for crispness
    cr.move_to(pad_x, baseline_y + 1.0);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.55);
    let _ = cr.show_text(&shown);

    cr.move_to(pad_x, baseline_y);
    cr.set_source_rgba(0.97, 0.97, 0.97, 0.96);
    let _ = cr.show_text(&shown);

    // Active accent checkmark badge in top-right corner
    if is_active {
        let badge_r = 10.0;
        let cx = w - 16.0;
        let cy = 16.0;
        // Soft drop halo behind badge
        cr.arc(cx, cy + 1.0, badge_r + 1.0, 0.0, 2.0 * PI);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.32);
        let _ = cr.fill();

        cr.arc(cx, cy, badge_r, 0.0, 2.0 * PI);
        cr.set_source_rgba(accent.0, accent.1, accent.2, 1.0);
        let _ = cr.fill();

        // Crisp vector checkmark
        cr.set_source_rgba(accent_fg.0, accent_fg.1, accent_fg.2, 1.0);
        cr.set_line_width(2.0);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.set_line_join(cairo::LineJoin::Round);
        cr.move_to(cx - 4.0, cy + 0.3);
        cr.line_to(cx - 1.2, cy + 3.1);
        cr.line_to(cx + 4.3, cy - 2.9);
        let _ = cr.stroke();
    }

    let _ = cr.restore();

    // Outer frame stroke
    rounded_rect_path(cr, inset, inset, w - inset * 2.0, h - inset * 2.0, radius);
    if is_active {
        cr.set_source_rgba(accent.0, accent.1, accent.2, 1.0);
        cr.set_line_width(2.2);
    } else if hovered {
        cr.set_source_rgba(border_hi.0, border_hi.1, border_hi.2, border_hi.3.max(0.30));
        cr.set_line_width(1.2);
    } else {
        cr.set_source_rgba(border.0, border.1, border.2, border.3.max(0.14));
        cr.set_line_width(1.0);
    }
    let _ = cr.stroke();
}

fn truncate_for_width(cr: &cairo::Context, text: &str, max_w: f64) -> String {
    if max_w <= 12.0 {
        return String::new();
    }
    if cr.text_extents(text).is_ok_and(|e| e.width() <= max_w) {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let candidate = format!("{}…", chars.iter().collect::<String>().trim_end());
        if cr
            .text_extents(&candidate)
            .is_ok_and(|e| e.width() <= max_w)
        {
            return candidate;
        }
    }
    String::new()
}
