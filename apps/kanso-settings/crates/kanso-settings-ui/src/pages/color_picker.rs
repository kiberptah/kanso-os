use crate::pages::{
    bind_setting_label_highlight, bind_setting_label_highlights, disable_scroll_wheel,
    preserve_page_scroll_across_popover, set_current, NumericValueField,
};
use gdk::prelude::GdkContextExt;
use gtk::cairo::{Context, LinearGradient, RadialGradient};
use gtk::gdk::{Cursor, EventMask};
use gtk::gdk_pixbuf::{Colorspace, Pixbuf};
use gtk::glib;
use gtk::pango::EllipsizeMode;
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, DrawingArea, Entry, Grid, Label, MenuButton, Orientation,
    Popover, PopoverConstraint, PositionType, ReliefStyle, Separator, Stack, StackTransitionType,
    StateFlags, Switch,
};
use kanso_settings_core::acrylic::{read_current_wallpaper, HsvColor, RgbaColor, ThemeMode};
use kanso_settings_core::paths::KansoPaths;
use kanso_settings_core::wallpaper::wallpaper_display_name;
use kanso_settings_core::wallpaper_palette::{
    aspect_fill_pixel_at, extract_palette_from_rgb, sample_image_buffer, ExtractedSwatch,
    PaletteAlgorithm, DEFAULT_MAX_SAMPLES, DEFAULT_MAX_SWATCHES,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, SystemTime};

pub const ACCENT_CIRCLE_SIZE: i32 = 26;
const CANVAS_W: i32 = 272;
const CANVAS_H: i32 = 156;
const CANVAS_H_WITH_WALLPAPER: i32 = 136;
const WALLPAPER_PREVIEW_H: i32 = 94;
const WALLPAPER_DECODE_MAX_W: i32 = 272;
const WALLPAPER_DECODE_MAX_H: i32 = 180;
const SLIDER_PAD: f64 = 8.0;
const COLOR_CHANNEL_FIELD_WIDTH: i32 = 64;

type ColorCallback = Rc<dyn Fn(RgbaColor, bool)>;
type BoolCallback = Rc<dyn Fn(bool)>;

#[derive(Debug, Clone, Copy)]
struct PickerState {
    rgb: (u8, u8, u8),
    /// Hue in `0.0..=360.0` (kept unclamped at 360 while dragging so the right edge doesn't snap to 0).
    h: f64,
    /// Saturation `0.0..=1.0`.
    s: f64,
    /// Value / brightness `0.0..=1.0`.
    v: f64,
}

impl PickerState {
    fn from_rgba(color: RgbaColor) -> Self {
        let rgb = color.to_rgb_u8();
        let hsv = RgbaColor::from_rgb_u8(rgb.0, rgb.1, rgb.2).to_hsv();
        Self {
            rgb,
            h: hsv.h,
            s: hsv.s,
            v: hsv.v,
        }
    }

    fn set_rgb(&mut self, r: u8, g: u8, b: u8) {
        self.rgb = (r, g, b);
        let hsv = RgbaColor::from_rgb_u8(r, g, b).to_hsv();
        // Preserve current hue when moving to neutral gray/black/white so the hue slider doesn't jump
        if hsv.s > 1e-6 && hsv.v > 1e-6 {
            self.h = hsv.h;
        }
        self.s = hsv.s;
        self.v = hsv.v;
    }

    fn set_hsv(&mut self, h: f64, s: f64, v: f64) {
        self.h = h.clamp(0.0, 360.0);
        self.s = s.clamp(0.0, 1.0);
        self.v = v.clamp(0.0, 1.0);
        self.rgb = RgbaColor::from_hsv(self.h, self.s, self.v).to_rgb_u8();
    }

    fn rgba(self) -> RgbaColor {
        RgbaColor::from_rgb_u8(self.rgb.0, self.rgb.1, self.rgb.2)
    }

    fn hsv(self) -> HsvColor {
        HsvColor {
            h: self.h,
            s: self.s,
            v: self.v,
        }
    }

    fn hex(self) -> String {
        self.rgba().to_hex()
    }

