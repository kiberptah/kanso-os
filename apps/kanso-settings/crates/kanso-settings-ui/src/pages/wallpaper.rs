use crate::pages::{make_section, make_setting_row, UndoFooter};
use gtk::gdk_pixbuf::{Colorspace, InterpType, Pixbuf};
use gtk::glib;
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, FileChooserAction, FileChooserDialog, FileFilter, Image, Label,
    Orientation, ResponseType, Window,
};
use kanso_settings_core::acrylic::{apply_wallpaper, read_current_wallpaper};
use kanso_settings_core::paths::KansoPaths;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

struct DecodedImage {
    pixels: Vec<u8>,
    has_alpha: bool,
    bits_per_sample: i32,
    width: i32,
    height: i32,
    rowstride: i32,
}

impl DecodedImage {
    fn from_pixbuf(pb: &Pixbuf) -> Self {
        let bytes = pb.read_pixel_bytes();
        Self {
            pixels: bytes.to_vec(),
            has_alpha: pb.has_alpha(),
            bits_per_sample: pb.bits_per_sample(),
            width: pb.width(),
            height: pb.height(),
            rowstride: pb.rowstride(),
        }
    }

    fn into_pixbuf(self) -> Pixbuf {
        let bytes = glib::Bytes::from_owned(self.pixels);
        Pixbuf::from_bytes(
            &bytes,
            Colorspace::Rgb,
            self.has_alpha,
            self.bits_per_sample,
            self.width,
            self.height,
            self.rowstride,
        )
    }
}

fn decode_scaled_image(path: &Path, width: i32, height: i32) -> Option<DecodedImage> {
    let pb = Pixbuf::from_file_at_scale(path, width, height, true).ok()?;
    Some(DecodedImage::from_pixbuf(&pb))
}

fn apply_image_or_fallback(img: &Image, decoded: Option<DecodedImage>) {
    if let Some(data) = decoded {
        let pb = data.into_pixbuf();
        img.set_from_pixbuf(Some(&pb));
    } else {
        img.set_from_icon_name(
            Some("preferences-desktop-wallpaper-symbolic"),
            gtk::IconSize::Dialog,
        );
    }
}

