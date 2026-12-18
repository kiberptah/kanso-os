use crate::glint::{self, GlintOptions};
use crate::pages::{make_section, make_setting_row, UndoFooter};
use gdk::prelude::GdkContextExt;
use gtk::cairo;
use gtk::gdk_pixbuf::{Colorspace, Pixbuf};
use gtk::glib;
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, DestDefaults, DrawingArea, FileChooserAction, FileChooserDialog,
    FileFilter, Image, Label, Orientation, Overlay, PolicyType, ReliefStyle, ResponseType,
    ScrolledWindow, ShadowType, StateFlags, TargetEntry, TargetFlags, Window,
};
use kanso_settings_core::acrylic::{read_current_wallpaper, RgbaColor, ThemeMode};
use kanso_settings_core::paths::KansoPaths;
use kanso_settings_core::wallpaper::{
    apply_gradient_wallpaper, apply_wallpaper_with_fit, is_managed_wallpaper,
    is_supported_wallpaper_file, parse_uri_list, read_wallpaper_fit, render_gradient_rgb,
    wallpaper_display_name, wallpaper_source_hint, GradientWallpaperState, WallpaperEntry,
    WallpaperFit, WallpaperLibrary,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const TILE_WIDTH: i32 = 124;
const TILE_HEIGHT: i32 = 72;
const TILE_SPACING: i32 = 8;
const WHEEL_SCROLL_STEP_PX: f64 = 72.0;
const DECODE_MAX_WIDTH: i32 = 256;
const DECODE_MAX_HEIGHT: i32 = 160;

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

impl DecodedPayload {
    fn into_cached(self) -> (PathBuf, CachedWallpaper) {
        (
            self.path,
            CachedWallpaper {
                pixbuf: self.pixels.map(DecodedPixels::into_pixbuf),
                orig_width: self.orig_width,
                orig_height: self.orig_height,
                format_name: self.format_name,
            },
        )
    }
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

fn format_tile_tooltip(
    paths: &KansoPaths,
    path: &Path,
    cached: Option<&CachedWallpaper>,
) -> String {
    let name = wallpaper_display_name(path);
    let source = wallpaper_source_hint(paths, path);
    if let Some(info) = cached {
        if info.orig_width > 0 && info.orig_height > 0 {
            return format!(
                "{name}\n{} × {} · {} · {}",
                info.orig_width, info.orig_height, info.format_name, source
            );
        }
    }
    format!("{name}\n{source}")
}

type OnWallpaperAppliedFn = Rc<dyn Fn(&Path, WallpaperFit, GradientWallpaperState)>;
type SyncWallpaperFn =
    Rc<dyn Fn(&Path, WallpaperFit, ThemeMode, RgbaColor, Option<&GradientWallpaperState>)>;
type SyncThemeFn = Rc<dyn Fn(ThemeMode, RgbaColor)>;
type ApplySelectionFn = Rc<dyn Fn(&Path, WallpaperFit, bool)>;
type RebuildSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

struct TileHandle {
    path: PathBuf,
    builtin: bool,
    button: Button,
    canvas: DrawingArea,
    remove_btn: Option<Button>,
}

struct GradientTileHandle {
    button: Button,
    canvas: DrawingArea,
}

type GradientPreviewCache = Rc<RefCell<Option<((ThemeMode, String, u64), Pixbuf)>>>;

#[derive(Clone)]
pub struct WallpaperSection {
    pub section: GtkBox,
    pub presets_row: GtkBox,
    pub custom_row: GtkBox,
    paths: KansoPaths,
    sync_fn: SyncWallpaperFn,
    sync_theme_fn: SyncThemeFn,
}

impl WallpaperSection {
    pub fn sync(
        &self,
        path: &Path,
        fit: WallpaperFit,
        mode: ThemeMode,
        accent: RgbaColor,
        gradient: Option<&GradientWallpaperState>,
    ) {
        (self.sync_fn)(path, fit, mode, accent, gradient);
    }

    pub fn sync_theme(&self, mode: ThemeMode, accent: RgbaColor) {
        (self.sync_theme_fn)(mode, accent);
    }

    pub fn reload(
        &self,
        mode: ThemeMode,
        accent: RgbaColor,
    ) -> (PathBuf, WallpaperFit, GradientWallpaperState) {
        let latest = read_current_wallpaper(&self.paths);
        let fit = read_wallpaper_fit(&self.paths);
        let gradient = WallpaperLibrary::load(&self.paths).gradient;
        self.sync(&latest, fit, mode, accent, Some(&gradient));
        (latest, fit, gradient)
    }
}

pub fn build_wallpaper_section<F>(
    paths: KansoPaths,
    initial_mode: ThemeMode,
    initial_accent: RgbaColor,
    footer: UndoFooter,
    on_applied: F,
) -> WallpaperSection
where
    F: Fn(&Path, WallpaperFit, GradientWallpaperState) + 'static,
{
    let initial_wp = read_current_wallpaper(&paths);
    let initial_fit = read_wallpaper_fit(&paths);
    let mut initial_library = WallpaperLibrary::load(&paths);
    if initial_library.remember(&paths, &initial_wp) {
        let _ = initial_library.save(&paths, false);
    }

    let current_wp = Rc::new(RefCell::new(initial_wp.clone()));
    let current_fit = Rc::new(RefCell::new(initial_fit));
    let current_mode = Rc::new(Cell::new(initial_mode));
    let current_accent = Rc::new(Cell::new(initial_accent));
    let library = Rc::new(RefCell::new(initial_library));
    let drop_hover = Rc::new(Cell::new(false));
    let cache: Rc<RefCell<HashMap<PathBuf, CachedWallpaper>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let gradient_preview_cache: GradientPreviewCache = Rc::new(RefCell::new(None));
    let inflight: Rc<RefCell<HashSet<PathBuf>>> = Rc::new(RefCell::new(HashSet::new()));

    let section = make_section("Wallpaper", None);

    // ── Single-Line Scrollable Wallpaper Strip ──────────────────────
    let presets_row = kanso_ui::styled(
        GtkBox::new(Orientation::Vertical, 0),
        "kanso-wallpaper-strip-host kanso-wallpaper-preview",
    );
    presets_row.set_hexpand(true);

    let strip_overlay = Overlay::new();
    strip_overlay.set_hexpand(true);

    let scroller = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scroller.set_policy(PolicyType::Automatic, PolicyType::Never);
    scroller.set_shadow_type(ShadowType::None);
    scroller.set_propagate_natural_height(true);
    scroller.set_propagate_natural_width(false);
    scroller.set_overlay_scrolling(false);
    scroller.set_hexpand(true);
    kanso_ui::attach_scrollbars(&scroller);
    scroller.add_events(gdk::EventMask::SCROLL_MASK | gdk::EventMask::SMOOTH_SCROLL_MASK);
    scroller
        .style_context()
        .add_class("kanso-wallpaper-scroller");

    let strip_box = GtkBox::new(Orientation::Horizontal, TILE_SPACING);
    strip_box.set_valign(Align::Center);
    strip_box.set_margin_top(2);
    strip_box.set_margin_bottom(2);
    scroller.add(&strip_box);
    if let Some(viewport) = scroller.child() {
        viewport.add_events(gdk::EventMask::SCROLL_MASK | gdk::EventMask::SMOOTH_SCROLL_MASK);
    }
    strip_overlay.add(&scroller);

    // Subtle edge scroll buttons shown only when the strip overflows in that direction.
    let left_nav = build_strip_nav_button("go-previous-symbolic", "Scroll wallpapers left");
    left_nav.set_halign(Align::Start);
    left_nav.set_valign(Align::Center);
    left_nav.set_margin_start(6);
    left_nav.set_no_show_all(true);
    left_nav.set_visible(false);

    let right_nav = build_strip_nav_button("go-next-symbolic", "Scroll wallpapers right");
    right_nav.set_halign(Align::End);
    right_nav.set_valign(Align::Center);
    right_nav.set_margin_end(6);
    right_nav.set_no_show_all(true);
    right_nav.set_visible(false);

    strip_overlay.add_overlay(&left_nav);
    strip_overlay.add_overlay(&right_nav);
    strip_overlay.set_overlay_pass_through(&left_nav, false);
    strip_overlay.set_overlay_pass_through(&right_nav, false);

    presets_row.pack_start(&strip_overlay, true, true, 0);
    section.pack_start(&presets_row, false, false, 0);

    let hadj = scroller.hadjustment();
    let update_nav_visibility: Rc<dyn Fn()> = {
        let hadj = hadj.clone();
        let left_nav = left_nav.clone();
        let right_nav = right_nav.clone();
        Rc::new(move || {
            let val = hadj.value();
            let upper = hadj.upper();
            let page = hadj.page_size();
            let max_scroll = (upper - page).max(0.0);
            left_nav.set_visible(val > 2.0);
            right_nav.set_visible(max_scroll - val > 2.0);
        })
    };
    {
        let update = update_nav_visibility.clone();
        hadj.connect_value_changed(move |_| update());
    }
    {
        let update = update_nav_visibility.clone();
        hadj.connect_changed(move |_| update());
    }
    {
        let hadj = hadj.clone();
        left_nav.connect_clicked(move |_| {
            let step = (TILE_WIDTH + TILE_SPACING) as f64;
            let target = (hadj.value() - step).max(0.0);
            hadj.set_value(target);
        });
    }
    {
        let hadj = hadj.clone();
        right_nav.connect_clicked(move |_| {
            let step = (TILE_WIDTH + TILE_SPACING) as f64;
            let max_val = (hadj.upper() - hadj.page_size()).max(0.0);
            let target = (hadj.value() + step).min(max_val);
            hadj.set_value(target);
        });
    }

    // Translate vertical mouse-wheel scrolling over the strip into horizontal scrolling when overflowing.
    let handle_strip_wheel: Rc<dyn Fn(&gdk::EventScroll) -> glib::Propagation> = {
        let hadj = hadj.clone();
        Rc::new(move |ev: &gdk::EventScroll| {
            let Some(delta) = scroll_event_horizontal_delta(ev) else {
                return glib::Propagation::Proceed;
            };
            let Some(next) = compute_horizontal_wheel_scroll(
                hadj.value(),
                hadj.upper(),
                hadj.page_size(),
                delta,
            ) else {
                return glib::Propagation::Proceed;
            };
            hadj.set_value(next);
            glib::Propagation::Stop
        })
    };
    {
        let on_wheel = handle_strip_wheel.clone();
        scroller.connect_scroll_event(move |_, ev| on_wheel(ev));
    }
    for nav in [&left_nav, &right_nav] {
        nav.add_events(gdk::EventMask::SCROLL_MASK | gdk::EventMask::SMOOTH_SCROLL_MASK);
        let on_wheel = handle_strip_wheel.clone();
        nav.connect_scroll_event(move |_, ev| on_wheel(ev));
    }

    let tile_handles: Rc<RefCell<Vec<TileHandle>>> = Rc::new(RefCell::new(Vec::new()));
    let gradient_handle: Rc<RefCell<Option<GradientTileHandle>>> = Rc::new(RefCell::new(None));

    // ── Image Fit Row ───────────────────────────────────────────────
    let (custom_row, fit_ctrl) = make_setting_row("Image Fit", "");
    let fit_labels: Vec<&str> = WallpaperFit::ALL.iter().map(|f| f.label()).collect();
    let initial_fit_idx = WallpaperFit::ALL
        .iter()
        .position(|&f| f == initial_fit)
        .unwrap_or(0);
    let fit_seg = kanso_ui::segmented(&fit_labels, initial_fit_idx);
    fit_ctrl.pack_start(fit_seg.widget(), false, false, 0);
    section.pack_start(&custom_row, false, false, 0);

    let refresh_fit_buttons: Rc<dyn Fn()> = {
        let current_fit = current_fit.clone();
        let fit_seg = fit_seg.clone();
        Rc::new(move || {
            let fit = *current_fit.borrow();
            if let Some(idx) = WallpaperFit::ALL.iter().position(|&f| f == fit) {
                fit_seg.set_active_quiet(idx);
            }
        })
    };

    // Helper: decode any uncached image paths on a background worker thread and trigger redraws.
    let request_decode: Rc<dyn Fn(Vec<PathBuf>)> = {
        let paths = paths.clone();
        let cache = cache.clone();
        let inflight = inflight.clone();
        let strip_weak = strip_box.downgrade();
        let tile_handles = tile_handles.clone();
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
            let paths = paths.clone();
            let cache = cache.clone();
            let inflight = inflight.clone();
            let strip_weak = strip_weak.clone();
            let tile_handles = tile_handles.clone();
            glib::timeout_add_local(Duration::from_millis(16), move || {
                let mut updated = false;
                let mut disconnected = false;
                loop {
                    match rx.try_recv() {
                        Ok(payload) => {
                            inflight.borrow_mut().remove(&payload.path);
                            let (path, thumbnail) = payload.into_cached();
                            cache.borrow_mut().insert(path, thumbnail);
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
                    let c = cache.borrow();
                    for h in tile_handles.borrow().iter() {
                        let tip = format_tile_tooltip(&paths, &h.path, c.get(&h.path));
                        h.button.set_tooltip_text(Some(&tip));
                    }
                    if let Some(s) = strip_weak.upgrade() {
                        s.queue_draw();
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

    // Forward-declared closures so strip tiles, chooser, DnD, and remove actions share one source of truth.
    let rebuild_strip_slot: RebuildSlot = Rc::new(RefCell::new(None));
    let on_applied: OnWallpaperAppliedFn = Rc::new(on_applied);

    // Supersede a slow import if the user changes the selection or leaves the page.
    let import_generation = Rc::new(Cell::new(0u64));
    {
        let generation = import_generation.clone();
        section.connect_unmap(move |_| generation.set(generation.get().wrapping_add(1)));
    }

    let apply_selection: ApplySelectionFn = {
        let paths = paths.clone();
        let current_wp = current_wp.clone();
        let current_fit = current_fit.clone();
        let library = library.clone();
        let footer = footer.clone();
        let on_applied = on_applied.clone();
        let refresh_fit_buttons = refresh_fit_buttons.clone();
        let rebuild_strip_slot = rebuild_strip_slot.clone();
        let generation = import_generation.clone();
        let tile_handles = tile_handles.clone();
        let gradient_handle = gradient_handle.clone();
        let current_mode = current_mode.clone();
        let strip_box = strip_box.clone();
        let hadj = hadj.clone();
        Rc::new(move |wp: &Path, fit: WallpaperFit, reveal: bool| {
            generation.set(generation.get().wrapping_add(1));
            match apply_wallpaper_with_fit(&paths, wp, fit, false) {
                Ok(_) => {
                    *current_wp.borrow_mut() = wp.to_path_buf();
                    *current_fit.borrow_mut() = fit;
                    let added_to_lib = library.borrow_mut().remember(&paths, wp);
                    if added_to_lib {
                        let _ = library.borrow().save(&paths, false);
                    }
                    let grad_snapshot = library.borrow().gradient.clone();
                    refresh_fit_buttons();
                    if let Some(rebuild) = rebuild_strip_slot.borrow().as_ref() {
                        rebuild();
                    }
                    on_applied(wp, fit, grad_snapshot);
                    if reveal {
                        let canvas = if wp
                            == paths.gradient_wallpaper(current_mode.get() == ThemeMode::Dark)
                        {
                            gradient_handle
                                .borrow()
                                .as_ref()
                                .map(|tile| tile.canvas.clone())
                        } else {
                            tile_handles
                                .borrow()
                                .iter()
                                .find(|tile| tile.path == wp)
                                .map(|tile| tile.canvas.clone())
                        };
                        if let Some(canvas) = canvas {
                            reveal_thumbnail(&canvas, &strip_box, &hadj);
                        }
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

    let apply_gradient_click: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let current_wp = current_wp.clone();
        let current_fit = current_fit.clone();
        let current_mode = current_mode.clone();
        let current_accent = current_accent.clone();
        let library = library.clone();
        let footer = footer.clone();
        let on_applied = on_applied.clone();
        let refresh_fit_buttons = refresh_fit_buttons.clone();
        let rebuild_strip_slot = rebuild_strip_slot.clone();
        let generation = import_generation.clone();
        Rc::new(move || {
            generation.set(generation.get().wrapping_add(1));
            let mode = current_mode.get();
            let accent = current_accent.get();
            let fit = *current_fit.borrow();
            let target_path = paths.gradient_wallpaper(mode == ThemeMode::Dark);
            let already_active = *current_wp.borrow() == target_path;

            let (seed, force_render) = {
                let mut lib = library.borrow_mut();
                let slot = lib.gradient.for_mode_mut(mode);
                if already_active {
                    let next = GradientWallpaperState::next_seed(slot.seed);
                    slot.seed = next;
                    (next, true)
                } else {
                    (slot.seed, false)
                }
            };

            match apply_gradient_wallpaper(&paths, mode, accent, seed, fit, force_render, false) {
                Ok((applied_path, _)) => {
                    *current_wp.borrow_mut() = applied_path.clone();
                    let grad_snapshot = {
                        let mut lib = library.borrow_mut();
                        let slot = lib.gradient.for_mode_mut(mode);
                        slot.seed = seed;
                        slot.rendered_accent = Some(accent.to_hex());
                        lib.gradient.clone()
                    };
                    refresh_fit_buttons();
                    if let Some(rebuild) = rebuild_strip_slot.borrow().as_ref() {
                        rebuild();
                    }
                    on_applied(&applied_path, fit, grad_snapshot);
                    if already_active {
                        footer.set_status_ok(&format!(
                            "Regenerated {} gradient wallpaper.",
                            mode.label()
                        ));
                    } else {
                        footer.set_status_ok(&format!(
                            "Applied {} gradient wallpaper.",
                            mode.label()
                        ));
                    }
                }
                Err(err) => {
                    footer.set_status_warn(&format!("Gradient wallpaper error: {err}"));
                }
            }
        })
    };

    // All imports use the same decoder and the normal selection/Undo path.
    let import_images: Rc<dyn Fn(Vec<PathBuf>)> = {
        let paths = paths.clone();
        let current_fit = current_fit.clone();
        let library = library.clone();
        let apply_selection = apply_selection.clone();
        let cache = cache.clone();
        let footer = footer.clone();
        let generation = import_generation.clone();
        Rc::new(move |images| {
            let Some(first) = images.first().cloned() else {
                return;
            };
            let id = generation.get().wrapping_add(1);
            generation.set(id);
            let generation = generation.clone();
            let paths = paths.clone();
            let current_fit = current_fit.clone();
            let library = library.clone();
            let apply_selection = apply_selection.clone();
            let cache = cache.clone();
            let footer = footer.clone();
            glib::MainContext::default().spawn_local(async move {
                let decoded = gtk::gio::spawn_blocking(move || {
                    is_supported_wallpaper_file(&first).then(|| decode_wallpaper_off_thread(&first))
                })
                .await;
                if generation.get() != id {
                    return;
                }
                let Some(payload) = decoded.ok().flatten().filter(|p| p.pixels.is_some()) else {
                    footer.set_status_warn(
                        "Could not read this wallpaper. Choose a supported image file.",
                    );
                    return;
                };
                let (path, thumbnail) = payload.into_cached();
                cache.borrow_mut().insert(path.clone(), thumbnail);
                {
                    let mut lib = library.borrow_mut();
                    let mut changed = false;
                    for extra in images.iter().skip(1).rev() {
                        if is_supported_wallpaper_file(extra) {
                            changed |= lib.remember(&paths, extra);
                        }
                    }
                    if changed {
                        if let Err(err) = lib.save(&paths, false) {
                            footer.set_status_warn(&format!("Wallpaper error: {err}"));
                            return;
                        }
                    }
                }
                let fit = *current_fit.borrow();
                apply_selection(&path, fit, true);
            });
        })
    };

    let actions = gtk::gio::SimpleActionGroup::new();
    let set = gtk::gio::SimpleAction::new("set", Some(&PathBuf::static_variant_type()));
    {
        let import_images = import_images.clone();
        set.connect_activate(move |_, value| {
            if let Some(path) = value.and_then(|v| v.get::<PathBuf>()) {
                import_images(vec![path]);
            }
        });
    }
    actions.add_action(&set);
    section.insert_action_group("wallpaper", Some(&actions));

    let open_chooser: Rc<dyn Fn(&gtk::Widget)> = {
        let paths = paths.clone();
        let current_wp = current_wp.clone();
        let import_images = import_images.clone();
        Rc::new(move |anchor: &gtk::Widget| {
            let parent_win = anchor.toplevel().and_then(|w| w.downcast::<Window>().ok());
            let initial_dir = initial_chooser_dir(&paths, &current_wp.borrow());
            import_images(run_preview_file_chooser(
                parent_win.as_ref(),
                initial_dir.as_deref(),
            ));
        })
    };

    // Build or update in-place the single-line horizontal strip:
    // [Gradient (select/regenerate)] + [extra/custom tiles...] + [+ Add image].
    // Updating selection in-place preserves keyboard focus and avoids widget churn on clicks/Undo.
    let rebuild_strip: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let strip_box = strip_box.clone();
        let tile_handles = tile_handles.clone();
        let gradient_handle = gradient_handle.clone();
        let current_wp = current_wp.clone();
        let current_fit = current_fit.clone();
        let current_mode = current_mode.clone();
        let current_accent = current_accent.clone();
        let library = library.clone();
        let cache = cache.clone();
        let gradient_preview_cache = gradient_preview_cache.clone();
        let request_decode = request_decode.clone();
        let apply_selection = apply_selection.clone();
        let apply_gradient_click = apply_gradient_click.clone();
        let open_chooser = open_chooser.clone();
        let footer = footer.clone();
        let rebuild_strip_slot = rebuild_strip_slot.clone();
        let update_nav_visibility = update_nav_visibility.clone();
        Rc::new(move || {
            let active_wp = current_wp.borrow().clone();
            let mode = current_mode.get();
            let grad_target = paths.gradient_wallpaper(mode == ThemeMode::Dark);
            let grad_active = active_wp == grad_target;
            let entries = library.borrow().all_entries(&paths, &active_wp);
            let decode_queue: Vec<PathBuf> = entries.iter().map(|e| e.path.clone()).collect();

            let same_entries = {
                let handles = tile_handles.borrow();
                gradient_handle.borrow().is_some()
                    && handles.len() == entries.len()
                    && handles
                        .iter()
                        .zip(entries.iter())
                        .all(|(h, e)| h.path == e.path && h.builtin == e.builtin)
            };

            if same_entries {
                if let Some(gh) = gradient_handle.borrow().as_ref() {
                    super::set_current(&gh.button, grad_active);
                    gh.button
                        .set_tooltip_text(Some(&format_gradient_tooltip(mode, grad_active)));
                    gh.canvas.queue_draw();
                }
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

            for child in strip_box.children() {
                strip_box.remove(&child);
            }
            tile_handles.borrow_mut().clear();

            // First entry: single Gradient button (selects or regenerates per-theme noisy gradient).
            let (grad_widget, gh) = build_gradient_tile(
                &paths,
                &current_wp,
                &current_mode,
                &current_accent,
                &library,
                &gradient_preview_cache,
                {
                    let apply_gradient_click = apply_gradient_click.clone();
                    move || apply_gradient_click()
                },
            );
            *gradient_handle.borrow_mut() = Some(gh);
            strip_box.pack_start(&grad_widget, false, false, 0);

            for entry in &entries {
                let (tile_widget, handle) = build_gallery_tile(
                    &paths,
                    entry,
                    &current_wp,
                    &cache,
                    {
                        let path = entry.path.clone();
                        let current_fit = current_fit.clone();
                        let apply_selection = apply_selection.clone();
                        move || {
                            let fit = *current_fit.borrow();
                            apply_selection(&path, fit, false);
                        }
                    },
                    if !entry.builtin {
                        let path = entry.path.clone();
                        let label = entry.label.clone();
                        let paths = paths.clone();
                        let library = library.clone();
                        let footer = footer.clone();
                        let rebuild_strip_slot = rebuild_strip_slot.clone();
                        Some(Box::new(move || {
                            if library.borrow_mut().remove(&path) {
                                let _ = library.borrow().save(&paths, false);
                                if let Some(rebuild) = rebuild_strip_slot.borrow().as_ref() {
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
                strip_box.pack_start(&tile_widget, false, false, 0);
            }

            // Final item at the end of the one-line strip: "+ Add image"
            let add_tile = build_add_image_tile({
                let open_chooser = open_chooser.clone();
                move |btn| open_chooser(btn.upcast_ref())
            });
            strip_box.pack_start(&add_tile, false, false, 0);

            strip_box.show_all();
            request_decode(decode_queue);
            let update_nav = update_nav_visibility.clone();
            glib::idle_add_local_once(move || update_nav());
        })
    };
    *rebuild_strip_slot.borrow_mut() = Some(rebuild_strip.clone());

    // Wire Image Fit segmented control.
    {
        let current_wp = current_wp.clone();
        let current_fit = current_fit.clone();
        let apply_selection = apply_selection.clone();
        fit_seg.connect_changed(move |idx| {
            let Some(&fit) = WallpaperFit::ALL.get(idx) else {
                return;
            };
            if *current_fit.borrow() == fit {
                return;
            }
            let wp = current_wp.borrow().clone();
            apply_selection(&wp, fit, false);
        });
    }

    // Wire Drag-and-Drop strictly onto the wallpaper list strip (without GTK's
    // default DestDefaults::HIGHLIGHT solid rectangle around the container).
    let drop_targets = [TargetEntry::new("text/uri-list", TargetFlags::OTHER_APP, 0)];
    presets_row.drag_dest_set(
        DestDefaults::MOTION | DestDefaults::DROP,
        &drop_targets,
        gdk::DragAction::COPY,
    );
    {
        let drop_hover = drop_hover.clone();
        presets_row.connect_drag_motion(move |host, _, _, _, _| {
            if !drop_hover.get() {
                drop_hover.set(true);
                host.style_context()
                    .add_class("kanso-wallpaper-drop-active");
            }
            true
        });
    }
    {
        let drop_hover = drop_hover.clone();
        presets_row.connect_drag_leave(move |host, _, _| {
            if drop_hover.get() {
                drop_hover.set(false);
                host.style_context()
                    .remove_class("kanso-wallpaper-drop-active");
            }
        });
    }
    {
        let drop_hover = drop_hover.clone();
        let footer = footer.clone();
        presets_row.connect_drag_data_received(move |host, _, _, _, data, _, _| {
            drop_hover.set(false);
            host.style_context()
                .remove_class("kanso-wallpaper-drop-active");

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

            import_images(valid);
        });
    }

    // External sync handler (called on Undo/Redo, Dark/Light switch, or daemon reload).
    let sync_fn: SyncWallpaperFn = {
        let paths = paths.clone();
        let current_wp = current_wp.clone();
        let current_fit = current_fit.clone();
        let current_mode = current_mode.clone();
        let current_accent = current_accent.clone();
        let library = library.clone();
        let refresh_fit_buttons = refresh_fit_buttons.clone();
        let rebuild_strip = rebuild_strip.clone();
        Rc::new(
            move |wp: &Path,
                  fit: WallpaperFit,
                  mode: ThemeMode,
                  accent: RgbaColor,
                  gradient_override: Option<&GradientWallpaperState>| {
                import_generation.set(import_generation.get().wrapping_add(1));
                *current_wp.borrow_mut() = wp.to_path_buf();
                *current_fit.borrow_mut() = fit;
                current_mode.set(mode);
                current_accent.set(accent);
                let mut loaded = WallpaperLibrary::load(&paths);
                if let Some(grad) = gradient_override {
                    loaded.gradient = grad.clone();
                }
                if loaded.remember(&paths, wp) {
                    let _ = loaded.save(&paths, false);
                }
                *library.borrow_mut() = loaded;
                refresh_fit_buttons();
                rebuild_strip();
            },
        )
    };

    let sync_theme_fn: SyncThemeFn = {
        let current_mode = current_mode.clone();
        let current_accent = current_accent.clone();
        let gradient_handle = gradient_handle.clone();
        let paths = paths.clone();
        let current_wp = current_wp.clone();
        Rc::new(move |mode: ThemeMode, accent: RgbaColor| {
            current_mode.set(mode);
            current_accent.set(accent);
            if let Some(gh) = gradient_handle.borrow().as_ref() {
                let grad_active =
                    *current_wp.borrow() == paths.gradient_wallpaper(mode == ThemeMode::Dark);
                super::set_current(&gh.button, grad_active);
                gh.button
                    .set_tooltip_text(Some(&format_gradient_tooltip(mode, grad_active)));
                gh.canvas.queue_draw();
            }
        })
    };

    // Initial render
    refresh_fit_buttons();
    rebuild_strip();

    WallpaperSection {
        section,
        presets_row,
        custom_row,
        paths,
        sync_fn,
        sync_theme_fn,
    }
}

fn reveal_thumbnail(canvas: &DrawingArea, strip: &GtkBox, adjustment: &gtk::Adjustment) {
    // New tiles need an allocation before their position in the strip is known.
    let strip = strip.downgrade();
    let adjustment = adjustment.clone();
    canvas.add_tick_callback(move |canvas, _| {
        if canvas.allocated_width() <= 1 {
            return glib::ControlFlow::Continue;
        }
        if let Some(strip) = strip.upgrade() {
            if let Some((x, _)) = canvas.translate_coordinates(&strip, 0, 0) {
                let center = f64::from(x) + f64::from(canvas.allocated_width()) / 2.0;
                adjustment.set_value(center - adjustment.page_size() / 2.0);
            }
        }
        glib::ControlFlow::Break
    });
    glint::trigger_with_options(
        canvas,
        GlintOptions::default()
            .with_corner_radius(8.0)
            .with_intensity(1.8),
    );
}

fn build_strip_nav_button(icon_name: &str, description: &str) -> Button {
    let btn = kanso_ui::styled(Button::new(), "kanso-wallpaper-nav-btn");
    btn.set_relief(ReliefStyle::None);
    btn.set_tooltip_text(Some(description));
    if let Some(a) = btn.accessible() {
        a.set_name(description);
    }
    let icon = Image::from_icon_name(Some(icon_name), gtk::IconSize::Menu);
    icon.set_pixel_size(14);
    icon.show();
    btn.set_image(Some(&icon));
    btn.set_always_show_image(true);
    btn
}

fn format_gradient_tooltip(mode: ThemeMode, active: bool) -> String {
    if active {
        format!(
            "Gradient ({})\nClick to regenerate with new pattern",
            mode.label()
        )
    } else {
        format!("Gradient ({})\nClick to generate and apply", mode.label())
    }
}

fn gradient_preview_pixbuf(
    cache: &GradientPreviewCache,
    mode: ThemeMode,
    accent: RgbaColor,
    seed: u64,
) -> Pixbuf {
    let key = (mode, accent.to_hex(), seed);
    if let Some((cached_key, pb)) = cache.borrow().as_ref() {
        if *cached_key == key {
            return pb.clone();
        }
    }
    let pw = (TILE_WIDTH * 2) as u32;
    let ph = (TILE_HEIGHT * 2) as u32;
    let rgb = render_gradient_rgb(mode, accent, seed, pw, ph);
    let data = glib::Bytes::from_owned(rgb);
    let pb = Pixbuf::from_bytes(
        &data,
        Colorspace::Rgb,
        false,
        8,
        pw as i32,
        ph as i32,
        (pw * 3) as i32,
    );
    *cache.borrow_mut() = Some((key, pb.clone()));
    pb
}

fn build_gradient_tile<F>(
    paths: &KansoPaths,
    current_wp: &Rc<RefCell<PathBuf>>,
    current_mode: &Rc<Cell<ThemeMode>>,
    current_accent: &Rc<Cell<RgbaColor>>,
    library: &Rc<RefCell<WallpaperLibrary>>,
    preview_cache: &GradientPreviewCache,
    on_click: F,
) -> (Overlay, GradientTileHandle)
where
    F: Fn() + 'static,
{
    let initial_mode = current_mode.get();
    let is_initially_active =
        *current_wp.borrow() == paths.gradient_wallpaper(initial_mode == ThemeMode::Dark);

    let wrap = Overlay::new();
    wrap.style_context().add_class("kanso-wallpaper-tile-wrap");

    let btn = kanso_ui::styled(
        Button::new(),
        "kanso-wallpaper-tile kanso-wallpaper-tile-btn kanso-wallpaper-gradient-tile",
    );
    btn.set_relief(ReliefStyle::None);
    btn.add_events(gdk::EventMask::SCROLL_MASK | gdk::EventMask::SMOOTH_SCROLL_MASK);
    btn.set_tooltip_text(Some(&format_gradient_tooltip(
        initial_mode,
        is_initially_active,
    )));
    super::set_current(&btn, is_initially_active);
    if let Some(a) = btn.accessible() {
        a.set_name("Gradient wallpaper");
    }

    let canvas = DrawingArea::new();
    canvas.set_size_request(TILE_WIDTH, TILE_HEIGHT);

    {
        let paths = paths.clone();
        let current_wp = current_wp.clone();
        let current_mode = current_mode.clone();
        let current_accent = current_accent.clone();
        let library = library.clone();
        let preview_cache = preview_cache.clone();
        let btn_weak = btn.downgrade();
        canvas.connect_draw(move |area, cr| {
            let alloc = area.allocation();
            let w = alloc.width() as f64;
            let h = alloc.height() as f64;
            let mode = current_mode.get();
            let accent = current_accent.get();
            let seed = library.borrow().gradient.for_mode(mode).seed;
            let is_active =
                *current_wp.borrow() == paths.gradient_wallpaper(mode == ThemeMode::Dark);
            let hovered = btn_weak
                .upgrade()
                .is_some_and(|b| b.state_flags().contains(StateFlags::PRELIGHT));
            let pb = gradient_preview_pixbuf(&preview_cache, mode, accent, seed);
            let caption = if is_active && hovered {
                "Regenerate"
            } else {
                "Gradient"
            };
            draw_gallery_tile_with_badge(
                area,
                cr,
                w,
                h,
                Some(&pb),
                caption,
                is_active,
                hovered,
                is_active && hovered,
            );
            glib::Propagation::Proceed
        });
    }

    {
        let canvas_weak = canvas.downgrade();
        btn.connect_state_flags_changed(move |_, _| {
            if let Some(c) = canvas_weak.upgrade() {
                c.queue_draw();
            }
        });
    }

    btn.add(&canvas);
    btn.connect_clicked(move |_| on_click());
    wrap.add(&btn);

    let handle = GradientTileHandle {
        button: btn,
        canvas,
    };
    (wrap, handle)
}

fn build_gallery_tile<F>(
    paths: &KansoPaths,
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

    let btn = kanso_ui::styled(
        Button::new(),
        "kanso-wallpaper-tile kanso-wallpaper-tile-btn",
    );
    btn.set_relief(ReliefStyle::None);
    btn.add_events(gdk::EventMask::SCROLL_MASK | gdk::EventMask::SMOOTH_SCROLL_MASK);
    let initial_tip = format_tile_tooltip(paths, &entry.path, cache.borrow().get(&entry.path));
    btn.set_tooltip_text(Some(&initial_tip));
    super::set_current(&btn, is_initially_active);
    if let Some(a) = btn.accessible() {
        a.set_name(&entry.label);
    }

    let canvas = DrawingArea::new();
    canvas.set_size_request(TILE_WIDTH, TILE_HEIGHT);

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
        rm.add_events(gdk::EventMask::SCROLL_MASK | gdk::EventMask::SMOOTH_SCROLL_MASK);
        rm.set_halign(Align::End);
        rm.set_valign(Align::Start);
        rm.set_margin_top(4);
        rm.set_margin_end(4);
        rm.set_tooltip_text(Some("Remove from saved wallpapers"));
        rm.set_no_show_all(true);
        rm.set_visible(!entry.builtin && !is_initially_active);
        if let Some(a) = rm.accessible() {
            a.set_name(&format!("Remove {}", entry.label));
        }
        let icon = Image::from_icon_name(Some("window-close-symbolic"), gtk::IconSize::Menu);
        icon.set_pixel_size(11);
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
    btn.add_events(gdk::EventMask::SCROLL_MASK | gdk::EventMask::SMOOTH_SCROLL_MASK);
    btn.set_size_request(TILE_WIDTH, TILE_HEIGHT);
    btn.set_tooltip_text(Some("Browse or drop a custom wallpaper image"));
    if let Some(a) = btn.accessible() {
        a.set_name("Add image");
    }

    let inner = GtkBox::new(Orientation::Vertical, 4);
    inner.set_halign(Align::Center);
    inner.set_valign(Align::Center);

    let icon = Image::from_icon_name(Some("list-add-symbolic"), gtk::IconSize::Button);
    icon.set_pixel_size(16);
    icon.style_context().add_class("kanso-muted");

    let lbl = Label::new(Some("Add image"));
    lbl.style_context().add_class("kanso-caption");
    lbl.style_context().add_class("kanso-muted");

    inner.pack_start(&icon, false, false, 0);
    inner.pack_start(&lbl, false, false, 0);
    btn.add(&inner);

    btn.connect_clicked(move |b| on_click(b));
    btn
}

fn initial_chooser_dir(paths: &KansoPaths, current: &Path) -> Option<PathBuf> {
    if !is_managed_wallpaper(paths, current) {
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

fn draw_pixbuf_cover(cr: &cairo::Context, pb: &Pixbuf, w: f64, h: f64) {
    let pw = pb.width().max(1) as f64;
    let ph = pb.height().max(1) as f64;
    let scale = (w / pw).max(h / ph);
    let draw_w = pw * scale;
    let draw_h = ph * scale;
    let ox = (w - draw_w) * 0.5;
    let oy = (h - draw_h) * 0.5;

    let _ = cr.save();
    cr.translate(ox, oy);
    cr.scale(scale, scale);
    cr.set_source_pixbuf(pb, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();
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
    let pb = cached.and_then(|info| info.pixbuf.as_ref());
    draw_gallery_tile_with_badge(area, cr, w, h, pb, label, is_active, hovered, false);
}

#[allow(clippy::too_many_arguments)]
fn draw_gallery_tile_with_badge(
    area: &DrawingArea,
    cr: &cairo::Context,
    w: f64,
    h: f64,
    pixbuf: Option<&Pixbuf>,
    label: &str,
    is_active: bool,
    hovered: bool,
    show_regenerate_icon: bool,
) {
    if w <= 2.0 || h <= 2.0 {
        return;
    }
    let inset = if is_active { 1.5 } else { 0.5 };
    let radius = 8.0;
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

    if let Some(pb) = pixbuf {
        draw_pixbuf_cover(cr, pb, w, h);
    }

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
    let pad_x = 8.0;
    cr.select_font_face(
        "Sans",
        cairo::FontSlant::Normal,
        if is_active {
            cairo::FontWeight::Bold
        } else {
            cairo::FontWeight::Normal
        },
    );
    cr.set_font_size(11.0);
    let shown = truncate_for_width(cr, label, (w - pad_x * 2.0).max(20.0));
    let baseline_y = (h - 7.0).max(14.0);

    cr.move_to(pad_x, baseline_y + 1.0);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.55);
    let _ = cr.show_text(&shown);

    cr.move_to(pad_x, baseline_y);
    cr.set_source_rgba(0.97, 0.97, 0.97, 0.96);
    let _ = cr.show_text(&shown);

    // Active accent badge in top-right corner (checkmark at rest; circular refresh arrow on hover for Gradient)
    if is_active {
        let badge_r = 8.0;
        let cx = w - 13.0;
        let cy = 13.0;
        cr.arc(cx, cy + 1.0, badge_r + 1.0, 0.0, 2.0 * PI);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.32);
        let _ = cr.fill();

        cr.arc(cx, cy, badge_r, 0.0, 2.0 * PI);
        cr.set_source_rgba(accent.0, accent.1, accent.2, 1.0);
        let _ = cr.fill();

        cr.set_source_rgba(accent_fg.0, accent_fg.1, accent_fg.2, 1.0);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.set_line_join(cairo::LineJoin::Round);
        if show_regenerate_icon {
            cr.set_line_width(1.6);
            let r = 3.5;
            cr.new_sub_path();
            cr.arc(cx, cy, r, -PI * 0.25, PI * 1.25);
            let _ = cr.stroke();
            // Arrowhead at the top-right end of the arc
            let ax = cx + r * (-PI * 0.25).cos();
            let ay = cy + r * (-PI * 0.25).sin();
            cr.move_to(ax - 2.3, ay - 0.5);
            cr.line_to(ax + 0.3, ay + 0.3);
            cr.line_to(ax - 0.1, ay - 2.3);
            let _ = cr.stroke();
        } else {
            cr.set_line_width(1.8);
            cr.move_to(cx - 3.2, cy + 0.2);
            cr.line_to(cx - 1.0, cy + 2.5);
            cr.line_to(cx + 3.4, cy - 2.3);
            let _ = cr.stroke();
        }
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

fn scroll_event_horizontal_delta(ev: &gdk::EventScroll) -> Option<f64> {
    match ev.direction() {
        gdk::ScrollDirection::Up | gdk::ScrollDirection::Left => Some(-1.0),
        gdk::ScrollDirection::Down | gdk::ScrollDirection::Right => Some(1.0),
        gdk::ScrollDirection::Smooth => {
            let (dx, dy) = ev.delta();
            if dx.abs() > 1e-6 {
                Some(dx)
            } else if dy.abs() > 1e-6 {
                Some(dy)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn compute_horizontal_wheel_scroll(
    current: f64,
    upper: f64,
    page_size: f64,
    delta: f64,
) -> Option<f64> {
    let max_scroll = (upper - page_size).max(0.0);
    if max_scroll <= 0.5 || !delta.is_finite() {
        return None;
    }
    Some((current + delta * WHEEL_SCROLL_STEP_PX).clamp(0.0, max_scroll))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_wheel_scroll_maps_deltas_clamps_and_passes_through_without_overflow() {
        // No overflow: return None so the parent page scrolls normally.
        assert_eq!(
            compute_horizontal_wheel_scroll(0.0, 580.0, 640.0, 1.0),
            None
        );
        assert_eq!(
            compute_horizontal_wheel_scroll(0.0, 640.0, 640.0, 1.0),
            None
        );

        // Overflow present: vertical wheel down/up scrolls right/left and clamps cleanly.
        assert_eq!(
            compute_horizontal_wheel_scroll(0.0, 900.0, 600.0, 1.0),
            Some(WHEEL_SCROLL_STEP_PX)
        );
        assert_eq!(
            compute_horizontal_wheel_scroll(100.0, 900.0, 600.0, -1.0),
            Some(100.0 - WHEEL_SCROLL_STEP_PX)
        );
        assert_eq!(
            compute_horizontal_wheel_scroll(20.0, 900.0, 600.0, -1.0),
            Some(0.0)
        );
        assert_eq!(
            compute_horizontal_wheel_scroll(280.0, 900.0, 600.0, 1.0),
            Some(300.0)
        );
        assert_eq!(
            compute_horizontal_wheel_scroll(0.0, 900.0, 600.0, 0.5),
            Some(WHEEL_SCROLL_STEP_PX * 0.5)
        );
    }
}