    fn hex_upper(self) -> String {
        self.rgba().to_hex_upper()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SkipEntry {
    None,
    Hex,
    R,
    G,
    B,
    H,
    S,
    V,
}

#[derive(Clone, Copy)]
enum ChannelKind {
    Hue,
    R,
    G,
    B,
    S,
    V,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WallpaperFileKey {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
}

impl WallpaperFileKey {
    fn from_path(path: PathBuf) -> Self {
        let meta = fs::metadata(&path).ok();
        let modified = meta.as_ref().and_then(|m| m.modified().ok());
        let len = meta.as_ref().map_or(0, fs::Metadata::len);
        Self {
            path,
            modified,
            len,
        }
    }
}

struct DecodedWallpaperWorkerOutput {
    generation: u64,
    key: WallpaperFileKey,
    display_name: String,
    mode: ThemeMode,
    algorithm: PaletteAlgorithm,
    result: Result<DecodedWallpaperRaw, String>,
}

struct DecodedWallpaperRaw {
    bytes: Vec<u8>,
    has_alpha: bool,
    bits_per_sample: i32,
    width: i32,
    height: i32,
    rowstride: i32,
    channels: usize,
    samples: Vec<[u8; 3]>,
    initial_swatches: Vec<ExtractedSwatch>,
}

struct LoadedWallpaper {
    key: WallpaperFileKey,
    display_name: String,
    preview: Pixbuf,
    preview_bytes: Vec<u8>,
    preview_w: usize,
    preview_h: usize,
    preview_rowstride: usize,
    preview_channels: usize,
    samples: Vec<[u8; 3]>,
    palettes: HashMap<(PaletteAlgorithm, ThemeMode), Vec<ExtractedSwatch>>,
}

impl LoadedWallpaper {
    fn from_raw(
        key: WallpaperFileKey,
        display_name: String,
        mode: ThemeMode,
        algorithm: PaletteAlgorithm,
        raw: DecodedWallpaperRaw,
    ) -> Self {
        let data = glib::Bytes::from_owned(raw.bytes.clone());
        let preview = Pixbuf::from_bytes(
            &data,
            Colorspace::Rgb,
            raw.has_alpha,
            raw.bits_per_sample,
            raw.width,
            raw.height,
            raw.rowstride,
        );
        let mut palettes = HashMap::new();
        palettes.insert((algorithm, mode), raw.initial_swatches);
        Self {
            key,
            display_name,
            preview,
            preview_bytes: raw.bytes,
            preview_w: raw.width.max(0) as usize,
            preview_h: raw.height.max(0) as usize,
            preview_rowstride: raw.rowstride.max(0) as usize,
            preview_channels: raw.channels,
            samples: raw.samples,
            palettes,
        }
    }

    fn swatches_for(&mut self, algo: PaletteAlgorithm, mode: ThemeMode) -> Vec<ExtractedSwatch> {
        self.palettes
            .entry((algo, mode))
            .or_insert_with(|| {
                extract_palette_from_rgb(&self.samples, algo, mode, DEFAULT_MAX_SWATCHES)
            })
            .clone()
    }

    fn sample_preview_pixel(
        &self,
        view_w: f64,
        view_h: f64,
        vx: f64,
        vy: f64,
    ) -> Option<RgbaColor> {
        let (ix, iy) =
            aspect_fill_pixel_at(view_w, view_h, self.preview_w, self.preview_h, vx, vy)?;
        let offset = iy
            .checked_mul(self.preview_rowstride)?
            .checked_add(ix.checked_mul(self.preview_channels)?)?;
        if offset + 2 >= self.preview_bytes.len() {
            return None;
        }
        Some(RgbaColor::from_rgb_u8(
            self.preview_bytes[offset],
            self.preview_bytes[offset + 1],
            self.preview_bytes[offset + 2],
        ))
    }
}

/// Decodes an image file via `gdk-pixbuf` (headless-safe; no display server required)
/// and returns uniformly subsampled opaque 8-bit RGB triplets for palette extraction.
pub fn decode_wallpaper_samples(path: &Path) -> Result<Vec<[u8; 3]>, String> {
    if !path.is_file() {
        return Err(format!("Wallpaper file not found: {}", path.display()));
    }
    let pb = Pixbuf::from_file_at_scale(path, WALLPAPER_DECODE_MAX_W, WALLPAPER_DECODE_MAX_H, true)
        .map_err(|e| format!("Failed to decode {}: {e}", path.display()))?;
    let bytes = pb.read_pixel_bytes();
    let channels = pb.n_channels().max(0) as usize;
    let width = pb.width().max(0) as usize;
    let height = pb.height().max(0) as usize;
    let rowstride = pb.rowstride().max(0) as usize;
    let samples = sample_image_buffer(
        &bytes,
        width,
        height,
        rowstride,
        channels,
        DEFAULT_MAX_SAMPLES,
    );
    if samples.is_empty() {
        return Err(format!(
            "Image contains no readable pixels: {}",
            path.display()
        ));
    }
    Ok(samples)
}

fn decode_wallpaper_for_picker(
    path: &Path,
    mode: ThemeMode,
    algorithm: PaletteAlgorithm,
) -> Result<DecodedWallpaperRaw, String> {
    if !path.is_file() {
        return Err("No wallpaper image available".to_string());
    }
    let pb = Pixbuf::from_file_at_scale(path, WALLPAPER_DECODE_MAX_W, WALLPAPER_DECODE_MAX_H, true)
        .map_err(|_| "Could not read wallpaper image".to_string())?;
    let bytes = pb.read_pixel_bytes().to_vec();
    let has_alpha = pb.has_alpha();
    let bits_per_sample = pb.bits_per_sample();
    let width = pb.width();
    let height = pb.height();
    let rowstride = pb.rowstride();
    let channels = pb.n_channels().max(0) as usize;
    if width <= 0 || height <= 0 || channels < 3 || bits_per_sample != 8 {
        return Err("Unsupported wallpaper image format".to_string());
    }
    let samples = sample_image_buffer(
        &bytes,
        width as usize,
        height as usize,
        rowstride.max(0) as usize,
        channels,
        DEFAULT_MAX_SAMPLES,
    );
    if samples.is_empty() {
        return Err("Wallpaper image has no readable pixels".to_string());
    }
    let initial_swatches =
        extract_palette_from_rgb(&samples, algorithm, mode, DEFAULT_MAX_SWATCHES);
    Ok(DecodedWallpaperRaw {
        bytes,
        has_alpha,
        bits_per_sample,
        width,
        height,
        rowstride,
        channels,
        samples,
        initial_swatches,
    })
}

struct WallpaperPickerPart {
    paths: KansoPaths,
    source_seg: kanso_ui::Segmented,
    source_stack: Stack,
    algorithm: Cell<PaletteAlgorithm>,
    loaded: RefCell<Option<LoadedWallpaper>>,
    loading: Cell<bool>,
    error_msg: RefCell<Option<String>>,
    request_gen: Cell<u64>,
    swatches: RefCell<Vec<ExtractedSwatch>>,
    hovered_swatch: Cell<Option<usize>>,
    preview_cursor: Cell<Option<(f64, f64)>>,
    preview_hovered: Cell<bool>,
    preview_area: DrawingArea,
    algo_buttons: Vec<(Button, PaletteAlgorithm)>,
    algo_desc_lbl: Label,
    swatch_info_lbl: Label,
    swatch_buttons: Vec<Button>,
    swatch_areas: Vec<DrawingArea>,
    empty_lbl: Label,
}

struct PickerWidgets {
    popover: Popover,
    trigger_swatch: DrawingArea,
    shade_label: Label,
    preview_swatch: DrawingArea,
    sv_canvas: DrawingArea,
    hue_bar: DrawingArea,
    hex_entry: Entry,
    r_bar: DrawingArea,
    g_bar: DrawingArea,
    b_bar: DrawingArea,
    h_bar: DrawingArea,
    s_bar: DrawingArea,
    v_bar: DrawingArea,
    r_entry: Entry,
    g_entry: Entry,
    b_entry: Entry,
    h_entry: Entry,
    s_entry: Entry,
    v_entry: Entry,
    same_for_both_switch: Switch,
    scope_sub_lbl: Label,
    wallpaper: Option<Rc<WallpaperPickerPart>>,
}

/// Full custom color selector popover triggered by a circular swatch blob (paired with an inline
/// shade readout label) supporting 2D SV + Hue canvas, exact RGB (0–255), exact HSV (H 0–360°,
/// S 0–100%, V 0–100%), direct Hex (`#RGB` / `#RRGGBB`) codes, an optional Wallpaper palette
/// extractor (with multiple popular algorithms + direct preview pixel sampling), and a Light/Dark
/// sync toggle.
#[derive(Clone)]
pub struct ColorPickerButton {
    pub button: MenuButton,
    pub shade_label: Label,
    state: Rc<RefCell<PickerState>>,
    theme_mode: Rc<Cell<ThemeMode>>,
    same_for_both: Rc<Cell<bool>>,
    custom_active: Rc<Cell<bool>>,
    syncing: Rc<Cell<bool>>,
    widgets: Rc<PickerWidgets>,
    callback: Rc<RefCell<Option<ColorCallback>>>,
    same_for_both_cb: Rc<RefCell<Option<BoolCallback>>>,
}

impl ColorPickerButton {
    #[allow(dead_code)]
    pub fn new(
        initial: RgbaColor,
        mode: ThemeMode,
        same_for_both: bool,
        custom_active: bool,
    ) -> Self {
        Self::build(
            initial,
            mode,
            Some(same_for_both),
            custom_active,
            false,
            None,
            "Custom accent color (RGB, HSV, Hex)",
        )
    }

    /// Creates the Accent Color custom picker with an integrated Wallpaper color-extraction tab
    /// supporting multiple popular palette algorithms and direct wallpaper pixel sampling.
    pub fn new_accent_with_wallpaper(
        initial: RgbaColor,
        mode: ThemeMode,
        same_for_both: bool,
        custom_active: bool,
        paths: KansoPaths,
    ) -> Self {
        Self::build(
            initial,
            mode,
            Some(same_for_both),
            custom_active,
            false,
            Some(paths),
            "Custom accent color (RGB, HSV, Hex, or from Wallpaper)",
        )
    }

    /// Creates a standalone solid circular swatch picker (always renders the selected color circle
    /// rather than an accent rainbow wheel) with the same RGB/HSV/Hex + Light/Dark scope popover.
    pub fn new_swatch(
        initial: RgbaColor,
        mode: ThemeMode,
        same_for_both: bool,
        tooltip: &str,
    ) -> Self {
        Self::build(
            initial,
            mode,
            Some(same_for_both),
            true,
            true,
            None,
            tooltip,
        )
    }

    /// Tint belongs to the current material. Its alpha has its own slider.
    pub fn new_tint(initial: RgbaColor, mode: ThemeMode) -> Self {
        Self::build(initial, mode, None, true, true, None, "Acrylic tint color")
    }

    fn build(
        initial: RgbaColor,
        mode: ThemeMode,
        shared_scope: Option<bool>,
        custom_active: bool,
        solid_swatch: bool,
        wallpaper_paths: Option<KansoPaths>,
        tooltip: &str,
    ) -> Self {
        let same_for_both = shared_scope.unwrap_or(false);
        let state = Rc::new(RefCell::new(PickerState::from_rgba(initial)));
        let theme_mode = Rc::new(Cell::new(mode));
        let same_for_both_cell = Rc::new(Cell::new(same_for_both));
        let custom_active_cell = Rc::new(Cell::new(custom_active));
        let syncing = Rc::new(Cell::new(false));
        let callback: Rc<RefCell<Option<ColorCallback>>> = Rc::new(RefCell::new(None));
        let same_for_both_cb: Rc<RefCell<Option<BoolCallback>>> = Rc::new(RefCell::new(None));

        // ── Circular Custom Color Trigger (no rectangular button chrome) ────
        let button = kanso_ui::styled(MenuButton::new(), "kanso-accent-circle-btn");
        button.set_relief(ReliefStyle::None);
        button.set_valign(Align::Center);
        button.set_halign(Align::Center);
        button.set_size_request(ACCENT_CIRCLE_SIZE, ACCENT_CIRCLE_SIZE);
        if let Some(a) = button.accessible() {
            a.set_name(tooltip);
        }
        button.set_tooltip_text(Some(tooltip));
        disable_scroll_wheel(&button);

        let trigger_swatch = DrawingArea::new();
        trigger_swatch.set_size_request(ACCENT_CIRCLE_SIZE, ACCENT_CIRCLE_SIZE);
        trigger_swatch.set_valign(Align::Center);
        trigger_swatch.set_halign(Align::Center);
        {
            let state = state.clone();
            let theme_mode = theme_mode.clone();
            let custom_active_cell = custom_active_cell.clone();
            let btn_weak = button.downgrade();
            trigger_swatch.connect_draw(move |da, cr| {
                let a = da.allocation();
                let hovered = btn_weak.upgrade().is_some_and(|b| {
                    let flags = b.state_flags();
                    flags.contains(StateFlags::PRELIGHT)
                        || flags.contains(StateFlags::CHECKED)
                        || flags.contains(StateFlags::ACTIVE)
                });
                if solid_swatch {
                    draw_accent_circle(
                        cr,
                        a.width() as f64,
                        a.height() as f64,
                        state.borrow().rgba(),
                        theme_mode.get(),
                        false,
                        hovered,
                    );
                } else {
                    draw_custom_accent_circle(
                        cr,
                        a.width() as f64,
                        a.height() as f64,
                        state.borrow().rgba(),
                        theme_mode.get(),
                        custom_active_cell.get(),
                        hovered,
                    );
                }
                glib::Propagation::Proceed
            });
        }
        {
            let da = trigger_swatch.clone();
            button.connect_state_flags_changed(move |_, _| {
                da.queue_draw();
            });
        }
        button.add(&trigger_swatch);

        // ── Current Shade Label shown next to the custom color circle ───────
        let shade_label = Label::new(Some(&state.borrow().hex_upper()));
        shade_label
            .style_context()
            .add_class("kanso-caption-strong");
        shade_label.style_context().add_class("kanso-monospace");
        shade_label
            .style_context()
            .add_class("kanso-color-trigger-hex");
        shade_label.set_valign(Align::Center);
        shade_label.set_halign(Align::Start);
        shade_label.set_xalign(0.0);
        shade_label.set_width_chars(7);

        // ── Popover Container ───────────────────────────────────────────────
        let popover = Popover::new(Some(&button));
        popover.set_position(PositionType::Bottom);
        popover.set_constrain_to(PopoverConstraint::Window);
        popover.style_context().add_class("kanso-font-popover");
        popover.style_context().add_class("kanso-color-popover");

        let root = GtkBox::new(Orientation::Vertical, 10);
        root.set_margin_top(12);
        root.set_margin_bottom(12);
        root.set_margin_start(12);
        root.set_margin_end(12);
        root.set_width_request(CANVAS_W);

        // 1. 2D Saturation × Value Canvas
        let sv_h = if wallpaper_paths.is_some() {
            CANVAS_H_WITH_WALLPAPER
        } else {
            CANVAS_H
        };
        let sv_canvas = DrawingArea::new();
        sv_canvas.set_size_request(CANVAS_W, sv_h);
        sv_canvas.add_events(
            EventMask::BUTTON_PRESS_MASK
                | EventMask::BUTTON_RELEASE_MASK
                | EventMask::POINTER_MOTION_MASK
                | EventMask::BUTTON1_MOTION_MASK,
        );
        disable_scroll_wheel(&sv_canvas);
        {
            let state = state.clone();
            sv_canvas.connect_draw(move |da, cr| {
                let a = da.allocation();
                draw_sv_canvas(cr, a.width() as f64, a.height() as f64, *state.borrow());
                glib::Propagation::Proceed
            });
        }

        // 2. Full-Spectrum Hue Slider Bar
        let hue_bar = make_channel_bar(CANVAS_W, 18, state.clone(), ChannelKind::Hue);

        // 3. Preview Swatch + Hex Input Row
        let hex_row = GtkBox::new(Orientation::Horizontal, 8);
        let preview_swatch = DrawingArea::new();
        preview_swatch.set_size_request(38, 28);
        preview_swatch.set_valign(Align::Center);
        {
            let state = state.clone();
            preview_swatch.connect_draw(move |da, cr| {
                let a = da.allocation();
                draw_swatch(
                    cr,
                    a.width() as f64,
                    a.height() as f64,
                    7.0,
                    state.borrow().rgba(),
                );
                glib::Propagation::Proceed
            });
        }

        let hex_lbl = Label::new(Some("Hex"));
        hex_lbl.style_context().add_class("kanso-caption");
        hex_lbl.style_context().add_class("kanso-muted");
        hex_lbl.set_valign(Align::Center);

        let hex_entry = kanso_ui::entry();
        hex_entry.set_text(&state.borrow().hex());
        hex_entry.set_max_length(9);
        hex_entry.set_placeholder_text(Some("#rrggbb"));
        if let Some(a) = hex_entry.accessible() {
            a.set_name("Hex color");
        }
        hex_entry.style_context().add_class("kanso-monospace");
        hex_entry.set_hexpand(true);

        hex_row.pack_start(&preview_swatch, false, false, 0);
        hex_row.pack_start(&hex_lbl, false, false, 0);
        hex_row.pack_start(&hex_entry, true, true, 0);
        bind_setting_label_highlight(&hex_lbl, &hex_entry);

        // 4. RGB / HSV Mode Switcher
        let mode_seg = kanso_ui::segmented(&["RGB", "HSV"], 0).compact();
        mode_seg.widget().set_hexpand(true);

        // 5. RGB & HSV Channel Sliders + Numeric Inputs Stack
        let stack = Stack::new();
        stack.set_transition_type(StackTransitionType::None);
        stack.set_homogeneous(true);

        let rgb_page = GtkBox::new(Orientation::Vertical, 6);
        let (r_row, r_bar, r_entry) = make_channel_row("R", "", state.clone(), ChannelKind::R);
        let (g_row, g_bar, g_entry) = make_channel_row("G", "", state.clone(), ChannelKind::G);
        let (b_row, b_bar, b_entry) = make_channel_row("B", "", state.clone(), ChannelKind::B);
        rgb_page.pack_start(&r_row, false, false, 0);
        rgb_page.pack_start(&g_row, false, false, 0);
        rgb_page.pack_start(&b_row, false, false, 0);

        let hsv_page = GtkBox::new(Orientation::Vertical, 6);
        let (h_row, h_bar, h_entry) = make_channel_row("H", "°", state.clone(), ChannelKind::Hue);
        let (s_row, s_bar, s_entry) = make_channel_row("S", "%", state.clone(), ChannelKind::S);
        let (v_row, v_bar, v_entry) = make_channel_row("V", "%", state.clone(), ChannelKind::V);
        hsv_page.pack_start(&h_row, false, false, 0);
        hsv_page.pack_start(&s_row, false, false, 0);
        hsv_page.pack_start(&v_row, false, false, 0);

        stack.add_named(&rgb_page, "rgb");
        stack.add_named(&hsv_page, "hsv");
        stack.set_visible_child_name("rgb");

        {
            let stack = stack.clone();
            mode_seg.connect_changed(move |index| {
                stack.set_visible_child_name(if index == 1 { "hsv" } else { "rgb" });
            });
        }

        // Assemble main popover body: with optional `Custom | Wallpaper` switcher for Accent picker.
        let wallpaper_part = if let Some(paths) = wallpaper_paths {
            let source_seg = kanso_ui::segmented(&["Custom", "Wallpaper"], 0).compact();
            source_seg.widget().set_hexpand(true);
            root.pack_start(source_seg.widget(), false, false, 0);

            let source_stack = Stack::new();
            source_stack.set_transition_type(StackTransitionType::None);
            source_stack.set_homogeneous(false);

            let custom_page = GtkBox::new(Orientation::Vertical, 10);
            custom_page.pack_start(&sv_canvas, false, false, 0);
            custom_page.pack_start(&hue_bar, false, false, 0);
            custom_page.pack_start(mode_seg.widget(), false, false, 0);
            custom_page.pack_start(&stack, false, false, 0);

            let (wallpaper_page, wp_part) = build_wallpaper_picker_page(
                paths,
                source_seg,
                source_stack.clone(),
                state.clone(),
                theme_mode.clone(),
            );

            source_stack.add_named(&custom_page, "custom");
            source_stack.add_named(&wallpaper_page, "wallpaper");
            source_stack.set_visible_child_name("custom");

            root.pack_start(&source_stack, false, false, 0);
            root.pack_start(&hex_row, false, false, 0);
            Some(wp_part)
        } else {
            root.pack_start(&sv_canvas, false, false, 0);
            root.pack_start(&hue_bar, false, false, 0);
            root.pack_start(&hex_row, false, false, 0);
            root.pack_start(mode_seg.widget(), false, false, 0);
            root.pack_start(&stack, false, false, 0);
            None
        };

        // 6. Theme Scope Toggle ("Use for both Light & Dark")
        let scope_sep = Separator::new(Orientation::Horizontal);
        scope_sep.style_context().add_class("kanso-card-sep");

        let scope_row = GtkBox::new(Orientation::Horizontal, 10);
        let scope_text = GtkBox::new(Orientation::Vertical, 1);
        scope_text.set_hexpand(true);
        scope_text.set_valign(Align::Center);

        let scope_title = Label::new(Some("Use for both Light & Dark"));
        scope_title.set_halign(Align::Start);
        scope_title.set_xalign(0.0);
        scope_title
            .style_context()
            .add_class("kanso-caption-strong");
        scope_title
            .style_context()
            .add_class("kanso-color-scope-title");

        let scope_sub_lbl = Label::new(Some(scope_subtitle(mode, same_for_both)));
        scope_sub_lbl.set_halign(Align::Start);
        scope_sub_lbl.set_xalign(0.0);
        scope_sub_lbl.style_context().add_class("kanso-body");
        scope_sub_lbl
            .style_context()
            .add_class("kanso-color-scope-sub");

        scope_text.pack_start(&scope_title, false, false, 0);
        scope_text.pack_start(&scope_sub_lbl, false, false, 0);

        let same_for_both_switch = kanso_ui::settings::toggle(same_for_both);
        same_for_both_switch.set_valign(Align::Center);
        disable_scroll_wheel(&same_for_both_switch);
        bind_setting_label_highlight(&scope_title, &same_for_both_switch);

        scope_row.pack_start(&scope_text, true, true, 0);
        scope_row.pack_end(&same_for_both_switch, false, false, 0);
        if shared_scope.is_some() {
            root.pack_start(&scope_sep, false, false, 0);
            root.pack_start(&scope_row, false, false, 0);
        }

        root.show_all();
        popover.add(&root);
        button.set_popover(Some(&popover));
        preserve_page_scroll_across_popover(&button, &popover);

        let widgets = Rc::new(PickerWidgets {
            popover,
            trigger_swatch,
            shade_label: shade_label.clone(),
            preview_swatch,
            sv_canvas,
            hue_bar,
            hex_entry,
            r_bar,
            g_bar,
            b_bar,
            h_bar,
            s_bar,
            v_bar,
            r_entry,
            g_entry,
            b_entry,
            h_entry,
            s_entry,
            v_entry,
            same_for_both_switch,
            scope_sub_lbl,
            wallpaper: wallpaper_part,
        });

        let picker = Self {
            button,
            shade_label,
            state,
            theme_mode,
            same_for_both: same_for_both_cell,
            custom_active: custom_active_cell,
            syncing,
            widgets,
            callback,
            same_for_both_cb,
        };
        picker.sync_ui(SkipEntry::None);
        picker.wire_interactions();
        picker
    }

    pub fn set_state_quiet(
        &self,
        color: RgbaColor,
        mode: ThemeMode,
        same_for_both: bool,
        custom_active: bool,
    ) {
        let mode_changed = self.theme_mode.get() != mode;
        let (r, g, b) = color.to_rgb_u8();
        self.state.borrow_mut().set_rgb(r, g, b);
        self.theme_mode.set(mode);
        self.same_for_both.set(same_for_both);
        self.custom_active.set(custom_active);
        if let Some(wp) = &self.widgets.wallpaper {
            wp.preview_cursor.set(None);
            if mode_changed {
                self.recompute_wallpaper_swatches_from_cache(wp);
            }
        }
        self.sync_ui(SkipEntry::None);
    }

    pub fn set_custom_active_quiet(&self, custom_active: bool) {
        self.custom_active.set(custom_active);
        self.widgets.trigger_swatch.queue_draw();
    }

    /// Clears the cached wallpaper decode so the next open (or active Wallpaper tab)
    /// re-samples the newly applied desktop wallpaper.
    pub fn invalidate_wallpaper(&self) {
        let Some(wp) = &self.widgets.wallpaper else {
            return;
        };
        wp.loaded.borrow_mut().take();
        wp.preview_cursor.set(None);
        if self.widgets.popover.is_visible()
            && wp.source_stack.visible_child_name().as_deref() == Some("wallpaper")
        {
            self.ensure_wallpaper_loaded(wp);
        }
    }

    pub fn connect_changed<F>(&self, on_change: F)
    where
        F: Fn(RgbaColor, bool) + 'static,
    {
        *self.callback.borrow_mut() = Some(Rc::new(on_change));
    }

    pub fn connect_same_for_both_changed<F>(&self, on_toggle: F)
    where
        F: Fn(bool) + 'static,
    {
        *self.same_for_both_cb.borrow_mut() = Some(Rc::new(on_toggle));
    }

    fn emit_change(&self, commit: bool) {
        let color = self.state.borrow().rgba();
        let cb = self.callback.borrow().clone();
        if let Some(f) = cb {
            f(color, commit);
        }
    }

    fn sync_ui(&self, skip: SkipEntry) {
        self.syncing.set(true);
        let st = *self.state.borrow();
        let hex = st.hex();
        let hex_upper = st.hex_upper();
        let (r, g, b) = st.rgb;
        let h_deg = st.h.round().clamp(0.0, 360.0) as i32;
        let s_pct = (st.s * 100.0).round().clamp(0.0, 100.0) as i32;
        let v_pct = (st.v * 100.0).round().clamp(0.0, 100.0) as i32;

        let w = &self.widgets;
        w.shade_label.set_text(&hex_upper);
        w.trigger_swatch.queue_draw();
        w.preview_swatch.queue_draw();
        w.sv_canvas.queue_draw();
        w.hue_bar.queue_draw();
        w.r_bar.queue_draw();
        w.g_bar.queue_draw();
        w.b_bar.queue_draw();
        w.h_bar.queue_draw();
        w.s_bar.queue_draw();
        w.v_bar.queue_draw();

        if let Some(wp) = &w.wallpaper {
            wp.preview_area.queue_draw();
            for da in &wp.swatch_areas {
                da.queue_draw();
            }
            self.refresh_swatch_info_label(wp);
        }

        let mode = self.theme_mode.get();
        let same = self.same_for_both.get();
        if w.same_for_both_switch.is_active() != same {
            w.same_for_both_switch.set_active(same);
        }
        w.scope_sub_lbl.set_text(scope_subtitle(mode, same));

        if skip != SkipEntry::Hex {
            w.hex_entry.set_text(&hex);
            w.hex_entry
                .style_context()
                .remove_class("kanso-hex-invalid");
        }
        if skip != SkipEntry::R {
            w.r_entry.set_text(&r.to_string());
        }
        if skip != SkipEntry::G {
            w.g_entry.set_text(&g.to_string());
        }
        if skip != SkipEntry::B {
            w.b_entry.set_text(&b.to_string());
        }
        if skip != SkipEntry::H {
            w.h_entry.set_text(&h_deg.to_string());
        }
        if skip != SkipEntry::S {
            w.s_entry.set_text(&s_pct.to_string());
        }
        if skip != SkipEntry::V {
            w.v_entry.set_text(&v_pct.to_string());
        }

        self.syncing.set(false);
    }

    fn refresh_swatch_info_label(&self, wp: &WallpaperPickerPart) {
        let swatches = wp.swatches.borrow();
        if let Some(idx) = wp.hovered_swatch.get() {
            if let Some(sw) = swatches.get(idx) {
                wp.swatch_info_lbl
                    .set_text(&format!("{} · {}", sw.label, sw.color.to_hex_upper()));
                return;
            }
        }
        let cur_rgb = self.state.borrow().rgb;
        if let Some(matched) = swatches.iter().find(|sw| sw.color.to_rgb_u8() == cur_rgb) {
            wp.swatch_info_lbl.set_text(&format!(
                "{} · {}",
                matched.label,
                matched.color.to_hex_upper()
            ));
        } else if wp.loading.get() {
            wp.swatch_info_lbl.set_text("Extracting…");
        } else if swatches.is_empty() {
            wp.swatch_info_lbl.set_text("");
        } else {
            wp.swatch_info_lbl.set_text("Click a swatch");
        }
    }

    fn sync_wallpaper_swatches_ui(&self, wp: &WallpaperPickerPart) {
        let swatches = wp.swatches.borrow();
        let has_swatches = !swatches.is_empty();
        for (i, btn) in wp.swatch_buttons.iter().enumerate() {
            if let Some(sw) = swatches.get(i) {
                let hex = sw.color.to_hex_upper();
                let tip = format!("{}\n{}", sw.label, hex);
                btn.set_tooltip_text(Some(&tip));
                if let Some(a) = btn.accessible() {
                    a.set_name(&format!("{} ({})", sw.label, hex));
                }
                btn.set_visible(true);
                wp.swatch_areas[i].queue_draw();
            } else {
                btn.set_visible(false);
            }
        }
        if has_swatches {
            wp.empty_lbl.set_visible(false);
        } else if wp.loading.get() {
            wp.empty_lbl.set_text("Analyzing current wallpaper…");
            wp.empty_lbl.set_visible(true);
        } else {
            let msg = wp
                .error_msg
                .borrow()
                .clone()
                .unwrap_or_else(|| "No wallpaper colors available".to_string());
            wp.empty_lbl.set_text(&msg);
            wp.empty_lbl.set_visible(true);
        }
        drop(swatches);
        self.refresh_swatch_info_label(wp);
    }

    fn recompute_wallpaper_swatches_from_cache(&self, wp: &WallpaperPickerPart) {
        let algo = wp.algorithm.get();
        let mode = self.theme_mode.get();
        let maybe_swatches = wp
            .loaded
            .borrow_mut()
            .as_mut()
            .map(|loaded| loaded.swatches_for(algo, mode));
        if let Some(swatches) = maybe_swatches {
            *wp.swatches.borrow_mut() = swatches;
            self.sync_wallpaper_swatches_ui(wp);
        }
    }

    fn ensure_wallpaper_loaded(&self, wp: &Rc<WallpaperPickerPart>) {
        let current_path = read_current_wallpaper(&wp.paths);
        let key = WallpaperFileKey::from_path(current_path.clone());
        let mode = self.theme_mode.get();
        let algo = wp.algorithm.get();

        // Fast path: already loaded the exact same file on disk.
        let cache_hit = wp.loaded.borrow().as_ref().is_some_and(|l| l.key == key);
        if cache_hit {
            wp.loading.set(false);
            *wp.error_msg.borrow_mut() = None;
            self.recompute_wallpaper_swatches_from_cache(wp);
            wp.preview_area.queue_draw();
            return;
        }

        let next_gen = wp.request_gen.get().wrapping_add(1);
        wp.request_gen.set(next_gen);
        wp.loading.set(true);
        *wp.error_msg.borrow_mut() = None;
        wp.preview_cursor.set(None);
        wp.swatches.borrow_mut().clear();
        self.sync_wallpaper_swatches_ui(wp);
        wp.preview_area.queue_draw();

        let display_name = wallpaper_display_name(&current_path);
        let (tx, rx) = mpsc::channel::<DecodedWallpaperWorkerOutput>();
        let path_worker = current_path.clone();
        let key_worker = key.clone();
        thread::spawn(move || {
            let result = decode_wallpaper_for_picker(&path_worker, mode, algo);
            let _ = tx.send(DecodedWallpaperWorkerOutput {
                generation: next_gen,
                key: key_worker,
                display_name,
                mode,
                algorithm: algo,
                result,
            });
        });

        let picker = self.clone();
        let wp_ref = wp.clone();
        glib::timeout_add_local(Duration::from_millis(12), move || match rx.try_recv() {
            Ok(msg) => {
                if wp_ref.request_gen.get() != msg.generation {
                    return glib::ControlFlow::Break;
                }
                wp_ref.loading.set(false);
                match msg.result {
                    Ok(raw) => {
                        let mut loaded = LoadedWallpaper::from_raw(
                            msg.key,
                            msg.display_name,
                            msg.mode,
                            msg.algorithm,
                            raw,
                        );
                        let active_algo = wp_ref.algorithm.get();
                        let active_mode = picker.theme_mode.get();
                        let swatches = loaded.swatches_for(active_algo, active_mode);
                        *wp_ref.loaded.borrow_mut() = Some(loaded);
                        *wp_ref.error_msg.borrow_mut() = None;
                        *wp_ref.swatches.borrow_mut() = swatches;
                    }
                    Err(err) => {
                        *wp_ref.loaded.borrow_mut() = None;
                        *wp_ref.error_msg.borrow_mut() = Some(err);
                        wp_ref.swatches.borrow_mut().clear();
                    }
                }
                picker.sync_wallpaper_swatches_ui(&wp_ref);
                wp_ref.preview_area.queue_draw();
                glib::ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => {
                if wp_ref.request_gen.get() == next_gen {
                    wp_ref.loading.set(false);
                    picker.sync_wallpaper_swatches_ui(&wp_ref);
                    wp_ref.preview_area.queue_draw();
                }
                glib::ControlFlow::Break
            }
        });
    }

    fn wire_interactions(&self) {
        // 1. 2D Saturation × Value Canvas press / drag / release
        {
            let picker = self.clone();
            let dragging = Rc::new(Cell::new(false));
            let update_sv = Rc::new(move |da: &DrawingArea, x: f64, y: f64, commit: bool| {
                let a = da.allocation();
                let w = (a.width() as f64).max(1.0);
                let h = (a.height() as f64).max(1.0);
                let sat = (x / w).clamp(0.0, 1.0);
                let val = (1.0 - y / h).clamp(0.0, 1.0);
                {
                    let mut st = picker.state.borrow_mut();
                    let cur_h = st.h;
                    st.set_hsv(cur_h, sat, val);
                }
                if let Some(wp) = &picker.widgets.wallpaper {
                    wp.preview_cursor.set(None);
                }
                picker.sync_ui(SkipEntry::None);
                picker.emit_change(commit);
            });

            {
                let dragging = dragging.clone();
                let update_sv = update_sv.clone();
                self.widgets
                    .sv_canvas
                    .connect_button_press_event(move |da, ev| {
                        if ev.button() == 1 {
                            dragging.set(true);
                            let (x, y) = ev.position();
                            update_sv(da, x, y, false);
                            return glib::Propagation::Stop;
                        }
                        glib::Propagation::Proceed
                    });
            }
            {
                let dragging = dragging.clone();
                let update_sv = update_sv.clone();
                self.widgets
                    .sv_canvas
                    .connect_motion_notify_event(move |da, ev| {
                        if dragging.get() {
                            let (x, y) = ev.position();
                            update_sv(da, x, y, false);
                            return glib::Propagation::Stop;
                        }
                        glib::Propagation::Proceed
                    });
            }
            {
                let dragging = dragging.clone();
                let update_sv = update_sv.clone();
                self.widgets
                    .sv_canvas
                    .connect_button_release_event(move |da, ev| {
                        if ev.button() == 1 && dragging.get() {
                            dragging.set(false);
                            let (x, y) = ev.position();
                            update_sv(da, x, y, true);
                            return glib::Propagation::Stop;
                        }
                        glib::Propagation::Proceed
                    });
            }
        }

        // 2. Hue bar + RGB/HSV gradient slider bars
        self.wire_bar(&self.widgets.hue_bar, ChannelKind::Hue);
        self.wire_bar(&self.widgets.r_bar, ChannelKind::R);
        self.wire_bar(&self.widgets.g_bar, ChannelKind::G);
        self.wire_bar(&self.widgets.b_bar, ChannelKind::B);
        self.wire_bar(&self.widgets.h_bar, ChannelKind::Hue);
        self.wire_bar(&self.widgets.s_bar, ChannelKind::S);
        self.wire_bar(&self.widgets.v_bar, ChannelKind::V);

        // 3. Hex Entry (live 6-digit parsing + 3/6/8-digit commit on Enter/focus-out)
        {
            let picker = self.clone();
            self.widgets.hex_entry.connect_changed(move |entry| {
                if picker.syncing.get() {
                    return;
                }
                let raw = entry.text();
                let trimmed = raw.trim();
                let stripped = trimmed.strip_prefix('#').unwrap_or(trimmed);
                if stripped.len() == 6 {
                    if let Some(col) = RgbaColor::from_hex_str(trimmed) {
                        let (r, g, b) = col.to_rgb_u8();
                        picker.state.borrow_mut().set_rgb(r, g, b);
                        if let Some(wp) = &picker.widgets.wallpaper {
                            wp.preview_cursor.set(None);
                        }
                        entry.style_context().remove_class("kanso-hex-invalid");
                        picker.sync_ui(SkipEntry::Hex);
                        picker.emit_change(false);
                        return;
                    }
                }
                if stripped.len() == 3 && RgbaColor::from_hex_str(trimmed).is_some() {
                    entry.style_context().remove_class("kanso-hex-invalid");
                } else {
                    entry.style_context().add_class("kanso-hex-invalid");
                }
            });
        }
        {
            let picker = self.clone();
            self.commit_edited_entry(&self.widgets.hex_entry, move |entry| {
                let raw = entry.text();
                if let Some(col) = RgbaColor::from_hex_str(&raw) {
                    let (r, g, b) = col.to_rgb_u8();
                    picker.state.borrow_mut().set_rgb(r, g, b);
                    if let Some(wp) = &picker.widgets.wallpaper {
                        wp.preview_cursor.set(None);
                    }
                    picker.sync_ui(SkipEntry::None);
                    picker.emit_change(true);
                } else {
                    picker.sync_ui(SkipEntry::None);
                }
            });
        }

        // 4. Numeric RGB & HSV entries
        self.wire_channel_entry(&self.widgets.r_entry, ChannelKind::R, SkipEntry::R, 255);
        self.wire_channel_entry(&self.widgets.g_entry, ChannelKind::G, SkipEntry::G, 255);
        self.wire_channel_entry(&self.widgets.b_entry, ChannelKind::B, SkipEntry::B, 255);
        self.wire_channel_entry(&self.widgets.h_entry, ChannelKind::Hue, SkipEntry::H, 360);
        self.wire_channel_entry(&self.widgets.s_entry, ChannelKind::S, SkipEntry::S, 100);
        self.wire_channel_entry(&self.widgets.v_entry, ChannelKind::V, SkipEntry::V, 100);

        // 5. "Use for both Light & Dark" toggle inside popover
        {
            let picker = self.clone();
            self.widgets
                .same_for_both_switch
                .connect_active_notify(move |sw| {
                    if picker.syncing.get() {
                        return;
                    }
                    let same = sw.is_active();
                    picker.same_for_both.set(same);
                    picker
                        .widgets
                        .scope_sub_lbl
                        .set_text(scope_subtitle(picker.theme_mode.get(), same));
                    let cb = picker.same_for_both_cb.borrow().clone();
                    if let Some(f) = cb {
                        f(same);
                    }
                });
        }

        // 6. Optional Wallpaper Color Extractor tab interactions
        if let Some(wp) = self.widgets.wallpaper.clone() {
            self.wire_wallpaper_interactions(wp);
        }
    }

    fn wire_wallpaper_interactions(&self, wp: Rc<WallpaperPickerPart>) {
        // Switch between Custom and Wallpaper views.
        {
            let picker = self.clone();
            let wp_ref = wp.clone();
            wp.source_seg.connect_changed(move |index| {
                if index == 1 {
                    wp_ref.source_stack.set_visible_child_name("wallpaper");
                    picker.ensure_wallpaper_loaded(&wp_ref);
                } else {
                    wp_ref.source_stack.set_visible_child_name("custom");
                }
            });
        }

        // Refresh wallpaper snapshot when the popover opens while on the Wallpaper tab.
        {
            let picker = self.clone();
            let wp_ref = wp.clone();
            self.widgets.popover.connect_show(move |_| {
                if wp_ref.source_stack.visible_child_name().as_deref() == Some("wallpaper") {
                    picker.ensure_wallpaper_loaded(&wp_ref);
                }
            });
        }

        // Algorithm selector buttons (1-click instant comparison without mutating active accent).
        for (btn, algo) in &wp.algo_buttons {
            let picker = self.clone();
            let wp_ref = wp.clone();
            let algo = *algo;
            btn.connect_clicked(move |_| {
                if wp_ref.algorithm.get() == algo {
                    return;
                }
                wp_ref.algorithm.set(algo);
                for (peer, peer_algo) in &wp_ref.algo_buttons {
                    set_current(peer, *peer_algo == algo);
                }
                wp_ref.algo_desc_lbl.set_text(algo.summary());
                wp_ref.algo_desc_lbl.set_tooltip_text(Some(algo.tooltip()));
                picker.recompute_wallpaper_swatches_from_cache(&wp_ref);
            });
        }

        // Extracted swatch buttons (click applies color live & commits undo snapshot).
        for (idx, btn) in wp.swatch_buttons.iter().enumerate() {
            {
                let picker = self.clone();
                let wp_ref = wp.clone();
                btn.connect_clicked(move |_| {
                    let chosen = wp_ref.swatches.borrow().get(idx).map(|s| s.color);
                    let Some(color) = chosen else {
                        return;
                    };
                    let (r, g, b) = color.to_rgb_u8();
                    picker.state.borrow_mut().set_rgb(r, g, b);
                    wp_ref.preview_cursor.set(None);
                    picker.sync_ui(SkipEntry::None);
                    picker.emit_change(true);
                });
            }
            {
                let picker = self.clone();
                let wp_ref = wp.clone();
                btn.connect_state_flags_changed(move |b, _| {
                    let hovered = b.state_flags().contains(StateFlags::PRELIGHT);
                    if hovered {
                        wp_ref.hovered_swatch.set(Some(idx));
                    } else if wp_ref.hovered_swatch.get() == Some(idx) {
                        wp_ref.hovered_swatch.set(None);
                    }
                    wp_ref.swatch_areas[idx].queue_draw();
                    picker.refresh_swatch_info_label(&wp_ref);
                });
            }
        }

        // Direct pixel eyedropper on the Wallpaper preview banner (press / drag / release).
        {
            let picker = self.clone();
            let wp_ref = wp.clone();
            let dragging = Rc::new(Cell::new(false));
            let sample_at = Rc::new(move |da: &DrawingArea, x: f64, y: f64, commit: bool| {
                let a = da.allocation();
                let w = (a.width() as f64).max(1.0);
                let h = (a.height() as f64).max(1.0);
                let cx = x.clamp(0.0, w);
                let cy = y.clamp(0.0, h);
                let sampled = wp_ref
                    .loaded
                    .borrow()
                    .as_ref()
                    .and_then(|loaded| loaded.sample_preview_pixel(w, h, cx, cy));
                let Some(color) = sampled else {
                    return;
                };
                let (r, g, b) = color.to_rgb_u8();
                picker.state.borrow_mut().set_rgb(r, g, b);
                wp_ref.preview_cursor.set(Some((cx / w, cy / h)));
                picker.sync_ui(SkipEntry::None);
                picker.emit_change(commit);
            });

            {
                let wp_enter = wp.clone();
                wp.preview_area.connect_enter_notify_event(move |da, ev| {
                    wp_enter.preview_hovered.set(true);
                    if wp_enter.loaded.borrow().is_some() {
                        if let Some(win) = ev.window() {
                            let cur = Cursor::from_name(&win.display(), "crosshair");
                            win.set_cursor(cur.as_ref());
                        }
                    }
                    da.queue_draw();
                    glib::Propagation::Proceed
                });
            }
            {
                let wp_leave = wp.clone();
                wp.preview_area.connect_leave_notify_event(move |da, ev| {
                    wp_leave.preview_hovered.set(false);
                    if let Some(win) = ev.window() {
                        win.set_cursor(None);
                    }
                    da.queue_draw();
                    glib::Propagation::Proceed
                });
            }
            {
                let dragging = dragging.clone();
                let sample_at = sample_at.clone();
                wp.preview_area.connect_button_press_event(move |da, ev| {
                    if ev.button() == 1 {
                        dragging.set(true);
                        let (x, y) = ev.position();
                        sample_at(da, x, y, false);
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                });
            }
            {
                let dragging = dragging.clone();
                let sample_at = sample_at.clone();
                wp.preview_area.connect_motion_notify_event(move |da, ev| {
                    if dragging.get() {
                        let (x, y) = ev.position();
                        sample_at(da, x, y, false);
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                });
            }
            {
                let dragging = dragging.clone();
                let sample_at = sample_at.clone();
                wp.preview_area.connect_button_release_event(move |da, ev| {
                    if ev.button() == 1 && dragging.get() {
                        dragging.set(false);
                        let (x, y) = ev.position();
                        sample_at(da, x, y, true);
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                });
            }
        }
    }

    fn wire_bar(&self, bar: &DrawingArea, kind: ChannelKind) {
        let picker = self.clone();
        let dragging = Rc::new(Cell::new(false));
        let apply_t = Rc::new(move |da: &DrawingArea, x: f64, commit: bool| {
            let w = (da.allocation().width() as f64).max(1.0);
            let span = (w - 2.0 * SLIDER_PAD).max(1.0);
            let t = ((x - SLIDER_PAD) / span).clamp(0.0, 1.0);
            {
                let mut st = picker.state.borrow_mut();
                match kind {
                    ChannelKind::Hue => {
                        let (s, v) = (st.s, st.v);
                        st.set_hsv(t * 360.0, s, v);
                    }
                    ChannelKind::R => {
                        let (_, g, b) = st.rgb;
                        st.set_rgb((t * 255.0).round() as u8, g, b);
                    }
                    ChannelKind::G => {
                        let (r, _, b) = st.rgb;
                        st.set_rgb(r, (t * 255.0).round() as u8, b);
                    }
                    ChannelKind::B => {
                        let (r, g, _) = st.rgb;
                        st.set_rgb(r, g, (t * 255.0).round() as u8);
                    }
                    ChannelKind::S => {
                        let (h, v) = (st.h, st.v);
                        st.set_hsv(h, t, v);
                    }
                    ChannelKind::V => {
                        let (h, s) = (st.h, st.s);
                        st.set_hsv(h, s, t);
                    }
                }
            }
            if let Some(wp) = &picker.widgets.wallpaper {
                wp.preview_cursor.set(None);
            }
            picker.sync_ui(SkipEntry::None);
            picker.emit_change(commit);
        });

        {
            let dragging = dragging.clone();
            let apply_t = apply_t.clone();
            bar.connect_button_press_event(move |da, ev| {
                if ev.button() == 1 {
                    dragging.set(true);
                    let (x, _) = ev.position();
                    apply_t(da, x, false);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        {
            let dragging = dragging.clone();
            let apply_t = apply_t.clone();
            bar.connect_motion_notify_event(move |da, ev| {
                if dragging.get() {
                    let (x, _) = ev.position();
                    apply_t(da, x, false);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        {
            let dragging = dragging.clone();
            let apply_t = apply_t.clone();
            bar.connect_button_release_event(move |da, ev| {
                if ev.button() == 1 && dragging.get() {
                    dragging.set(false);
                    let (x, _) = ev.position();
                    apply_t(da, x, true);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
    }

    fn wire_channel_entry(&self, entry: &Entry, kind: ChannelKind, skip: SkipEntry, max: i32) {
        let apply_val = {
            let picker = self.clone();
            Rc::new(move |val: i32, skip_self: SkipEntry, commit: bool| {
                let clamped = val.clamp(0, max);
                {
                    let mut st = picker.state.borrow_mut();
                    match kind {
                        ChannelKind::Hue => {
                            let (s, v) = (st.s, st.v);
                            st.set_hsv(clamped as f64, s, v);
                        }
                        ChannelKind::R => {
                            let (_, g, b) = st.rgb;
                            st.set_rgb(clamped as u8, g, b);
                        }
                        ChannelKind::G => {
                            let (r, _, b) = st.rgb;
                            st.set_rgb(r, clamped as u8, b);
                        }
                        ChannelKind::B => {
                            let (r, g, _) = st.rgb;
                            st.set_rgb(r, g, clamped as u8);
                        }
                        ChannelKind::S => {
                            let (h, v) = (st.h, st.v);
                            st.set_hsv(h, clamped as f64 / 100.0, v);
                        }
                        ChannelKind::V => {
                            let (h, s) = (st.h, st.s);
                            st.set_hsv(h, s, clamped as f64 / 100.0);
                        }
                    }
                }
                if let Some(wp) = &picker.widgets.wallpaper {
                    wp.preview_cursor.set(None);
                }
                picker.sync_ui(skip_self);
                picker.emit_change(commit);
            })
        };

        {
            let picker = self.clone();
            let apply_val = apply_val.clone();
            entry.connect_changed(move |e| {
                if picker.syncing.get() {
                    return;
                }
                if let Some(v) = parse_channel_int(&e.text()) {
                    if (0..=max).contains(&v) {
                        apply_val(v, skip, false);
                    }
                }
            });
        }
        let picker = self.clone();
        self.commit_edited_entry(entry, move |e| {
            if let Some(v) = parse_channel_int(&e.text()) {
                apply_val(v, SkipEntry::None, true);
            } else {
                picker.sync_ui(SkipEntry::None);
            }
        });
    }

    // GTK focuses the hex entry when the popover opens. Dismissal, moving
    // focus or a programmatic refresh must not write an unchanged color.
    fn commit_edited_entry(&self, entry: &Entry, commit: impl Fn(&Entry) + 'static) {
        let dirty = Rc::new(Cell::new(false));
        let edited = dirty.clone();
        let syncing = self.syncing.clone();
        entry.connect_changed(move |_| edited.set(!syncing.get()));
        let finish = Rc::new(move |entry: &Entry| {
            if dirty.replace(false) {
                commit(entry);
            }
        });
        let activate = finish.clone();
        entry.connect_activate(move |entry| activate(entry));
        entry.connect_focus_out_event(move |entry, _| {
            finish(entry);
            glib::Propagation::Proceed
        });
    }
}

fn build_wallpaper_picker_page(
    paths: KansoPaths,
    source_seg: kanso_ui::Segmented,
    source_stack: Stack,
    state: Rc<RefCell<PickerState>>,
    theme_mode: Rc<Cell<ThemeMode>>,
) -> (GtkBox, Rc<WallpaperPickerPart>) {
    let page = GtkBox::new(Orientation::Vertical, 8);

    // 1. Wallpaper Preview & Direct Pixel Sampler Banner
    let preview_area = DrawingArea::new();
    preview_area.set_size_request(CANVAS_W, WALLPAPER_PREVIEW_H);
    preview_area.add_events(
        EventMask::BUTTON_PRESS_MASK
            | EventMask::BUTTON_RELEASE_MASK
            | EventMask::POINTER_MOTION_MASK
            | EventMask::BUTTON1_MOTION_MASK
            | EventMask::ENTER_NOTIFY_MASK
            | EventMask::LEAVE_NOTIFY_MASK,
    );
    preview_area.set_tooltip_text(Some("Click or drag on the wallpaper to sample any pixel"));
    disable_scroll_wheel(&preview_area);
    page.pack_start(&preview_area, false, false, 0);

    // 2. Algorithm Selector Grid (6 popular algorithms in a clean 2×3 recessed well)
    let algo_header = Label::new(Some("Algorithm"));
    algo_header.style_context().add_class("kanso-caption");
    algo_header.style_context().add_class("kanso-muted");
    algo_header.set_halign(Align::Start);
    algo_header.set_xalign(0.0);
    page.pack_start(&algo_header, false, false, 0);

    let algo_well = kanso_ui::styled(
        GtkBox::new(Orientation::Vertical, 0),
        "kanso-color-algo-well",
    );
    let algo_grid = Grid::new();
    algo_grid.set_row_spacing(3);
    algo_grid.set_column_spacing(3);
    algo_grid.set_column_homogeneous(true);
    algo_grid.set_hexpand(true);

    let initial_algo = PaletteAlgorithm::default();
    let mut algo_buttons = Vec::with_capacity(PaletteAlgorithm::ALL.len());
    for (idx, algo) in PaletteAlgorithm::ALL.into_iter().enumerate() {
        let btn = kanso_ui::styled(
            Button::with_label(algo.name()),
            "ku-choice ku-compact kanso-caption-strong",
        );
        btn.set_relief(ReliefStyle::None);
        btn.set_hexpand(true);
        btn.set_tooltip_text(Some(algo.tooltip()));
        if let Some(a) = btn.accessible() {
            a.set_name(algo.name());
        }
        disable_scroll_wheel(&btn);
        set_current(&btn, algo == initial_algo);
        let col = (idx % 2) as i32;
        let row = (idx / 2) as i32;
        algo_grid.attach(&btn, col, row, 1, 1);
        algo_buttons.push((btn, algo));
    }
    algo_well.pack_start(&algo_grid, true, true, 0);
    page.pack_start(&algo_well, false, false, 0);

    let algo_desc_lbl = Label::new(Some(initial_algo.summary()));
    algo_desc_lbl.style_context().add_class("kanso-caption");
    algo_desc_lbl.style_context().add_class("kanso-muted");
    algo_desc_lbl.set_halign(Align::Start);
    algo_desc_lbl.set_xalign(0.0);
    algo_desc_lbl.set_ellipsize(EllipsizeMode::End);
    algo_desc_lbl.set_tooltip_text(Some(initial_algo.tooltip()));
    page.pack_start(&algo_desc_lbl, false, false, 0);

    // 3. Extracted Palette Swatches Row
    let swatch_hdr = GtkBox::new(Orientation::Horizontal, 6);
    let swatch_title = Label::new(Some("Extracted Colors"));
    swatch_title.style_context().add_class("kanso-caption");
    swatch_title.style_context().add_class("kanso-muted");
    swatch_title.set_halign(Align::Start);
    swatch_title.set_xalign(0.0);

    let swatch_info_lbl = Label::new(Some(""));
    swatch_info_lbl.style_context().add_class("kanso-caption");
    swatch_info_lbl.style_context().add_class("kanso-muted");
    swatch_info_lbl.style_context().add_class("kanso-monospace");
    swatch_info_lbl.set_halign(Align::End);
    swatch_info_lbl.set_xalign(1.0);
    swatch_info_lbl.set_ellipsize(EllipsizeMode::End);
    swatch_info_lbl.set_hexpand(true);

    swatch_hdr.pack_start(&swatch_title, false, false, 0);
    swatch_hdr.pack_end(&swatch_info_lbl, true, true, 0);
    page.pack_start(&swatch_hdr, false, false, 0);

    let swatch_row = GtkBox::new(Orientation::Horizontal, 10);
    swatch_row.set_halign(Align::Center);
    swatch_row.set_valign(Align::Center);
    swatch_row.set_size_request(-1, ACCENT_CIRCLE_SIZE + 2);

    let empty_lbl = Label::new(Some("Analyzing current wallpaper…"));
    empty_lbl.style_context().add_class("kanso-caption");
    empty_lbl.style_context().add_class("kanso-muted");
    empty_lbl.set_halign(Align::Center);
    empty_lbl.set_no_show_all(true);
    empty_lbl.set_visible(false);
    swatch_row.pack_start(&empty_lbl, false, false, 0);

    let mut swatch_buttons = Vec::with_capacity(DEFAULT_MAX_SWATCHES);
    let mut swatch_areas = Vec::with_capacity(DEFAULT_MAX_SWATCHES);
    for _ in 0..DEFAULT_MAX_SWATCHES {
        let btn = kanso_ui::styled(Button::new(), "kanso-accent-circle-btn");
        btn.set_relief(ReliefStyle::None);
        btn.set_valign(Align::Center);
        btn.set_halign(Align::Center);
        btn.set_size_request(ACCENT_CIRCLE_SIZE, ACCENT_CIRCLE_SIZE);
        btn.set_no_show_all(true);
        btn.set_visible(false);
        disable_scroll_wheel(&btn);

        let da = DrawingArea::new();
        da.set_size_request(ACCENT_CIRCLE_SIZE, ACCENT_CIRCLE_SIZE);
        da.set_valign(Align::Center);
        da.set_halign(Align::Center);
        da.show();
        btn.add(&da);

        swatch_row.pack_start(&btn, false, false, 0);
        swatch_buttons.push(btn);
        swatch_areas.push(da);
    }
    page.pack_start(&swatch_row, false, false, 0);

    let part = Rc::new(WallpaperPickerPart {
        paths,
        source_seg,
        source_stack,
        algorithm: Cell::new(initial_algo),
        loaded: RefCell::new(None),
        loading: Cell::new(false),
        error_msg: RefCell::new(None),
        request_gen: Cell::new(0),
        swatches: RefCell::new(Vec::new()),
        hovered_swatch: Cell::new(None),
        preview_cursor: Cell::new(None),
        preview_hovered: Cell::new(false),
        preview_area: preview_area.clone(),
        algo_buttons,
        algo_desc_lbl,
        swatch_info_lbl,
        swatch_buttons,
        swatch_areas,
        empty_lbl,
    });

    // Connect draw handlers now that `part` is constructed.
    {
        let part_ref = part.clone();
        let state = state.clone();
        let theme_mode = theme_mode.clone();
        preview_area.connect_draw(move |da, cr| {
            let a = da.allocation();
            draw_wallpaper_preview(
                cr,
                a.width() as f64,
                a.height() as f64,
                &part_ref,
                state.borrow().rgba(),
                theme_mode.get(),
            );
            glib::Propagation::Proceed
        });
    }

    for (idx, da) in part.swatch_areas.iter().enumerate() {
        let part_ref = part.clone();
        let state = state.clone();
        let theme_mode = theme_mode.clone();
        let btn_weak = part.swatch_buttons[idx].downgrade();
        da.connect_draw(move |area, cr| {
            let a = area.allocation();
            let maybe_color = part_ref.swatches.borrow().get(idx).map(|s| s.color);
            if let Some(color) = maybe_color {
                let selected = state.borrow().rgb == color.to_rgb_u8();
                let hovered = btn_weak
                    .upgrade()
                    .is_some_and(|b| b.state_flags().contains(StateFlags::PRELIGHT));
                draw_accent_circle(
                    cr,
                    a.width() as f64,
                    a.height() as f64,
                    color,
                    theme_mode.get(),
                    selected,
                    hovered,
                );
            }
            glib::Propagation::Proceed
        });
    }

    (page, part)
}

#[cfg(test)]
pub(crate) fn assert_picker_edits() {
    use kanso_settings_core::wallpaper::encode_png_rgb;

    let color = RgbaColor::new(0.25, 0.5, 0.75, 1.);
    let picker = ColorPickerButton::new_tint(color, ThemeMode::Dark);
    let commits = Rc::new(Cell::new(0));
    let count = commits.clone();
    picker.connect_changed(move |_, commit| {
        if commit {
            count.set(count.get() + 1);
        }
    });
    let entry = &picker.widgets.hex_entry;
    entry.emit_activate();
    picker.widgets.r_entry.emit_activate();
    assert_eq!(commits.get(), 0);
    entry.set_text("#abc");
    entry.emit_activate();
    entry.emit_activate();
    assert_eq!(commits.get(), 1);
    picker.set_state_quiet(color, ThemeMode::Light, false, true);
    entry.emit_activate();
    assert_eq!(commits.get(), 1);

    // Exercise the Wallpaper accent picker: decoding, algorithm switching, and swatch selection.
    let base = std::env::temp_dir().join(format!(
        "kanso-color-picker-wallpaper-test-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&base);
    let paths = KansoPaths::new(base.join("home"), base.join("sys"));
    let wp_path = base.join("sample-sunset.png");
    fs::create_dir_all(paths.hyprlock_conf().parent().unwrap()).unwrap();
    let mut rgb = Vec::with_capacity(64 * 48 * 3);
    for y in 0..48 {
        for x in 0..64 {
            let px = if y < 18 {
                [24u8, 42u8, 118u8]
            } else if y < 34 {
                [238u8, 126u8, 54u8]
            } else if x > 42 {
                [34u8, 206u8, 168u8]
            } else {
                [44u8, 52u8, 66u8]
            };
            rgb.extend_from_slice(&px);
        }
    }
    fs::write(&wp_path, encode_png_rgb(64, 48, &rgb)).unwrap();
    fs::write(
        paths.hyprlock_conf(),
        format!("background {{\n    path = {}\n}}\n", wp_path.display()),
    )
    .unwrap();

    let accent_picker = ColorPickerButton::new_accent_with_wallpaper(
        RgbaColor::from_rgb_u8(0x35, 0x84, 0xe4),
        ThemeMode::Dark,
        false,
        false,
        paths,
    );
    let wp_commits = Rc::new(Cell::new(0));
    let last_color = Rc::new(Cell::new(RgbaColor::from_rgb_u8(0, 0, 0)));
    {
        let wp_commits = wp_commits.clone();
        let last_color = last_color.clone();
        accent_picker.connect_changed(move |c, commit| {
            if commit {
                wp_commits.set(wp_commits.get() + 1);
                last_color.set(c);
            }
        });
    }

    let wp_part = accent_picker
        .widgets
        .wallpaper
        .as_ref()
        .expect("accent picker must include wallpaper tab");

    // Switching to Wallpaper tab triggers async decode without mutating active accent color.
    wp_part.source_seg.select(1);
    assert_eq!(
        wp_part.source_stack.visible_child_name().as_deref(),
        Some("wallpaper")
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while wp_part.loading.get() && std::time::Instant::now() < deadline {
        while gtk::events_pending() {
            gtk::main_iteration();
        }
        thread::sleep(Duration::from_millis(5));
    }
    while gtk::events_pending() {
        gtk::main_iteration();
    }
    assert!(!wp_part.loading.get(), "wallpaper decode must finish");
    assert!(
        !wp_part.swatches.borrow().is_empty(),
        "initial Material You algorithm must extract swatches"
    );
    assert_eq!(
        wp_commits.get(),
        0,
        "opening Wallpaper tab must not mutate accent color"
    );

    // Clicking every popular algorithm updates swatches without mutating accent color.
    for (btn, algo) in &wp_part.algo_buttons {
        btn.clicked();
        assert_eq!(wp_part.algorithm.get(), *algo);
        assert!(btn.style_context().has_class("ku-current"));
        assert!(
            !wp_part.swatches.borrow().is_empty(),
            "{algo:?} must extract at least one swatch"
        );
    }
    assert_eq!(
        wp_commits.get(),
        0,
        "switching algorithms must not mutate accent color until a swatch is picked"
    );

    // Clicking an extracted swatch applies its color live and commits exactly once.
    let expected_first = wp_part.swatches.borrow()[0].color;
    wp_part.swatch_buttons[0].clicked();
    assert_eq!(wp_commits.get(), 1);
    assert_eq!(last_color.get().to_rgb_u8(), expected_first.to_rgb_u8());
    assert_eq!(
        accent_picker.widgets.hex_entry.text().as_str(),
        expected_first.to_hex()
    );

    let _ = fs::remove_dir_all(&base);
}

fn parse_channel_int(raw: &str) -> Option<i32> {
    let cleaned = raw
        .trim()
        .trim_end_matches('%')
        .trim_end_matches('°')
        .trim();
    if cleaned.is_empty() {
        return None;
    }
    cleaned.parse::<f64>().ok().map(|v| v.round() as i32)
}

fn make_channel_bar(
    width: i32,
    height: i32,
    state: Rc<RefCell<PickerState>>,
    kind: ChannelKind,
) -> DrawingArea {
    let bar = DrawingArea::new();
    bar.set_size_request(width, height);
    bar.add_events(
        EventMask::BUTTON_PRESS_MASK
            | EventMask::BUTTON_RELEASE_MASK
            | EventMask::POINTER_MOTION_MASK
            | EventMask::BUTTON1_MOTION_MASK,
    );
    disable_scroll_wheel(&bar);
    bar.connect_draw(move |da, cr| {
        let a = da.allocation();
        draw_channel_bar(
            cr,
            a.width() as f64,
            a.height() as f64,
            *state.borrow(),
            kind,
        );
        glib::Propagation::Proceed
    });
    bar
}

fn make_channel_row(
    label: &str,
    unit: &str,
    state: Rc<RefCell<PickerState>>,
    kind: ChannelKind,
) -> (GtkBox, DrawingArea, Entry) {
    let row = GtkBox::new(Orientation::Horizontal, 6);

    let lbl = Label::new(Some(label));
    lbl.style_context().add_class("kanso-caption-heading");
    lbl.style_context().add_class("kanso-monospace");
    lbl.style_context().add_class("kanso-color-chan-label");
    lbl.set_width_chars(2);
    lbl.set_xalign(0.0);
    lbl.set_valign(Align::Center);

    let bar = make_channel_bar(168, 18, state, kind);
    bar.set_hexpand(true);
    bar.set_valign(Align::Center);

    let unit_opt = if unit.is_empty() { None } else { Some(unit) };
    let value_field = NumericValueField::new(unit_opt, COLOR_CHANNEL_FIELD_WIDTH);
    value_field.entry.set_max_length(4);

    row.pack_start(&lbl, false, false, 0);
    row.pack_start(&bar, true, true, 0);
    row.pack_start(&value_field.root, false, false, 0);
    bind_setting_label_highlights(&lbl, &[bar.upcast_ref(), value_field.root.upcast_ref()]);

    (row, bar, value_field.entry)
}

fn scope_subtitle(mode: ThemeMode, same_for_both: bool) -> &'static str {
    if same_for_both {
        "Synced across Light & Dark themes"
    } else {
        match mode {
            ThemeMode::Dark => "Editing Dark theme only",
            ThemeMode::Light => "Editing Light theme only",
        }
    }
}

fn circle_ring_rgb(mode: ThemeMode) -> (f64, f64, f64) {
    match mode {
        ThemeMode::Dark => (0.95, 0.95, 0.95),
        ThemeMode::Light => (0.10, 0.10, 0.10),
    }
}

fn circle_border_rgba(mode: ThemeMode) -> (f64, f64, f64, f64) {
    match mode {
        ThemeMode::Dark => (1.0, 1.0, 1.0, 0.24),
        ThemeMode::Light => (0.0, 0.0, 0.0, 0.20),
    }
}

/// Renders a crisp, circular accent blob with optional active selection ring or hover halo.
pub fn draw_accent_circle(
    cr: &Context,
    w: f64,
    h: f64,
    color: RgbaColor,
    mode: ThemeMode,
    selected: bool,
    hovered: bool,
) {
    let cx = w * 0.5;
    let cy = h * 0.5;
    let half = w.min(h) * 0.5;
    let (rr, rg, rb) = circle_ring_rgb(mode);
    let (br, bg, bb, ba) = circle_border_rgba(mode);

    if selected {
        let r_inner = (half - 4.5).max(4.0);
        let r_ring = (half - 1.5).max(5.0);

        cr.arc(cx, cy, r_inner, 0.0, 2.0 * PI);
        cr.set_source_rgb(color.r, color.g, color.b);
        let _ = cr.fill_preserve();
        cr.set_source_rgba(br, bg, bb, ba);
        cr.set_line_width(0.9);
        let _ = cr.stroke();

        cr.arc(cx, cy, r_ring, 0.0, 2.0 * PI);
        cr.set_source_rgba(rr, rg, rb, 0.92);
        cr.set_line_width(1.8);
        let _ = cr.stroke();
    } else {
        let r_base = (half - 3.0).max(5.0);
        if hovered {
            cr.arc(cx, cy, (half - 1.3).max(5.0), 0.0, 2.0 * PI);
            cr.set_source_rgba(rr, rg, rb, 0.42);
            cr.set_line_width(1.4);
            let _ = cr.stroke();
        }
        cr.arc(cx, cy, r_base, 0.0, 2.0 * PI);
        cr.set_source_rgb(color.r, color.g, color.b);
        let _ = cr.fill_preserve();
        cr.set_source_rgba(br, bg, bb, ba);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
    }
}

/// Renders the circular custom color picker blob: shows the chosen custom color with an active
/// ring when a custom accent is active, or a smooth circular spectrum wheel when a built-in
/// preset is active.
pub fn draw_custom_accent_circle(
    cr: &Context,
    w: f64,
    h: f64,
    color: RgbaColor,
    mode: ThemeMode,
    custom_active: bool,
    hovered: bool,
) {
    if custom_active {
        draw_accent_circle(cr, w, h, color, mode, true, hovered);
        return;
    }

    let cx = w * 0.5;
    let cy = h * 0.5;
    let half = w.min(h) * 0.5;
    let r_base = (half - 3.0).max(5.0);
    let (rr, rg, rb) = circle_ring_rgb(mode);
    let (br, bg, bb, ba) = circle_border_rgba(mode);

    if hovered {
        cr.arc(cx, cy, (half - 1.3).max(5.0), 0.0, 2.0 * PI);
        cr.set_source_rgba(rr, rg, rb, 0.48);
        cr.set_line_width(1.4);
        let _ = cr.stroke();
    }

    let _ = cr.save();
    cr.arc(cx, cy, r_base, 0.0, 2.0 * PI);
    cr.clip();
    let steps = 72;
    let step_angle = 2.0 * PI / steps as f64;
    for i in 0..steps {
        let a0 = i as f64 * step_angle - PI * 0.5;
        let a1 = a0 + step_angle + 0.02;
        let hue = (i as f64 / steps as f64) * 360.0;
        let c = RgbaColor::from_hsv(hue, 0.85, 0.98);
        cr.move_to(cx, cy);
        cr.arc(cx, cy, r_base + 1.0, a0, a1);
        cr.close_path();
        cr.set_source_rgb(c.r, c.g, c.b);
        let _ = cr.fill();
    }
    let center = RadialGradient::new(cx, cy, 0.0, cx, cy, r_base * 0.55);
    center.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.50);
    center.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
    let _ = cr.set_source(&center);
    cr.arc(cx, cy, r_base, 0.0, 2.0 * PI);
    let _ = cr.fill();
    let _ = cr.restore();

    cr.arc(cx, cy, r_base, 0.0, 2.0 * PI);
    cr.set_source_rgba(br, bg, bb, ba);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
}

fn draw_rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI * 0.5);
    cr.arc(x + r, y + h - r, r, PI * 0.5, PI);
    cr.arc(x + r, y + r, r, PI, 1.5 * PI);
    cr.close_path();
}

fn draw_swatch(cr: &Context, w: f64, h: f64, radius: f64, color: RgbaColor) {
    draw_rounded_rect(cr, 0.5, 0.5, (w - 1.0).max(1.0), (h - 1.0).max(1.0), radius);
    cr.set_source_rgb(color.r, color.g, color.b);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.24);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
}

fn draw_wallpaper_preview(
    cr: &Context,
    w: f64,
    h: f64,
    wp: &WallpaperPickerPart,
    active_color: RgbaColor,
    mode: ThemeMode,
) {
    let _ = cr.save();
    draw_rounded_rect(cr, 0.5, 0.5, (w - 1.0).max(1.0), (h - 1.0).max(1.0), 8.0);
    cr.clip();

    let loaded_ref = wp.loaded.borrow();
    if let Some(loaded) = loaded_ref.as_ref() {
        let iw = loaded.preview_w.max(1) as f64;
        let ih = loaded.preview_h.max(1) as f64;
        let scale = (w / iw).max(h / ih);
        let ox = (w - iw * scale) * 0.5;
        let oy = (h - ih * scale) * 0.5;

        let _ = cr.save();
        cr.translate(ox, oy);
        cr.scale(scale, scale);
        cr.set_source_pixbuf(&loaded.preview, 0.0, 0.0);
        let _ = cr.paint();
        let _ = cr.restore();

        // Subtle bottom scrim for crisp wallpaper name & eyedropper cue over any image.
        let scrim = LinearGradient::new(0.0, h - 32.0, 0.0, h);
        scrim.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
        scrim.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.64);
        let _ = cr.set_source(&scrim);
        cr.rectangle(0.0, h - 32.0, w, 32.0);
        let _ = cr.fill();

        cr.select_font_face(
            "Sans",
            gtk::cairo::FontSlant::Normal,
            gtk::cairo::FontWeight::Bold,
        );
        cr.set_font_size(11.0);
        let name = truncate_chars(&loaded.display_name, 22);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.94);
        cr.move_to(10.0, h - 9.0);
        let _ = cr.show_text(&name);

        let hint = if wp.preview_hovered.get() {
            "Sample pixel"
        } else {
            "Click to sample"
        };
        cr.select_font_face(
            "Sans",
            gtk::cairo::FontSlant::Normal,
            gtk::cairo::FontWeight::Normal,
        );
        cr.set_font_size(10.0);
        if let Ok(ext) = cr.text_extents(hint) {
            cr.set_source_rgba(
                1.0,
                1.0,
                1.0,
                if wp.preview_hovered.get() { 0.92 } else { 0.72 },
            );
            cr.move_to((w - ext.width() - 10.0).max(10.0), h - 9.5);
            let _ = cr.show_text(hint);
        }

        // Draw active eyedropper reticle if user sampled directly from the wallpaper preview.
        if let Some((u, v)) = wp.preview_cursor.get() {
            let cx = (u * w).clamp(7.0, (w - 7.0).max(7.0));
            let cy = (v * h).clamp(7.0, (h - 7.0).max(7.0));
            cr.arc(cx, cy, 7.0, 0.0, 2.0 * PI);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.65);
            cr.set_line_width(2.0);
            let _ = cr.stroke();

            cr.arc(cx, cy, 5.5, 0.0, 2.0 * PI);
            cr.set_source_rgb(active_color.r, active_color.g, active_color.b);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.96);
            cr.set_line_width(1.8);
            let _ = cr.stroke();
        }
    } else {
        match mode {
            ThemeMode::Dark => cr.set_source_rgb(0.13, 0.13, 0.15),
            ThemeMode::Light => cr.set_source_rgb(0.89, 0.89, 0.91),
        }
        cr.rectangle(0.0, 0.0, w, h);
        let _ = cr.fill();

        let status = if wp.loading.get() {
            "Analyzing wallpaper…"
        } else {
            "No wallpaper image"
        };
        cr.select_font_face(
            "Sans",
            gtk::cairo::FontSlant::Normal,
            gtk::cairo::FontWeight::Normal,
        );
        cr.set_font_size(11.5);
        match mode {
            ThemeMode::Dark => cr.set_source_rgba(1.0, 1.0, 1.0, 0.56),
            ThemeMode::Light => cr.set_source_rgba(0.0, 0.0, 0.0, 0.54),
        }
        if let Ok(ext) = cr.text_extents(status) {
            cr.move_to((w - ext.width()) * 0.5, (h + ext.height()) * 0.5);
            let _ = cr.show_text(status);
        }
    }
    drop(loaded_ref);

    // Subtle outer border matching the SV canvas.
    draw_rounded_rect(cr, 0.5, 0.5, (w - 1.0).max(1.0), (h - 1.0).max(1.0), 8.0);
    let border_alpha = if wp.preview_hovered.get() { 0.30 } else { 0.16 };
    match mode {
        ThemeMode::Dark => cr.set_source_rgba(1.0, 1.0, 1.0, border_alpha),
        ThemeMode::Light => cr.set_source_rgba(0.0, 0.0, 0.0, border_alpha),
    }
    cr.set_line_width(1.0);
    let _ = cr.stroke();
    let _ = cr.restore();
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

fn draw_sv_canvas(cr: &Context, w: f64, h: f64, st: PickerState) {
    let pure_hue = RgbaColor::from_hsv(st.h, 1.0, 1.0);
    let _ = cr.save();
    draw_rounded_rect(cr, 0.5, 0.5, (w - 1.0).max(1.0), (h - 1.0).max(1.0), 8.0);
    cr.clip();

    // Horizontal white -> pure hue gradient (exact S interpolation)
    let horiz = LinearGradient::new(0.0, 0.0, w, 0.0);
    horiz.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 1.0);
    horiz.add_color_stop_rgba(1.0, pure_hue.r, pure_hue.g, pure_hue.b, 1.0);
    let _ = cr.set_source(&horiz);
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    // Vertical transparent -> black gradient (exact V scaling)
    let vert = LinearGradient::new(0.0, 0.0, 0.0, h);
    vert.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
    vert.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 1.0);
    let _ = cr.set_source(&vert);
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    // Subtle border
    draw_rounded_rect(cr, 0.5, 0.5, (w - 1.0).max(1.0), (h - 1.0).max(1.0), 8.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.16);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    // Active reticle indicator
    let cx = (st.s * w).clamp(6.0, (w - 6.0).max(6.0));
    let cy = ((1.0 - st.v) * h).clamp(6.0, (h - 6.0).max(6.0));
    let cur = st.rgba();
    cr.arc(cx, cy, 7.0, 0.0, 2.0 * PI);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.65);
    cr.set_line_width(2.0);
    let _ = cr.stroke();

    cr.arc(cx, cy, 5.5, 0.0, 2.0 * PI);
    cr.set_source_rgb(cur.r, cur.g, cur.b);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.96);
    cr.set_line_width(1.8);
    let _ = cr.stroke();

    let _ = cr.restore();
}

fn draw_channel_bar(cr: &Context, w: f64, h: f64, st: PickerState, kind: ChannelKind) {
    let track_h = 10.0;
    let track_y = (h - track_h) * 0.5;
    let track_x = SLIDER_PAD;
    let track_w = (w - 2.0 * SLIDER_PAD).max(1.0);

    let grad = LinearGradient::new(track_x, 0.0, track_x + track_w, 0.0);
    let (t, thumb_col) = match kind {
        ChannelKind::Hue => {
            grad.add_color_stop_rgb(0.0 / 6.0, 1.0, 0.0, 0.0);
            grad.add_color_stop_rgb(1.0 / 6.0, 1.0, 1.0, 0.0);
            grad.add_color_stop_rgb(2.0 / 6.0, 0.0, 1.0, 0.0);
            grad.add_color_stop_rgb(3.0 / 6.0, 0.0, 1.0, 1.0);
            grad.add_color_stop_rgb(4.0 / 6.0, 0.0, 0.0, 1.0);
            grad.add_color_stop_rgb(5.0 / 6.0, 1.0, 0.0, 1.0);
            grad.add_color_stop_rgb(1.0, 1.0, 0.0, 0.0);
            (
                (st.h / 360.0).clamp(0.0, 1.0),
                RgbaColor::from_hsv(st.h, 1.0, 1.0),
            )
        }
        ChannelKind::R => {
            let (r, g, b) = st.rgb;
            let lo = RgbaColor::from_rgb_u8(0, g, b);
            let hi = RgbaColor::from_rgb_u8(255, g, b);
            grad.add_color_stop_rgb(0.0, lo.r, lo.g, lo.b);
            grad.add_color_stop_rgb(1.0, hi.r, hi.g, hi.b);
            (r as f64 / 255.0, st.rgba())
        }
        ChannelKind::G => {
            let (r, g, b) = st.rgb;
            let lo = RgbaColor::from_rgb_u8(r, 0, b);
            let hi = RgbaColor::from_rgb_u8(r, 255, b);
            grad.add_color_stop_rgb(0.0, lo.r, lo.g, lo.b);
            grad.add_color_stop_rgb(1.0, hi.r, hi.g, hi.b);
            (g as f64 / 255.0, st.rgba())
        }
        ChannelKind::B => {
            let (r, g, b) = st.rgb;
            let lo = RgbaColor::from_rgb_u8(r, g, 0);
            let hi = RgbaColor::from_rgb_u8(r, g, 255);
            grad.add_color_stop_rgb(0.0, lo.r, lo.g, lo.b);
            grad.add_color_stop_rgb(1.0, hi.r, hi.g, hi.b);
            (b as f64 / 255.0, st.rgba())
        }
        ChannelKind::S => {
            let hsv = st.hsv();
            let lo = RgbaColor::from_hsv(hsv.h, 0.0, hsv.v);
            let hi = RgbaColor::from_hsv(hsv.h, 1.0, hsv.v);
            grad.add_color_stop_rgb(0.0, lo.r, lo.g, lo.b);
            grad.add_color_stop_rgb(1.0, hi.r, hi.g, hi.b);
            (hsv.s.clamp(0.0, 1.0), st.rgba())
        }
        ChannelKind::V => {
            let hsv = st.hsv();
            let lo = RgbaColor::from_hsv(hsv.h, hsv.s, 0.0);
            let hi = RgbaColor::from_hsv(hsv.h, hsv.s, 1.0);
            grad.add_color_stop_rgb(0.0, lo.r, lo.g, lo.b);
            grad.add_color_stop_rgb(1.0, hi.r, hi.g, hi.b);
            (hsv.v.clamp(0.0, 1.0), st.rgba())
        }
    };

    // Track pill
    draw_rounded_rect(cr, track_x, track_y, track_w, track_h, track_h * 0.5);
    let _ = cr.set_source(&grad);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.18);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    // Thumb indicator
    let cx = track_x + t * track_w;
    let cy = h * 0.5;
    cr.arc(cx, cy, 7.0, 0.0, 2.0 * PI);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.55);
    cr.set_line_width(2.0);
    let _ = cr.stroke();

    cr.arc(cx, cy, 5.8, 0.0, 2.0 * PI);
    cr.set_source_rgb(thumb_col.r, thumb_col.g, thumb_col.b);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.96);
    cr.set_line_width(1.8);
    let _ = cr.stroke();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_state_preserves_hue_when_entering_neutral_gray() {
        let mut st = PickerState::from_rgba(RgbaColor::from_hex_str("#3584e4").unwrap());
        let orig_h = st.h;
        assert!(orig_h > 200.0 && orig_h < 220.0);
        st.set_rgb(128, 128, 128);
        assert!((st.h - orig_h).abs() < 1e-6);
        assert!((st.s - 0.0).abs() < 1e-6);
    }

    #[test]
    fn parses_channel_numbers_with_optional_units() {
        assert_eq!(parse_channel_int("255"), Some(255));
        assert_eq!(parse_channel_int(" 180° "), Some(180));
        assert_eq!(parse_channel_int("75%"), Some(75));
        assert_eq!(parse_channel_int(""), None);
        assert_eq!(parse_channel_int("abc"), None);
    }
}