fn load_scaled_image_async(
    img: &Image,
    path: &Path,
    width: i32,
    height: i32,
    gen_cell: &Rc<Cell<u64>>,
    expected_gen: u64,
) {
    let target = path.to_path_buf();
    let img_ui = img.clone();
    let gen_check = gen_cell.clone();
    let (tx, rx) = mpsc::channel::<Option<DecodedImage>>();
    thread::spawn(move || {
        let _ = tx.send(decode_scaled_image(&target, width, height));
    });
    glib::timeout_add_local(Duration::from_millis(16), move || match rx.try_recv() {
        Ok(decoded) => {
            if gen_check.get() == expected_gen {
                apply_image_or_fallback(&img_ui, decoded);
            }
            glib::ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
    });
}

#[derive(Clone)]
pub struct WallpaperSection {
    pub section: GtkBox,
    pub presets_row: GtkBox,
    pub custom_row: GtkBox,
    paths: KansoPaths,
    sync_fn: Rc<dyn Fn(&Path)>,
}

impl WallpaperSection {
    pub fn sync(&self, path: &Path) {
        (self.sync_fn)(path);
    }

    pub fn reload(&self) -> PathBuf {
        let latest = read_current_wallpaper(&self.paths);
        self.sync(&latest);
        latest
    }
}

pub fn build_wallpaper_section<F>(
    paths: KansoPaths,
    footer: UndoFooter,
    on_applied: F,
) -> WallpaperSection
where
    F: Fn(&Path) + 'static,
{
    let current_wp = read_current_wallpaper(&paths);
    let shown_wp = Rc::new(RefCell::new(current_wp.clone()));
    let preview_gen = Rc::new(Cell::new(0u64));

    let section = make_section(
        "Wallpaper",
        Some("Your desktop and lock screen use the same image."),
    );

    // ── Active Wallpaper Preview ────────────────────────────────────
    let preview_row = GtkBox::new(Orientation::Horizontal, 18);
    preview_row.set_valign(Align::Center);

    let preview_img = Image::new();
    preview_img.set_size_request(256, 144);
    preview_img
        .style_context()
        .add_class("kanso-wallpaper-preview");

    let meta_col = GtkBox::new(Orientation::Vertical, 6);
    meta_col.set_valign(Align::Center);
    meta_col.set_hexpand(true);

    let active_name = Label::new(Some(&wallpaper_display_name(&current_wp)));
    active_name.set_halign(Align::Start);
    active_name.set_xalign(0.0);
    active_name.set_line_wrap(true);
    active_name.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
    active_name.style_context().add_class("kanso-body-lg");
    active_name.style_context().add_class("kanso-setting-title");

    let active_path = Label::new(Some(&current_wp.display().to_string()));
    active_path.set_halign(Align::Start);
    active_path.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    active_path.style_context().add_class("kanso-caption");
    active_path.style_context().add_class("kanso-muted");
    active_path.set_tooltip_text(Some(&current_wp.to_string_lossy()));

    meta_col.pack_start(&active_name, false, false, 0);
    meta_col.pack_start(&active_path, false, false, 0);

    preview_row.pack_start(&preview_img, false, false, 0);
    preview_row.pack_start(&meta_col, true, true, 0);
    section.pack_start(&preview_row, false, false, 0);

    // ── Built-In Kanso Backdrops ────────────────────────────────────
    let dark_wp = paths.default_wallpaper(true);
    let light_wp = paths.default_wallpaper(false);
    let (dark_tile, dark_img) = build_wallpaper_tile("Kanso Dark");
    let (light_tile, light_img) = build_wallpaper_tile("Kanso Light");
    let mark_current = {
        let tiles = [
            (dark_tile.downgrade(), dark_wp.clone()),
            (light_tile.downgrade(), light_wp.clone()),
        ];
        move |path: &Path| {
            for (tile, target) in &tiles {
                if let Some(tile) = tile.upgrade() {
                    super::set_current(&tile, target == path);
                }
            }
        }
    };
    mark_current(&current_wp);

    let sync_fn: Rc<dyn Fn(&Path)> = {
        let shown_wp = shown_wp.clone();
        let preview_gen = preview_gen.clone();
        let preview_img = preview_img.clone();
        let active_name = active_name.clone();
        let active_path = active_path.clone();
        let mark_current = mark_current.clone();
        Rc::new(move |wp: &Path| {
            if *shown_wp.borrow() == wp {
                mark_current(wp);
                return;
            }
            *shown_wp.borrow_mut() = wp.to_path_buf();
            let next_gen = preview_gen.get().wrapping_add(1);
            preview_gen.set(next_gen);
            active_name.set_text(&wallpaper_display_name(wp));
            active_path.set_text(&wp.display().to_string());
            active_path.set_tooltip_text(Some(&wp.to_string_lossy()));
            mark_current(wp);
            load_scaled_image_async(&preview_img, wp, 256, 144, &preview_gen, next_gen);
        })
    };

    let on_applied: Rc<dyn Fn(&Path)> = Rc::new(on_applied);
    let update_selection: Rc<dyn Fn(&Path)> = {
        let paths = paths.clone();
        let sync_fn = sync_fn.clone();
        let footer = footer.clone();
        let on_applied = on_applied.clone();
        Rc::new(move |wp: &Path| match apply_wallpaper(&paths, wp, false) {
            Ok(_) => {
                sync_fn(wp);
                on_applied(wp);
                footer.set_status_ok(&format!(
                    "Applied wallpaper: {}.",
                    wallpaper_display_name(wp)
                ));
            }
            Err(err) => {
                footer.set_status_warn(&format!("Wallpaper error: {err}"));
            }
        })
    };

    let tiles_row = GtkBox::new(Orientation::Horizontal, 12);
    for (tile, file) in [
        (&dark_tile, dark_wp.clone()),
        (&light_tile, light_wp.clone()),
    ] {
        let apply = update_selection.clone();
        tile.connect_clicked(move |_| apply(&file));
    }

    tiles_row.pack_start(&dark_tile, false, false, 0);
    tiles_row.pack_start(&light_tile, false, false, 0);
    section.pack_start(&tiles_row, false, false, 0);

    // Decode all 3 initial thumbnails off-thread, deduplicating when current_wp is a built-in
    // backdrop so we never invoke the image loader twice for the same file.
    {
        let (tx, rx) = mpsc::channel::<(
            Option<DecodedImage>,
            Option<DecodedImage>,
            Option<DecodedImage>,
        )>();
        let cur_bg = current_wp.clone();
        let dark_bg = dark_wp.clone();
        let light_bg = light_wp.clone();
        thread::spawn(move || {
            let dark_pb = Pixbuf::from_file_at_scale(&dark_bg, 256, 144, true).ok();
            let light_pb = Pixbuf::from_file_at_scale(&light_bg, 256, 144, true).ok();

            let cur_decoded = if cur_bg == dark_bg {
                dark_pb.as_ref().map(DecodedImage::from_pixbuf)
            } else if cur_bg == light_bg {
                light_pb.as_ref().map(DecodedImage::from_pixbuf)
            } else {
                decode_scaled_image(&cur_bg, 256, 144)
            };

            let scale_tile = |pb: Option<Pixbuf>| -> Option<DecodedImage> {
                let pb = pb?;
                let scaled = pb
                    .scale_simple(196, 110, InterpType::Bilinear)
                    .unwrap_or(pb);
                Some(DecodedImage::from_pixbuf(&scaled))
            };
            let _ = tx.send((cur_decoded, scale_tile(dark_pb), scale_tile(light_pb)));
        });

        let preview_ui = preview_img.clone();
        let gen_check = preview_gen.clone();
        let dark_ui = dark_img.clone();
        let light_ui = light_img.clone();
        glib::timeout_add_local(Duration::from_millis(16), move || match rx.try_recv() {
            Ok((cur_dec, dark_dec, light_dec)) => {
                if gen_check.get() == 0 {
                    apply_image_or_fallback(&preview_ui, cur_dec);
                }
                apply_image_or_fallback(&dark_ui, dark_dec);
                apply_image_or_fallback(&light_ui, light_dec);
                glib::ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
        });
    }

    // ── Custom Image ────────────────────────────────────────────────
    // Uses a lightweight Button + on-click FileChooserDialog instead of GtkFileChooserButton
    // to avoid ~100 ms of eager GVfs/portal initialization on page creation.
    let (choose_row, choose_ctrl) =
        make_setting_row("Custom Image", "Supports PNG, JPEG, and WebP wallpapers.");

    let choose_btn = kanso_ui::button("Choose Image…", kanso_ui::Action::Secondary);
    choose_ctrl.pack_start(&choose_btn, false, false, 0);
    section.pack_start(&choose_row, false, false, 0);

    {
        let update_selection = update_selection.clone();
        choose_btn.connect_clicked(move |btn| {
            let parent_win = btn.toplevel().and_then(|w| w.downcast::<Window>().ok());
            let dialog = FileChooserDialog::with_buttons(
                Some("Select Wallpaper"),
                parent_win.as_ref(),
                FileChooserAction::Open,
                &[
                    ("Cancel", ResponseType::Cancel),
                    ("Open", ResponseType::Accept),
                ],
            );
            let img_filter = FileFilter::new();
            img_filter.set_name(Some("Images (PNG, JPEG, WebP)"));
            img_filter.add_pattern("*.png");
            img_filter.add_pattern("*.jpg");
            img_filter.add_pattern("*.jpeg");
            img_filter.add_pattern("*.webp");
            dialog.add_filter(img_filter);

            if dialog.run() == ResponseType::Accept {
                if let Some(file) = dialog.filename() {
                    update_selection(&file);
                }
            }
            dialog.close();
        });
    }

    WallpaperSection {
        section,
        presets_row: tiles_row,
        custom_row: choose_row,
        paths,
        sync_fn,
    }
}

fn build_wallpaper_tile(label: &str) -> (Button, Image) {
    let btn = kanso_ui::styled(Button::new(), "ku-choice kanso-wallpaper-tile");
    kanso_ui::focus::side_mark(&btn);
    if let Some(a) = btn.accessible() {
        a.set_name(label);
    }

    let vbox = GtkBox::new(Orientation::Vertical, 8);
    let img = Image::new();
    img.set_size_request(196, 110);
    let lbl = Label::new(Some(label));
    lbl.set_halign(Align::Center);
    lbl.style_context().add_class("kanso-body-medium");
    lbl.style_context().add_class("kanso-setting-title");

    vbox.pack_start(&img, false, false, 0);
    vbox.pack_start(&lbl, false, false, 0);
    btn.add(&vbox);

    (btn, img)
}

fn wallpaper_display_name(path: &Path) -> String {
    match path.file_name().and_then(|n| n.to_str()) {
        Some("kanso-dark.png") => "Kanso Dark".to_string(),
        Some("kanso-light.png") => "Kanso Light".to_string(),
        Some(other) => other.to_string(),
        None => "Custom Wallpaper".to_string(),
    }
}
