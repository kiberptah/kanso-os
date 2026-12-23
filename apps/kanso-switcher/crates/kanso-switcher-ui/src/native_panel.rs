//! Sub-millisecond triple-buffered native Wayland `wlr-layer-shell` switcher UI.
//!
//! Renders both the default Vertical List layout and Classic Horizontal Strip
//! directly onto a pre-allocated 3-slot `wl_shm` ring via Cairo + Pango, bypassing
//! GTK3's `GdkFrameClockIdle` 16.67 ms interval sleep, `:backdrop` focus-in repaints,
//! and per-open widget tree reconstruction. All theme colors, typography, and symbolic
//! overflow icons are resolved live from `kanso-ui`'s `LiveStyle` (`tokens.css`) and
//! `gtk::IconTheme` so Dark/Light switching stays 100% pixel-consistent.

use crate::capture;
use crate::ui_common::{animations_enabled, cairo_rounded_rect, IconCache};
use gtk::cairo::{self, Operator};
use gtk::gdk::prelude::MonitorExt;
use gtk::gdk::RGBA;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;
use gtk::prelude::{ContainerExt, GdkContextExt, IconThemeExt, StyleContextExt, WidgetExt};
use gtk::{DrawingArea, IconLookupFlags, IconTheme, Label, Window, WindowType};
use kanso_switcher_core::animation::{
    animated_viewport_extent, collapse_content_offset, sample_close_collapse,
    CLOSE_COLLAPSE_DURATION,
};
use kanso_switcher_core::config::{SwitcherConfig, SwitcherLayoutMode};
use kanso_switcher_core::icon::DesktopIconIndex;
use kanso_switcher_core::input::{FallbackKeyAction, ScrollStepAccumulator};
use kanso_switcher_core::layout::{
    caption_target_baseline, compute_overflow_counts, compute_strip_layout, scroll_offset_for_card,
    StripLayout,
};
use kanso_switcher_core::model::{StepDirection, SwitcherSession, WindowEntry};
use kanso_switcher_core::paths::{KansoSwitcherPaths, ThemeMode};
use kanso_switcher_core::vertical_layout::{
    compute_vertical_layout, compute_vertical_overflow_counts, scroll_offset_for_row,
    vertical_title_baseline, VerticalListLayout, VERTICAL_FRAME_CHROME_Y_NO_SCROLL_PX,
    VERTICAL_NAV_BAR_HEIGHT_PX, VERTICAL_NAV_GAP_PX, VERTICAL_ROW_PADDING_Y_PX,
};
use kanso_switcher_core::wayfire::{CloseWindowOutcome, WayfireIpcClient, WayfireWindowCache};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

// XKB keysym constants (standard X11/XKB keysyms delivered by libxkbcommon).
const XKB_KEY_TAB: u32 = 0xff09;
const XKB_KEY_ISO_LEFT_TAB: u32 = 0xfe20;
const XKB_KEY_RETURN: u32 = 0xff0d;
const XKB_KEY_KP_ENTER: u32 = 0xff8d;
const XKB_KEY_ESCAPE: u32 = 0xff1b;
const XKB_KEY_SPACE: u32 = 0x0020;
const XKB_KEY_HOME: u32 = 0xff50;
const XKB_KEY_LEFT: u32 = 0xff51;
const XKB_KEY_UP: u32 = 0xff52;
const XKB_KEY_RIGHT: u32 = 0xff53;
const XKB_KEY_DOWN: u32 = 0xff54;
const XKB_KEY_PAGE_UP: u32 = 0xff55;
const XKB_KEY_PAGE_DOWN: u32 = 0xff56;
const XKB_KEY_END: u32 = 0xff57;
const XKB_KEY_KP_LEFT: u32 = 0xff96;
const XKB_KEY_KP_UP: u32 = 0xff97;
const XKB_KEY_KP_RIGHT: u32 = 0xff98;
const XKB_KEY_KP_DOWN: u32 = 0xff99;
const XKB_KEY_KP_HOME: u32 = 0xff95;
const XKB_KEY_KP_END: u32 = 0xff9c;
const XKB_KEY_KP_PAGE_UP: u32 = 0xff9a;
const XKB_KEY_KP_PAGE_DOWN: u32 = 0xff9b;
const XKB_KEY_W_LOWER: u32 = 0x0077;
const XKB_KEY_W_UPPER: u32 = 0x0057;

const V_SCROLLBAR_GUTTER: i32 = 12;
const V_NAV_BAR_H: i32 = VERTICAL_NAV_BAR_HEIGHT_PX;
const H_NAV_BTN_W: i32 = 82;
const H_NAV_BTN_H: i32 = 80;
const H_NAV_GAP: i32 = 8;
const H_SCROLLBAR_H: i32 = 14;
const H_CAPTION_H: i32 = 42;
const HOVER_FADE_MS: f64 = 120.0;

#[derive(Debug, Clone, Copy)]
struct Color4 {
    r: f64,
    g: f64,
    b: f64,
    a: f64,
}

impl Color4 {
    fn from_rgba(c: RGBA) -> Self {
        Self {
            r: c.red(),
            g: c.green(),
            b: c.blue(),
            a: c.alpha(),
        }
    }

    fn rgba(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self { r, g, b, a }
    }

    fn set_source(self, cr: &cairo::Context) {
        cr.set_source_rgba(self.r, self.g, self.b, self.a);
    }

    fn with_alpha_mul(self, mul: f64) -> Self {
        Self {
            a: (self.a * mul).clamp(0.0, 1.0),
            ..self
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Rect {
    fn contains(&self, px: f64, py: f64) -> bool {
        self.w > 0.0
            && self.h > 0.0
            && px >= self.x
            && px < self.x + self.w
            && py >= self.y
            && py < self.y + self.h
    }
}

struct Palette {
    bg_popover: Color4,
    shell_outline: Color4,
    top_bevel: Color4,
    hover: Color4,
    active: Color4,
    accent_hover: Color4,
    preview_placeholder: Color4,
    thumb: Color4,
    thumb_hover: Color4,
    thumb_active: Color4,
}

struct ThemeProbes {
    /// Hidden probe widgets kept offscreen solely to resolve live `@kanso_*` tokens,
    /// fonts, and symbolic nav icons from GTK's active CSS theme and `settings.ini`.
    _window: Window,
    frame_probe: DrawingArea,
    v_title_probe: Label,
    v_count_probe: Label,
    h_caption_probe: Label,
    h_count_probe: Label,
    palette: Palette,
    nav_up: Option<cairo::ImageSurface>,
    nav_down: Option<cairo::ImageSurface>,
    nav_left: Option<cairo::ImageSurface>,
    nav_right: Option<cairo::ImageSurface>,
    v_title_ref: (f64, f64),
    h_caption_ref: (f64, f64),
}

impl ThemeProbes {
    fn new(theme_mode: ThemeMode) -> Self {
        let window = Window::new(WindowType::Toplevel);
        kanso_ui::foundation::bind_window(&window);
        window.style_context().add_class("kanso-vswitcher-window");

        let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
        vbox.style_context().add_class("kanso-vswitcher-frame");

        let frame_probe = DrawingArea::new();
        frame_probe
            .style_context()
            .add_class("kanso-vswitcher-frame");

        let v_title_probe = Label::new(None);
        v_title_probe.style_context().add_class("kanso-subtitle");
        v_title_probe
            .style_context()
            .add_class("kanso-vswitcher-title");

        let v_count_probe = Label::new(None);
        v_count_probe.style_context().add_class("kanso-subtitle");

        let h_caption_probe = Label::new(None);
        h_caption_probe
            .style_context()
            .add_class("kanso-switcher-caption");
        h_caption_probe.style_context().add_class("kanso-subtitle");

        let h_count_probe = Label::new(None);
        h_count_probe.style_context().add_class("kanso-title-2");

        vbox.add(&frame_probe);
        vbox.add(&v_title_probe);
        vbox.add(&v_count_probe);
        vbox.add(&h_caption_probe);
        vbox.add(&h_count_probe);
        window.add(&vbox);
        vbox.show_all();

        let mut probes = Self {
            _window: window,
            frame_probe,
            v_title_probe,
            v_count_probe,
            h_caption_probe,
            h_count_probe,
            palette: Palette {
                bg_popover: Color4::rgba(0.11, 0.11, 0.12, 0.92),
                shell_outline: Color4::rgba(1.0, 1.0, 1.0, 0.14),
                top_bevel: Color4::rgba(1.0, 1.0, 1.0, 0.08),
                hover: Color4::rgba(1.0, 1.0, 1.0, 0.08),
                active: Color4::rgba(1.0, 1.0, 1.0, 0.14),
                accent_hover: Color4::rgba(1.0, 1.0, 1.0, 0.18),
                preview_placeholder: Color4::rgba(1.0, 1.0, 1.0, 0.05),
                thumb: Color4::rgba(1.0, 1.0, 1.0, 0.24),
                thumb_hover: Color4::rgba(1.0, 1.0, 1.0, 0.40),
                thumb_active: Color4::rgba(1.0, 1.0, 1.0, 0.56),
            },
            nav_up: None,
            nav_down: None,
            nav_left: None,
            nav_right: None,
            v_title_ref: (20.0, 15.0),
            h_caption_ref: (18.0, 14.0),
        };
        probes.refresh(theme_mode);
        probes
    }

    fn refresh(&mut self, theme_mode: ThemeMode) {
        let dark = theme_mode == ThemeMode::Dark;
        let ctx = self.frame_probe.style_context();
        let lookup = |name: &str, fallback: Color4| -> Color4 {
            ctx.lookup_color(name)
                .map(Color4::from_rgba)
                .unwrap_or(fallback)
        };
        self.palette = Palette {
            bg_popover: lookup(
                "kanso_bg_popover",
                if dark {
                    Color4::rgba(0.11, 0.11, 0.12, 0.92)
                } else {
                    Color4::rgba(0.96, 0.96, 0.97, 0.94)
                },
            ),
            shell_outline: lookup(
                "kanso_shell_outline",
                if dark {
                    Color4::rgba(1.0, 1.0, 1.0, 0.14)
                } else {
                    Color4::rgba(0.0, 0.0, 0.0, 0.12)
                },
            ),
            top_bevel: lookup(
                "kanso_top_bevel",
                if dark {
                    Color4::rgba(1.0, 1.0, 1.0, 0.08)
                } else {
                    Color4::rgba(1.0, 1.0, 1.0, 0.70)
                },
            ),
            hover: lookup(
                "kanso_hover",
                if dark {
                    Color4::rgba(1.0, 1.0, 1.0, 0.08)
                } else {
                    Color4::rgba(0.0, 0.0, 0.0, 0.06)
                },
            ),
            active: lookup(
                "kanso_active",
                if dark {
                    Color4::rgba(1.0, 1.0, 1.0, 0.14)
                } else {
                    Color4::rgba(0.0, 0.0, 0.0, 0.10)
                },
            ),
            accent_hover: lookup(
                "kanso_accent_hover",
                if dark {
                    Color4::rgba(1.0, 1.0, 1.0, 0.18)
                } else {
                    Color4::rgba(0.0, 0.0, 0.0, 0.14)
                },
            ),
            preview_placeholder: if dark {
                Color4::rgba(1.0, 1.0, 1.0, 0.06)
            } else {
                Color4::rgba(0.0, 0.0, 0.0, 0.06)
            },
            thumb: lookup(
                "kanso_scrollbar_thumb",
                if dark {
                    Color4::rgba(1.0, 1.0, 1.0, 0.24)
                } else {
                    Color4::rgba(0.0, 0.0, 0.0, 0.22)
                },
            ),
            thumb_hover: lookup(
                "kanso_scrollbar_thumb_hover",
                if dark {
                    Color4::rgba(1.0, 1.0, 1.0, 0.42)
                } else {
                    Color4::rgba(0.0, 0.0, 0.0, 0.38)
                },
            ),
            thumb_active: lookup(
                "kanso_scrollbar_thumb_active",
                if dark {
                    Color4::rgba(1.0, 1.0, 1.0, 0.58)
                } else {
                    Color4::rgba(0.0, 0.0, 0.0, 0.54)
                },
            ),
        };

        // Warm font rasterization and cache locked baseline metrics once.
        let v_ref = self.v_title_probe.create_pango_layout(Some("Ag"));
        let (_, v_log) = v_ref.pixel_extents();
        self.v_title_ref = (
            f64::from(v_log.height().max(1)),
            f64::from(v_ref.baseline()) / f64::from(gtk::pango::SCALE),
        );
        let h_ref = self.h_caption_probe.create_pango_layout(Some("Ag"));
        let (_, h_log) = h_ref.pixel_extents();
        self.h_caption_ref = (
            f64::from(h_log.height().max(1)),
            f64::from(h_ref.baseline()) / f64::from(gtk::pango::SCALE),
        );
        if let Ok(surf) = cairo::ImageSurface::create(cairo::Format::ARgb32, 32, 32) {
            if let Ok(cr) = cairo::Context::new(&surf) {
                gtk::render_layout(&self.v_title_probe.style_context(), &cr, 0.0, 0.0, &v_ref);
                let digits = self.v_count_probe.create_pango_layout(Some("0123456789"));
                gtk::render_layout(&self.v_count_probe.style_context(), &cr, 0.0, 0.0, &digits);
            }
        }

        // Pre-rasterize symbolic overflow arrows into ARGB32 ImageSurfaces.
        let icon_ctx = self.v_count_probe.style_context();
        self.nav_up = load_symbolic_surface("go-up-symbolic", 22, &icon_ctx);
        self.nav_down = load_symbolic_surface("go-down-symbolic", 22, &icon_ctx);
        self.nav_left = load_symbolic_surface("go-previous-symbolic", 44, &icon_ctx);
        self.nav_right = load_symbolic_surface("go-next-symbolic", 44, &icon_ctx);
    }
}

fn pixbuf_to_surface(pb: &Pixbuf) -> Option<cairo::ImageSurface> {
    let w = pb.width();
    let h = pb.height();
    if w <= 0 || h <= 0 {
        return None;
    }
    let surf = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).ok()?;
    let cr = cairo::Context::new(&surf).ok()?;
    cr.set_operator(Operator::Source);
    cr.set_source_pixbuf(pb, 0.0, 0.0);
    let _ = cr.paint();
    Some(surf)
}

fn load_symbolic_surface(
    name: &str,
    size: i32,
    ctx: &gtk::StyleContext,
) -> Option<cairo::ImageSurface> {
    let theme = IconTheme::default()?;
    if let Some(info) = theme.lookup_icon(name, size, IconLookupFlags::FORCE_SIZE) {
        if let Ok((pb, _)) = info.load_symbolic_for_context(ctx) {
            return pixbuf_to_surface(&pb);
        }
    }
    let pb = theme
        .load_icon(name, size, IconLookupFlags::FORCE_SIZE)
        .ok()??;
    pixbuf_to_surface(&pb)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HoverTarget {
    None,
    Item(i64),
    NavStart,
    NavEnd,
    Scrollbar,
}

struct HoverAnim {
    target: HoverTarget,
    progress: f64,
    last_tick: Instant,
}

struct ClosingItem {
    insert_index: usize,
    snapshot: cairo::ImageSurface,
    initial_extent_px: i32,
    current_extent_px: i32,
    opacity: f64,
    started_at: Instant,
}

struct CachedRowItem {
    view_id: i64,
    icon_surf: Option<cairo::ImageSurface>,
    title_text: String,
    title_layout: Option<gtk::pango::Layout>,
    title_width_px: i32,
}

/// Geometry snapshot computed from active layout so painting and pointer hit-testing
/// share a single exact coordinate system.
struct ComputedGeometry {
    panel_w: i32,
    panel_h: i32,
    viewport: Rect,
    nav_start: Rect,
    nav_end: Rect,
    scrollbar_track: Rect,
    scrollbar_thumb: Rect,
    caption: Rect,
    needs_scroll: bool,
    content_extent: f64,
    viewport_extent: f64,
    hidden_start: usize,
    hidden_end: usize,
    item_rects: Vec<(i64, Rect)>,
    rtl: bool,
}

pub struct NativeSwitcher {
    paths: KansoSwitcherPaths,
    wf_ipc: Rc<RefCell<WayfireIpcClient>>,
    window_cache: Rc<RefCell<Option<WayfireWindowCache>>>,
    config: SwitcherConfig,
    theme_mode: ThemeMode,
    probes: ThemeProbes,
    icon_surfaces: HashMap<(String, i32), cairo::ImageSurface>,
    fallback_surfaces: HashMap<i32, cairo::ImageSurface>,

    session: Option<SwitcherSession>,
    v_layout: Option<VerticalListLayout>,
    h_layout: Option<StripLayout>,
    items: Vec<CachedRowItem>,
    closing: Vec<ClosingItem>,

    visible: bool,
    configured: bool,
    drag_passthrough: bool,
    scale: i32,
    panel_w: i32,
    panel_h: i32,
    scroll_offset: f64,
    open_seq: u64,

    hovered: HoverTarget,
    hover_anims: Vec<HoverAnim>,
    hover_timer: Option<glib::SourceId>,
    collapse_timer: Option<glib::SourceId>,
    caption_follows_hover: bool,

    dragging_scrollbar: bool,
    scrollbar_drag_grab_offset: f64,
    outside_scroll_accum: ScrollStepAccumulator,
    inside_scroll_accum: ScrollStepAccumulator,

    self_weak: Weak<RefCell<Self>>,
}

impl NativeSwitcher {
    pub fn new(
        paths: KansoSwitcherPaths,
        wf_ipc: Rc<RefCell<WayfireIpcClient>>,
        window_cache: Rc<RefCell<Option<WayfireWindowCache>>>,
        config: SwitcherConfig,
        theme_mode: ThemeMode,
    ) -> Rc<RefCell<Self>> {
        let probes = ThemeProbes::new(theme_mode);
        let ui = Rc::new(RefCell::new(Self {
            paths,
            wf_ipc,
            window_cache,
            config,
            theme_mode,
            probes,
            icon_surfaces: HashMap::new(),
            fallback_surfaces: HashMap::new(),
            session: None,
            v_layout: None,
            h_layout: None,
            items: Vec::new(),
            closing: Vec::new(),
            visible: false,
            configured: false,
            drag_passthrough: false,
            scale: 1,
            panel_w: 0,
            panel_h: 0,
            scroll_offset: 0.0,
            open_seq: 0,
            hovered: HoverTarget::None,
            hover_anims: Vec::new(),
            hover_timer: None,
            collapse_timer: None,
            caption_follows_hover: false,
            dragging_scrollbar: false,
            scrollbar_drag_grab_offset: 0.0,
            outside_scroll_accum: ScrollStepAccumulator::default(),
            inside_scroll_accum: ScrollStepAccumulator::default(),
            self_weak: Weak::new(),
        }));
        ui.borrow_mut().self_weak = Rc::downgrade(&ui);
        ui
    }

    pub fn mode(&self) -> SwitcherLayoutMode {
        self.config.layout_mode
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn is_hold_mode(&self) -> bool {
        self.session.as_ref().map(|s| s.hold_mode).unwrap_or(false)
    }

    pub fn status_counts(&self) -> (Option<usize>, Option<usize>) {
        match self.session.as_ref() {
            Some(s) if self.visible => (Some(s.windows.len()), Some(s.selected)),
            _ => (None, None),
        }
    }

    pub fn apply_reload(&mut self, config: SwitcherConfig, theme_mode: ThemeMode) {
        self.config = config;
        self.theme_mode = theme_mode;
        self.icon_surfaces.clear();
        self.fallback_surfaces.clear();
        self.probes.refresh(theme_mode);
        if self.visible && self.configured {
            self.redraw_now();
        }
    }

    pub fn warm_app_id(
        &mut self,
        app_id: &str,
        icon_index: &DesktopIconIndex,
        icon_cache: &mut IconCache,
    ) {
        if app_id.is_empty() {
            return;
        }
        let size = match self.config.layout_mode {
            SwitcherLayoutMode::Vertical => self.config.vertical_icon_size_px.clamp(32, 128),
            SwitcherLayoutMode::Horizontal => self.config.icon_size_px,
        };
        let key = (app_id.to_ascii_lowercase(), size);
        if self.icon_surfaces.contains_key(&key) {
            return;
        }
        let icon_theme = IconTheme::default();
        if let Some(pb) = icon_cache.pixbuf_for_app(app_id, icon_index, icon_theme.as_ref(), size) {
            if let Some(surf) = pixbuf_to_surface(&pb) {
                self.icon_surfaces.insert(key, surf);
            }
        }
    }

    fn resolve_icon_surface(
        &mut self,
        win: &WindowEntry,
        size: i32,
        icon_index: &DesktopIconIndex,
        icon_cache: &mut IconCache,
        icon_theme: Option<&IconTheme>,
    ) -> Option<cairo::ImageSurface> {
        let key = (win.app_id.to_ascii_lowercase(), size);
        if let Some(surf) = self.icon_surfaces.get(&key) {
            return Some(surf.clone());
        }
        if let Some(pb) = icon_cache.pixbuf_for_app(&win.app_id, icon_index, icon_theme, size) {
            if let Some(surf) = pixbuf_to_surface(&pb) {
                self.icon_surfaces.insert(key, surf.clone());
                return Some(surf);
            }
        }
        if let Some(fb) = self.fallback_surfaces.get(&size) {
            return Some(fb.clone());
        }
        if let Some(theme) = icon_theme {
            if let Ok(Some(pb)) = theme.load_icon(
                "application-x-executable",
                size,
                IconLookupFlags::FORCE_SIZE,
            ) {
                if let Some(surf) = pixbuf_to_surface(&pb) {
                    self.fallback_surfaces.insert(size, surf.clone());
                    return Some(surf);
                }
            }
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub fn present_session(
        ui_rc: &Rc<RefCell<Self>>,
        session: SwitcherSession,
        config: SwitcherConfig,
        theme_mode: ThemeMode,
        icon_index: &DesktopIconIndex,
        icon_cache: &mut IconCache,
        monitor_width: i32,
        monitor_height: i32,
        drag_passthrough: bool,
    ) {
        let mut this = ui_rc.borrow_mut();
        this.cancel_timers();
        this.closing.clear();
        this.dragging_scrollbar = false;
        this.hovered = HoverTarget::None;
        this.hover_anims.clear();
        this.caption_follows_hover = false;
        this.outside_scroll_accum.reset();
        this.inside_scroll_accum.reset();

        if this.theme_mode != theme_mode {
            this.theme_mode = theme_mode;
            this.icon_surfaces.clear();
            this.fallback_surfaces.clear();
            this.probes.refresh(theme_mode);
        }
        this.config = config.clone();
        this.drag_passthrough = drag_passthrough;

        this.open_seq = this.open_seq.wrapping_add(1);
        let open_seq = this.open_seq;

        let scale = gtk::gdk::Display::default()
            .and_then(|d| d.primary_monitor().or_else(|| d.monitor(0)))
            .map(|m| m.scale_factor().max(1))
            .unwrap_or(1);
        this.scale = scale;

        capture::bind_windows(&session.windows);

        let icon_theme = IconTheme::default();
        let mut items = Vec::with_capacity(session.windows.len());
        let capture_targets: Vec<(i64, i32, i32)>;

        match config.layout_mode {
            SwitcherLayoutMode::Vertical => {
                let layout = compute_vertical_layout(
                    &session.windows,
                    monitor_width,
                    monitor_height,
                    &config,
                );
                let icon_size = layout
                    .rows
                    .first()
                    .map(|r| r.icon_size)
                    .unwrap_or(config.vertical_icon_size_px);
                let preview_size = layout
                    .rows
                    .first()
                    .map(|r| r.preview_size)
                    .unwrap_or(icon_size);
                this.scroll_offset = scroll_offset_for_row(&layout, session.selected);
                this.panel_w = layout.panel_width;
                this.panel_h = layout.panel_height;
                capture_targets = session
                    .windows
                    .iter()
                    .map(|w| (w.id, preview_size * scale, preview_size * scale))
                    .collect();
                for win in &session.windows {
                    let icon_surf = this.resolve_icon_surface(
                        win,
                        icon_size,
                        icon_index,
                        icon_cache,
                        icon_theme.as_ref(),
                    );
                    items.push(CachedRowItem {
                        view_id: win.id,
                        icon_surf,
                        title_text: win.display_title().replace(['\r', '\n', '\t'], " "),
                        title_layout: None,
                        title_width_px: 0,
                    });
                }
                this.v_layout = Some(layout);
                this.h_layout = None;
            }
            SwitcherLayoutMode::Horizontal => {
                let layout = compute_strip_layout(&session.windows, monitor_width, &config);
                let icon_size = config.icon_size_px;
                this.scroll_offset = scroll_offset_for_card(&layout, session.selected);
                let (pw, ph) = compute_horizontal_panel_size(&layout, &config, 0);
                this.panel_w = pw;
                this.panel_h = ph;
                capture_targets = session
                    .windows
                    .iter()
                    .zip(layout.cards.iter())
                    .map(|(w, c)| (w.id, c.preview_width * scale, c.preview_height * scale))
                    .collect();
                for win in &session.windows {
                    let icon_surf = this.resolve_icon_surface(
                        win,
                        icon_size,
                        icon_index,
                        icon_cache,
                        icon_theme.as_ref(),
                    );
                    items.push(CachedRowItem {
                        view_id: win.id,
                        icon_surf,
                        title_text: win.display_title().replace(['\r', '\n', '\t'], " "),
                        title_layout: None,
                        title_width_px: 0,
                    });
                }
                this.h_layout = Some(layout);
                this.v_layout = None;
            }
        }

        if let Some(win) = session.selected_window() {
            capture::selection_changed(win.id);
        }
        this.session = Some(session);
        this.items = items;
        this.visible = true;
        this.configured = false;

        let interval_ms = (1000 / config.capture_fps.max(1)).max(16);

        // Backdrop FIRST, then panel ABOVE it on Layer::Overlay.
        if drag_passthrough {
            capture::hide_backdrop();
        } else {
            capture::show_backdrop();
        }
        let pw = this.panel_w;
        let ph = this.panel_h;
        capture::panel_show(pw, ph, scale, drag_passthrough);
        drop(this);

        // Start live preview capture after Frame 1 commits (paced by the 120ms quiet window).
        let d_post = Rc::downgrade(ui_rc);
        glib::idle_add_local_once(move || {
            if let Some(d) = d_post.upgrade() {
                if let Ok(state) = d.try_borrow() {
                    if state.visible && state.open_seq == open_seq {
                        for (view_id, cw, ch) in capture_targets {
                            capture::start_capture(view_id, cw, ch, interval_ms);
                        }
                    }
                }
            }
        });
    }

    pub fn on_configure(&mut self, width: i32, height: i32, scale: i32) {
        if !self.visible {
            return;
        }
        if width > 0 {
            self.panel_w = width;
        }
        if height > 0 {
            self.panel_h = height;
        }
        if scale >= 1 {
            self.scale = scale;
        }
        self.configured = true;
        self.redraw_now();
    }

    pub fn step_active(&mut self, direction: StepDirection, hold_mode: bool) -> (usize, usize) {
        self.caption_follows_hover = false;
        let (count, sel) = if let Some(ref mut sess) = self.session {
            if hold_mode {
                sess.hold_mode = true;
            }
            sess.step(direction);
            (sess.windows.len(), sess.selected)
        } else {
            return (0, 0);
        };
        if let Some(win) = self.session.as_ref().and_then(|s| s.selected_window()) {
            capture::selection_changed(win.id);
        }
        self.scroll_selected_into_view();
        if self.configured {
            self.redraw_now();
        }
        (count, sel)
    }

    pub fn on_frame_ready(&mut self, view_id: i64) {
        if !self.visible || !self.configured {
            return;
        }
        if self.items.iter().any(|it| it.view_id == view_id) {
            self.redraw_now();
        }
    }

    pub fn on_kb_enter(&mut self, alt_held: bool) {
        if !self.visible {
            return;
        }
        let hold_mode = self.session.as_ref().map(|s| s.hold_mode).unwrap_or(false);
        if hold_mode && !alt_held {
            self.commit_and_hide();
            return;
        }
        if self.drag_passthrough {
            self.drag_passthrough = false;
            capture::panel_set_passthrough(false);
        }
    }

    pub fn on_alt_released(&mut self) {
        if !self.visible {
            return;
        }
        if self.is_hold_mode() {
            self.commit_and_hide();
        }
    }

    pub fn handle_key(&mut self, keysym: u32, _keycode: u32, mods: u32) {
        if !self.visible {
            return;
        }
        let shift = (mods & capture::MOD_SHIFT) != 0;
        let alt = (mods & capture::MOD_ALT) != 0;
        let super_held = (mods & capture::MOD_SUPER) != 0;

        if super_held {
            if matches!(keysym, XKB_KEY_TAB | XKB_KEY_ISO_LEFT_TAB) {
                self.switch_to_overview(false, shift);
                return;
            }
            if keysym == XKB_KEY_ESCAPE {
                self.switch_to_overview(true, false);
                return;
            }
        }

        let rtl = gtk::Widget::default_direction() == gtk::TextDirection::Rtl;
        match keysym {
            XKB_KEY_ESCAPE => self.cancel_and_hide(),
            XKB_KEY_RETURN | XKB_KEY_KP_ENTER | XKB_KEY_SPACE => self.commit_and_hide(),
            XKB_KEY_TAB => {
                let dir = if shift {
                    StepDirection::Prev
                } else {
                    StepDirection::Next
                };
                self.step_active(dir, alt);
            }
            XKB_KEY_ISO_LEFT_TAB => {
                self.step_active(StepDirection::Prev, alt);
            }
            XKB_KEY_DOWN | XKB_KEY_KP_DOWN => {
                self.step_active(StepDirection::Next, false);
            }
            XKB_KEY_UP | XKB_KEY_KP_UP => {
                self.step_active(StepDirection::Prev, false);
            }
            XKB_KEY_RIGHT | XKB_KEY_KP_RIGHT => {
                let dir = if rtl && self.mode() == SwitcherLayoutMode::Horizontal {
                    StepDirection::Prev
                } else {
                    StepDirection::Next
                };
                self.step_active(dir, false);
            }
            XKB_KEY_LEFT | XKB_KEY_KP_LEFT => {
                let dir = if rtl && self.mode() == SwitcherLayoutMode::Horizontal {
                    StepDirection::Next
                } else {
                    StepDirection::Prev
                };
                self.step_active(dir, false);
            }
            XKB_KEY_HOME | XKB_KEY_KP_HOME => {
                if let Some(ref mut sess) = self.session {
                    sess.select(0);
                }
                if let Some(win) = self.session.as_ref().and_then(|s| s.selected_window()) {
                    capture::selection_changed(win.id);
                }
                self.scroll_selected_into_view();
                if self.configured {
                    self.redraw_now();
                }
            }
            XKB_KEY_END | XKB_KEY_KP_END => {
                if let Some(ref mut sess) = self.session {
                    let last = sess.windows.len().saturating_sub(1);
                    sess.select(last);
                }
                if let Some(win) = self.session.as_ref().and_then(|s| s.selected_window()) {
                    capture::selection_changed(win.id);
                }
                self.scroll_selected_into_view();
                if self.configured {
                    self.redraw_now();
                }
            }
            XKB_KEY_PAGE_UP | XKB_KEY_KP_PAGE_UP => {
                self.scroll_by(-self.page_step_px());
            }
            XKB_KEY_PAGE_DOWN | XKB_KEY_KP_PAGE_DOWN => {
                self.scroll_by(self.page_step_px());
            }
            XKB_KEY_W_LOWER | XKB_KEY_W_UPPER => {
                if let Some(vid) = self
                    .session
                    .as_ref()
                    .and_then(|s| s.selected_window())
                    .map(|w| w.id)
                {
                    self.close_window_by_id(vid);
                }
            }
            _ => {}
        }
    }

    pub fn handle_fallback_key(&mut self, action: FallbackKeyAction) {
        if !self.visible {
            return;
        }
        match action {
            FallbackKeyAction::AltReleased => self.on_alt_released(),
            FallbackKeyAction::Commit => self.commit_and_hide(),
            FallbackKeyAction::Cancel => self.cancel_and_hide(),
            FallbackKeyAction::Step(dir) => {
                self.step_active(dir, false);
            }
            FallbackKeyAction::SelectFirst => {
                if let Some(ref mut sess) = self.session {
                    sess.select(0);
                }
                self.scroll_selected_into_view();
                if self.configured {
                    self.redraw_now();
                }
            }
            FallbackKeyAction::SelectLast => {
                if let Some(ref mut sess) = self.session {
                    let last = sess.windows.len().saturating_sub(1);
                    sess.select(last);
                }
                self.scroll_selected_into_view();
                if self.configured {
                    self.redraw_now();
                }
            }
            FallbackKeyAction::SwitchToScale { all_workspaces } => {
                self.switch_to_overview(false, all_workspaces);
            }
            FallbackKeyAction::SwitchToExpo => {
                self.switch_to_overview(true, false);
            }
        }
    }

    pub fn handle_pointer_motion(&mut self, x: f64, y: f64) {
        if !self.visible || !self.configured {
            return;
        }
        let geo = self.compute_geometry();
        if self.dragging_scrollbar && geo.needs_scroll {
            let max_scroll = (geo.content_extent - geo.viewport_extent).max(0.0);
            match self.mode() {
                SwitcherLayoutMode::Vertical => {
                    let travel = (geo.scrollbar_track.h - geo.scrollbar_thumb.h).max(1.0);
                    let pos = (y - geo.scrollbar_track.y - self.scrollbar_drag_grab_offset)
                        .clamp(0.0, travel);
                    self.scroll_offset = (pos / travel) * max_scroll;
                }
                SwitcherLayoutMode::Horizontal => {
                    let travel = (geo.scrollbar_track.w - geo.scrollbar_thumb.w).max(1.0);
                    let pos = (x - geo.scrollbar_track.x - self.scrollbar_drag_grab_offset)
                        .clamp(0.0, travel);
                    self.scroll_offset = (pos / travel) * max_scroll;
                }
            }
            self.redraw_now();
            return;
        }

        let next = self.hit_test(&geo, x, y);
        let pointer_cursor = match next {
            HoverTarget::Item(_) | HoverTarget::Scrollbar => true,
            HoverTarget::NavStart => geo.hidden_start > 0,
            HoverTarget::NavEnd => geo.hidden_end > 0,
            HoverTarget::None => false,
        };
        capture::panel_set_cursor_pointer(pointer_cursor);

        if next != self.hovered {
            self.update_hover_target(next);
        }
    }

    pub fn handle_pointer_leave(&mut self) {
        if !self.visible {
            return;
        }
        self.dragging_scrollbar = false;
        capture::panel_set_cursor_pointer(false);
        if self.hovered != HoverTarget::None {
            self.update_hover_target(HoverTarget::None);
        }
    }

    pub fn handle_pointer_button(&mut self, button: u32, pressed: bool, x: f64, y: f64) {
        if !self.visible || !self.configured {
            return;
        }
        if !pressed {
            if button == 1 && self.dragging_scrollbar {
                self.dragging_scrollbar = false;
                self.redraw_now();
            }
            return;
        }
        if button == 3 {
            self.cancel_and_hide();
            return;
        }
        let geo = self.compute_geometry();
        let target = self.hit_test(&geo, x, y);
        match (button, target) {
            (1, HoverTarget::Item(vid)) => {
                if let Some(ref mut sess) = self.session {
                    if let Some(idx) = sess.windows.iter().position(|w| w.id == vid) {
                        sess.select(idx);
                    }
                }
                self.commit_and_hide();
            }
            (2, HoverTarget::Item(vid)) => {
                self.close_window_by_id(vid);
            }
            (1, HoverTarget::NavStart) if geo.hidden_start > 0 => {
                self.scroll_by(-self.page_step_px());
            }
            (1, HoverTarget::NavEnd) if geo.hidden_end > 0 => {
                self.scroll_by(self.page_step_px());
            }
            (1, HoverTarget::Scrollbar) if geo.needs_scroll => {
                self.dragging_scrollbar = true;
                match self.mode() {
                    SwitcherLayoutMode::Vertical => {
                        if geo.scrollbar_thumb.contains(x, y) {
                            self.scrollbar_drag_grab_offset = y - geo.scrollbar_thumb.y;
                        } else {
                            self.scrollbar_drag_grab_offset = geo.scrollbar_thumb.h * 0.5;
                            self.handle_pointer_motion(x, y);
                            return;
                        }
                    }
                    SwitcherLayoutMode::Horizontal => {
                        if geo.scrollbar_thumb.contains(x, y) {
                            self.scrollbar_drag_grab_offset = x - geo.scrollbar_thumb.x;
                        } else {
                            self.scrollbar_drag_grab_offset = geo.scrollbar_thumb.w * 0.5;
                            self.handle_pointer_motion(x, y);
                            return;
                        }
                    }
                }
                self.redraw_now();
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn handle_panel_scroll(
        &mut self,
        dx: f64,
        dy: f64,
        discrete_x: i32,
        discrete_y: i32,
        is_stop: bool,
        _x: f64,
        _y: f64,
    ) {
        if !self.visible {
            return;
        }
        let has_scroll = match self.mode() {
            SwitcherLayoutMode::Vertical => self
                .v_layout
                .as_ref()
                .map(|l| l.needs_scroll)
                .unwrap_or(false),
            SwitcherLayoutMode::Horizontal => self
                .h_layout
                .as_ref()
                .map(|l| l.needs_scroll)
                .unwrap_or(false),
        };
        if !has_scroll {
            self.step_from_scroll(dx, dy, discrete_x, discrete_y, is_stop, true);
            return;
        }
        let step_px = if self.mode() == SwitcherLayoutMode::Vertical {
            92.0
        } else {
            160.0
        };
        let disc = if discrete_y != 0 {
            discrete_y
        } else {
            discrete_x
        };
        if disc != 0 {
            self.scroll_by(f64::from(disc) * step_px);
            return;
        }
        let axis = if dy.abs() > 0.001 { dy } else { dx };
        if axis.abs() > 0.001 {
            self.scroll_by(axis * (step_px * 0.78));
        }
    }

    pub fn handle_backdrop_scroll(
        &mut self,
        dx: f64,
        dy: f64,
        discrete_x: i32,
        discrete_y: i32,
        is_stop: bool,
    ) {
        if !self.visible {
            return;
        }
        self.step_from_scroll(dx, dy, discrete_x, discrete_y, is_stop, false);
    }

    fn step_from_scroll(
        &mut self,
        dx: f64,
        dy: f64,
        discrete_x: i32,
        discrete_y: i32,
        is_stop: bool,
        inside: bool,
    ) {
        let discrete = if discrete_y != 0 {
            discrete_y
        } else {
            discrete_x
        };
        let mut steps_to_apply: Vec<StepDirection> = Vec::new();
        let accum = if inside {
            &mut self.inside_scroll_accum
        } else {
            &mut self.outside_scroll_accum
        };
        if discrete != 0 {
            let dir = if discrete > 0 {
                StepDirection::Next
            } else {
                StepDirection::Prev
            };
            for _ in 0..discrete.unsigned_abs() {
                if let Some(step_dir) = accum.push_discrete(dir, false) {
                    steps_to_apply.push(step_dir);
                }
            }
        } else if let Some((dir, steps)) = accum.push_smooth(dx, dy, is_stop) {
            for _ in 0..steps {
                steps_to_apply.push(dir);
            }
        }
        for dir in steps_to_apply {
            self.step_active(dir, false);
        }
    }

    pub fn cancel_and_hide(&mut self) {
        self.hide_surfaces();
    }

    pub fn destroy(&mut self) {
        self.hide_surfaces();
    }

    fn hide_surfaces(&mut self) {
        self.visible = false;
        self.configured = false;
        self.drag_passthrough = false;
        self.dragging_scrollbar = false;
        self.hovered = HoverTarget::None;
        self.hover_anims.clear();
        self.closing.clear();
        self.cancel_timers();
        capture::stop_all_captures();
        capture::panel_hide();
        capture::hide_backdrop();
        self.session = None;
        self.items.clear();
    }

    fn cancel_timers(&mut self) {
        if let Some(t) = self.hover_timer.take() {
            t.remove();
        }
        if let Some(t) = self.collapse_timer.take() {
            t.remove();
        }
    }

    fn commit_and_hide(&mut self) {
        let target = self
            .session
            .as_ref()
            .and_then(|s| s.selected_window())
            .map(|w| (w.id, w.minimized));
        self.hide_surfaces();
        if let Some((view_id, was_minimized)) = target {
            if let Ok(mut cache) = self.window_cache.try_borrow_mut() {
                if let Some(ref mut c) = *cache {
                    c.promote_view(view_id);
                }
            }
            if let Err(err) =
                self.wf_ipc
                    .borrow_mut()
                    .activate_window(&self.paths, view_id, was_minimized)
            {
                eprintln!("[kanso-switcher] {err}");
            }
        }
    }

    fn switch_to_overview(&mut self, expo: bool, all_workspaces: bool) {
        self.hide_surfaces();
        let res = if expo {
            self.wf_ipc.borrow_mut().activate_expo(&self.paths)
        } else {
            self.wf_ipc
                .borrow_mut()
                .activate_scale(&self.paths, all_workspaces)
        };
        if let Err(err) = res {
            eprintln!("[kanso-switcher] {err}");
        }
    }

    fn close_window_by_id(&mut self, view_id: i64) {
        if !self.visible {
            return;
        }
        match self.wf_ipc.borrow_mut().close_window(&self.paths, view_id) {
            Ok(CloseWindowOutcome::Closed | CloseWindowOutcome::AlreadyGone) => {}
            Err(err) => {
                eprintln!("[kanso-switcher] {err}");
                return;
            }
        }
        capture::stop_capture(view_id);
        if let Ok(mut cache) = self.window_cache.try_borrow_mut() {
            if let Some(ref mut c) = *cache {
                c.remove_view(view_id);
            }
        }

        let geo = self.compute_geometry();
        let closing_rect = geo
            .item_rects
            .iter()
            .find(|(id, _)| *id == view_id)
            .map(|(_, r)| *r);
        let removed_idx = self
            .session
            .as_ref()
            .and_then(|s| s.windows.iter().position(|w| w.id == view_id));

        let Some(idx) = removed_idx else {
            return;
        };

        // Capture a clean snapshot of the closing item before removing it.
        if animations_enabled(&self.probes.frame_probe) {
            if let Some(rect) = closing_rect {
                let w = rect.w.round().max(1.0) as i32;
                let h = rect.h.round().max(1.0) as i32;
                if let Ok(snap) = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h) {
                    if let Ok(cr) = cairo::Context::new(&snap) {
                        self.paint_single_item(&cr, idx, 0.0, 0.0, rect.w, rect.h, false, 0.0);
                    }
                    let extent = match self.mode() {
                        SwitcherLayoutMode::Vertical => h + self.config.vertical_row_spacing_px,
                        SwitcherLayoutMode::Horizontal => w + self.config.card_spacing_px,
                    };
                    self.closing.push(ClosingItem {
                        insert_index: idx,
                        snapshot: snap,
                        initial_extent_px: extent,
                        current_extent_px: extent,
                        opacity: 1.0,
                        started_at: Instant::now(),
                    });
                }
            }
        }

        let remaining = if let Some(ref mut sess) = self.session {
            sess.remove_by_id(view_id);
            sess.windows.len()
        } else {
            0
        };
        self.items.retain(|it| it.view_id != view_id);

        if remaining == 0 {
            self.hide_surfaces();
            return;
        }

        if let Some(win) = self.session.as_ref().and_then(|s| s.selected_window()) {
            capture::selection_changed(win.id);
        }

        // Recompute layout for remaining windows.
        self.recompute_layout_after_close();
        if !self.closing.is_empty() {
            self.ensure_collapse_timer();
        }
        self.redraw_now();
    }

    fn recompute_layout_after_close(&mut self) {
        let Some(ref sess) = self.session else {
            return;
        };
        let mon_w = gtk::gdk::Display::default()
            .and_then(|d| d.primary_monitor().or_else(|| d.monitor(0)))
            .map(|m| m.geometry().width())
            .unwrap_or(1920);
        let mon_h = gtk::gdk::Display::default()
            .and_then(|d| d.primary_monitor().or_else(|| d.monitor(0)))
            .map(|m| m.geometry().height())
            .unwrap_or(1080);
        let closing_extra: i32 = self.closing.iter().map(|c| c.current_extent_px).sum();
        match self.mode() {
            SwitcherLayoutMode::Vertical => {
                let layout = compute_vertical_layout(&sess.windows, mon_w, mon_h, &self.config);
                let new_w = layout.panel_width;
                let new_h = if layout.needs_scroll {
                    layout.panel_height
                } else {
                    let row_h =
                        layout.rows.first().map(|r| r.row_height).unwrap_or(
                            self.config.vertical_icon_size_px + VERTICAL_ROW_PADDING_Y_PX,
                        );
                    let max_vp_h =
                        (layout.max_panel_height - VERTICAL_FRAME_CHROME_Y_NO_SCROLL_PX).max(row_h);
                    animated_viewport_extent(layout.content_height, closing_extra, row_h, max_vp_h)
                        + VERTICAL_FRAME_CHROME_Y_NO_SCROLL_PX
                };
                self.v_layout = Some(layout);
                if new_w != self.panel_w || new_h != self.panel_h {
                    self.panel_w = new_w;
                    self.panel_h = new_h;
                    capture::panel_resize(new_w, new_h, self.drag_passthrough);
                }
            }
            SwitcherLayoutMode::Horizontal => {
                let layout = compute_strip_layout(&sess.windows, mon_w, &self.config);
                let (new_w, new_h) =
                    compute_horizontal_panel_size(&layout, &self.config, closing_extra);
                self.h_layout = Some(layout);
                if new_w != self.panel_w || new_h != self.panel_h {
                    self.panel_w = new_w;
                    self.panel_h = new_h;
                    capture::panel_resize(new_w, new_h, self.drag_passthrough);
                }
            }
        }
        self.clamp_scroll();
    }

    fn ensure_collapse_timer(&mut self) {
        if self.collapse_timer.is_some() {
            return;
        }
        let weak = self.self_weak.clone();
        self.collapse_timer = Some(glib::timeout_add_local(
            Duration::from_millis(16),
            move || {
                let Some(rc) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let Ok(mut state) = rc.try_borrow_mut() else {
                    return glib::ControlFlow::Continue;
                };
                if !state.visible || state.closing.is_empty() {
                    state.collapse_timer = None;
                    return glib::ControlFlow::Break;
                }
                let now = Instant::now();
                let dur_ms = CLOSE_COLLAPSE_DURATION.as_secs_f64() * 1000.0;
                let mut still_running = false;
                for item in &mut state.closing {
                    let elapsed = now.duration_since(item.started_at).as_secs_f64() * 1000.0;
                    let t = (elapsed / dur_ms.max(1.0)).clamp(0.0, 1.0);
                    let frame = sample_close_collapse(item.initial_extent_px, 0.0, t);
                    item.current_extent_px = frame.slot_px;
                    item.opacity = frame.opacity;
                    if !frame.finished {
                        still_running = true;
                    }
                }
                state
                    .closing
                    .retain(|c| c.current_extent_px > 0 && c.opacity > 0.01);
                state.recompute_layout_after_close();
                if state.configured {
                    state.redraw_now();
                }
                if !still_running || state.closing.is_empty() {
                    state.closing.clear();
                    state.collapse_timer = None;
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            },
        ));
    }

    fn update_hover_target(&mut self, next: HoverTarget) {
        self.hovered = next;
        self.caption_follows_hover = matches!(next, HoverTarget::Item(_));
        if !animations_enabled(&self.probes.frame_probe) {
            self.hover_anims.clear();
            if next != HoverTarget::None {
                self.hover_anims.push(HoverAnim {
                    target: next,
                    progress: 1.0,
                    last_tick: Instant::now(),
                });
            }
            if self.configured {
                self.redraw_now();
            }
            return;
        }

        let now = Instant::now();
        if next != HoverTarget::None && !self.hover_anims.iter().any(|h| h.target == next) {
            self.hover_anims.push(HoverAnim {
                target: next,
                progress: 0.0,
                last_tick: now,
            });
        }
        if self.hover_timer.is_none() {
            let weak = self.self_weak.clone();
            self.hover_timer = Some(glib::timeout_add_local(
                Duration::from_millis(16),
                move || {
                    let Some(rc) = weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    let Ok(mut state) = rc.try_borrow_mut() else {
                        return glib::ControlFlow::Continue;
                    };
                    if !state.visible || state.hover_anims.is_empty() {
                        state.hover_timer = None;
                        return glib::ControlFlow::Break;
                    }
                    let now = Instant::now();
                    let active = state.hovered;
                    let mut any_moving = false;
                    for anim in &mut state.hover_anims {
                        let dt = now.duration_since(anim.last_tick).as_secs_f64() * 1000.0;
                        anim.last_tick = now;
                        let step = (dt / HOVER_FADE_MS).clamp(0.0, 1.0);
                        if anim.target == active {
                            anim.progress = (anim.progress + step).min(1.0);
                            if anim.progress < 1.0 {
                                any_moving = true;
                            }
                        } else {
                            anim.progress = (anim.progress - step).max(0.0);
                            if anim.progress > 0.0 {
                                any_moving = true;
                            }
                        }
                    }
                    state
                        .hover_anims
                        .retain(|a| a.progress > 0.001 || a.target == active);
                    if state.configured {
                        state.redraw_now();
                    }
                    if !any_moving {
                        state.hover_timer = None;
                        return glib::ControlFlow::Break;
                    }
                    glib::ControlFlow::Continue
                },
            ));
        }
        if self.configured {
            self.redraw_now();
        }
    }

    fn hover_alpha(&self, target: HoverTarget) -> f64 {
        self.hover_anims
            .iter()
            .find(|a| a.target == target)
            .map(|a| a.progress)
            .unwrap_or(if self.hovered == target { 1.0 } else { 0.0 })
    }

    fn page_step_px(&self) -> f64 {
        match self.mode() {
            SwitcherLayoutMode::Vertical => {
                if let Some(ref l) = self.v_layout {
                    let row_step = f64::from(
                        l.rows.first().map(|r| r.row_height).unwrap_or(
                            self.config.vertical_icon_size_px + VERTICAL_ROW_PADDING_Y_PX,
                        ) + self.config.vertical_row_spacing_px,
                    );
                    (f64::from(l.viewport_height) * 0.65).max(row_step)
                } else {
                    240.0
                }
            }
            SwitcherLayoutMode::Horizontal => {
                if let Some(ref l) = self.h_layout {
                    (f64::from(l.viewport_width) * 0.65).max(200.0)
                } else {
                    300.0
                }
            }
        }
    }

    fn scroll_by(&mut self, delta: f64) {
        if !self.visible || delta.abs() <= 0.01 {
            return;
        }
        self.scroll_offset += delta;
        self.clamp_scroll();
        if self.configured {
            self.redraw_now();
        }
    }

    fn clamp_scroll(&mut self) {
        let max_scroll = match self.mode() {
            SwitcherLayoutMode::Vertical => self
                .v_layout
                .as_ref()
                .filter(|l| l.needs_scroll)
                .map(|l| f64::from((l.content_height - l.viewport_height).max(0)))
                .unwrap_or(0.0),
            SwitcherLayoutMode::Horizontal => self
                .h_layout
                .as_ref()
                .filter(|l| l.needs_scroll)
                .map(|l| f64::from((l.content_width - l.viewport_width).max(0)))
                .unwrap_or(0.0),
        };
        self.scroll_offset = self.scroll_offset.clamp(0.0, max_scroll);
    }

    fn scroll_selected_into_view(&mut self) {
        let Some(ref sess) = self.session else {
            return;
        };
        let sel = sess.selected;
        match self.mode() {
            SwitcherLayoutMode::Vertical => {
                if let Some(ref layout) = self.v_layout {
                    self.scroll_offset = scroll_offset_for_row(layout, sel);
                }
            }
            SwitcherLayoutMode::Horizontal => {
                if let Some(ref layout) = self.h_layout {
                    self.scroll_offset = scroll_offset_for_card(layout, sel);
                }
            }
        }
    }

    fn compute_geometry(&self) -> ComputedGeometry {
        let rtl = gtk::Widget::default_direction() == gtk::TextDirection::Rtl;
        let pw = self.panel_w.max(1);
        let ph = self.panel_h.max(1);
        let empty = Rect {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        };

        match self.mode() {
            SwitcherLayoutMode::Vertical => {
                let Some(ref layout) = self.v_layout else {
                    return ComputedGeometry {
                        panel_w: pw,
                        panel_h: ph,
                        viewport: empty,
                        nav_start: empty,
                        nav_end: empty,
                        scrollbar_track: empty,
                        scrollbar_thumb: empty,
                        caption: empty,
                        needs_scroll: false,
                        content_extent: 0.0,
                        viewport_extent: 0.0,
                        hidden_start: 0,
                        hidden_end: 0,
                        item_rects: Vec::new(),
                        rtl,
                    };
                };
                let needs_scroll = layout.needs_scroll;
                let vp_w = f64::from(layout.viewport_width);
                let (vp_x, vp_y, vp_h, nav_start, nav_end, sb_track) = if needs_scroll {
                    let vx = if rtl {
                        1.0 + f64::from(V_SCROLLBAR_GUTTER)
                    } else {
                        13.0
                    };
                    let top_nav = Rect {
                        x: vx,
                        y: 9.0,
                        w: vp_w,
                        h: f64::from(V_NAV_BAR_H),
                    };
                    let vy = 9.0 + f64::from(V_NAV_BAR_H + VERTICAL_NAV_GAP_PX);
                    let vh =
                        (f64::from(ph) - 18.0 - f64::from((V_NAV_BAR_H + VERTICAL_NAV_GAP_PX) * 2))
                            .max(1.0);
                    let bot_nav = Rect {
                        x: vx,
                        y: vy + vh + f64::from(VERTICAL_NAV_GAP_PX),
                        w: vp_w,
                        h: f64::from(V_NAV_BAR_H),
                    };
                    let track_x = if rtl { 1.0 } else { vx + vp_w };
                    let track = Rect {
                        x: track_x,
                        y: vy,
                        w: f64::from(V_SCROLLBAR_GUTTER),
                        h: vh,
                    };
                    (vx, vy, vh, top_nav, bot_nav, track)
                } else {
                    let vy = 13.0;
                    let vh = (f64::from(ph) - 26.0).max(1.0);
                    (13.0, vy, vh, empty, empty, empty)
                };

                let closing_extra: i32 = self.closing.iter().map(|c| c.current_extent_px).sum();
                let content_h = f64::from(layout.content_height + closing_extra).max(vp_h);
                let mut intervals = Vec::with_capacity(layout.rows.len());
                let mut item_rects = Vec::with_capacity(layout.rows.len());

                let mut extra_y = 0.0;
                for (idx, row) in layout.rows.iter().enumerate() {
                    for c in &self.closing {
                        if c.insert_index == idx {
                            extra_y += f64::from(c.current_extent_px);
                        }
                    }
                    let top = f64::from(row.y_offset) + extra_y;
                    let h = f64::from(row.row_height);
                    intervals.push((top, top + h));
                    if let Some(it) = self.items.get(idx) {
                        item_rects.push((
                            it.view_id,
                            Rect {
                                x: vp_x,
                                y: vp_y + top - self.scroll_offset,
                                w: vp_w,
                                h,
                            },
                        ));
                    }
                }

                let (hidden_start, hidden_end) = if needs_scroll {
                    compute_vertical_overflow_counts(
                        &intervals,
                        self.scroll_offset,
                        vp_h,
                        content_h,
                    )
                } else {
                    (0, 0)
                };

                let sb_thumb = if needs_scroll && content_h > vp_h + 0.5 {
                    let ratio = (vp_h / content_h).clamp(0.08, 1.0);
                    let thumb_h = (sb_track.h * ratio).max(24.0).min(sb_track.h);
                    let max_scroll = (content_h - vp_h).max(1.0);
                    let frac = (self.scroll_offset / max_scroll).clamp(0.0, 1.0);
                    let thumb_y = sb_track.y + frac * (sb_track.h - thumb_h);
                    Rect {
                        x: sb_track.x + (sb_track.w - 4.0) * 0.5,
                        y: thumb_y,
                        w: 4.0,
                        h: thumb_h,
                    }
                } else {
                    empty
                };

                ComputedGeometry {
                    panel_w: pw,
                    panel_h: ph,
                    viewport: Rect {
                        x: vp_x,
                        y: vp_y,
                        w: vp_w,
                        h: vp_h,
                    },
                    nav_start,
                    nav_end,
                    scrollbar_track: sb_track,
                    scrollbar_thumb: sb_thumb,
                    caption: empty,
                    needs_scroll,
                    content_extent: content_h,
                    viewport_extent: vp_h,
                    hidden_start,
                    hidden_end,
                    item_rects,
                    rtl,
                }
            }
            SwitcherLayoutMode::Horizontal => {
                let Some(ref layout) = self.h_layout else {
                    return ComputedGeometry {
                        panel_w: pw,
                        panel_h: ph,
                        viewport: empty,
                        nav_start: empty,
                        nav_end: empty,
                        scrollbar_track: empty,
                        scrollbar_thumb: empty,
                        caption: empty,
                        needs_scroll: false,
                        content_extent: 0.0,
                        viewport_extent: 0.0,
                        hidden_start: 0,
                        hidden_end: 0,
                        item_rects: Vec::new(),
                        rtl,
                    };
                };
                let needs_scroll = layout.needs_scroll;
                let card_h =
                    f64::from(self.config.preview_height_px + self.config.icon_size_px + 34);
                let top_pad = 17.0;
                let side_pad = 19.0;
                let (vp_x, vp_w, nav_start, nav_end, sb_track) = if needs_scroll {
                    let nav_y = top_pad + (card_h - f64::from(H_NAV_BTN_H)) * 0.5;
                    let left_btn = Rect {
                        x: side_pad,
                        y: nav_y,
                        w: f64::from(H_NAV_BTN_W),
                        h: f64::from(H_NAV_BTN_H),
                    };
                    let vx = side_pad + f64::from(H_NAV_BTN_W + H_NAV_GAP);
                    let vw = f64::from(layout.viewport_width);
                    let right_btn = Rect {
                        x: vx + vw + f64::from(H_NAV_GAP),
                        y: nav_y,
                        w: f64::from(H_NAV_BTN_W),
                        h: f64::from(H_NAV_BTN_H),
                    };
                    let track = Rect {
                        x: vx,
                        y: top_pad + card_h + 2.0,
                        w: vw,
                        h: f64::from(H_SCROLLBAR_H),
                    };
                    (vx, vw, left_btn, right_btn, track)
                } else {
                    let vw = (f64::from(pw) - side_pad * 2.0).max(1.0);
                    (side_pad, vw, empty, empty, empty)
                };

                let closing_extra: i32 = self.closing.iter().map(|c| c.current_extent_px).sum();
                let content_w = f64::from(layout.content_width + closing_extra).max(vp_w);
                let mut intervals = Vec::with_capacity(layout.cards.len());
                let mut item_rects = Vec::with_capacity(layout.cards.len());
                let mut extra_x = 0.0;
                for (idx, card) in layout.cards.iter().enumerate() {
                    for c in &self.closing {
                        if c.insert_index == idx {
                            extra_x += f64::from(c.current_extent_px);
                        }
                    }
                    let left = f64::from(card.x_offset) + extra_x;
                    let w = f64::from(card.card_width);
                    intervals.push((left, left + w));
                    if let Some(it) = self.items.get(idx) {
                        let screen_x = if rtl {
                            vp_x + vp_w - (left + w - self.scroll_offset)
                        } else {
                            vp_x + left - self.scroll_offset
                        };
                        item_rects.push((
                            it.view_id,
                            Rect {
                                x: screen_x,
                                y: top_pad,
                                w,
                                h: card_h,
                            },
                        ));
                    }
                }

                let (hidden_start, hidden_end) = if needs_scroll {
                    compute_overflow_counts(&intervals, self.scroll_offset, vp_w, content_w)
                } else {
                    (0, 0)
                };

                let sb_thumb = if needs_scroll && content_w > vp_w + 0.5 {
                    let ratio = (vp_w / content_w).clamp(0.08, 1.0);
                    let thumb_w = (sb_track.w * ratio).max(28.0).min(sb_track.w);
                    let max_scroll = (content_w - vp_w).max(1.0);
                    let frac = (self.scroll_offset / max_scroll).clamp(0.0, 1.0);
                    let thumb_x = sb_track.x + frac * (sb_track.w - thumb_w);
                    Rect {
                        x: thumb_x,
                        y: sb_track.y + (sb_track.h - 4.0) * 0.5,
                        w: thumb_w,
                        h: 4.0,
                    }
                } else {
                    empty
                };

                let caption = if self.config.show_selected_title {
                    let cap_y = top_pad
                        + card_h
                        + if needs_scroll {
                            f64::from(H_SCROLLBAR_H)
                        } else {
                            0.0
                        };
                    Rect {
                        x: side_pad,
                        y: cap_y,
                        w: (f64::from(pw) - side_pad * 2.0).max(1.0),
                        h: (f64::from(ph) - cap_y).max(0.0),
                    }
                } else {
                    empty
                };

                ComputedGeometry {
                    panel_w: pw,
                    panel_h: ph,
                    viewport: Rect {
                        x: vp_x,
                        y: top_pad,
                        w: vp_w,
                        h: card_h,
                    },
                    nav_start,
                    nav_end,
                    scrollbar_track: sb_track,
                    scrollbar_thumb: sb_thumb,
                    caption,
                    needs_scroll,
                    content_extent: content_w,
                    viewport_extent: vp_w,
                    hidden_start,
                    hidden_end,
                    item_rects,
                    rtl,
                }
            }
        }
    }

    fn hit_test(&self, geo: &ComputedGeometry, x: f64, y: f64) -> HoverTarget {
        if geo.needs_scroll {
            if geo.nav_start.contains(x, y) {
                return HoverTarget::NavStart;
            }
            if geo.nav_end.contains(x, y) {
                return HoverTarget::NavEnd;
            }
            if geo.scrollbar_track.contains(x, y) {
                return HoverTarget::Scrollbar;
            }
        }
        if geo.viewport.contains(x, y) {
            for &(vid, ref rect) in &geo.item_rects {
                if rect.contains(x, y) {
                    return HoverTarget::Item(vid);
                }
            }
        }
        HoverTarget::None
    }

    fn redraw_now(&mut self) {
        if !self.visible || !self.configured || self.panel_w <= 0 || self.panel_h <= 0 {
            return;
        }
        let geo = self.compute_geometry();
        let w = geo.panel_w;
        let h = geo.panel_h;
        let scale = self.scale;

        // Ensure cached Pango layouts are prepared before borrowing self immutably inside draw.
        self.ensure_title_layouts(&geo);

        capture::panel_draw(w, h, scale, None, |cr| {
            self.paint_all(cr, &geo);
        });
    }

    fn ensure_title_layouts(&mut self, geo: &ComputedGeometry) {
        if self.mode() != SwitcherLayoutMode::Vertical {
            return;
        }
        let Some(ref layout) = self.v_layout else {
            return;
        };
        let icon_size = layout
            .rows
            .first()
            .map(|r| r.icon_size)
            .unwrap_or(self.config.vertical_icon_size_px);
        let preview_size = layout
            .rows
            .first()
            .map(|r| r.preview_size)
            .unwrap_or(icon_size);
        let title_w =
            (geo.viewport.w as i32 - (11 + icon_size + 12 + preview_size + 14 + 11)).max(40);
        for item in &mut self.items {
            if item.title_layout.is_none() || item.title_width_px != title_w {
                let pl = self
                    .probes
                    .v_title_probe
                    .create_pango_layout(Some(&item.title_text));
                pl.set_ellipsize(gtk::pango::EllipsizeMode::End);
                pl.set_single_paragraph_mode(true);
                pl.set_width(title_w * gtk::pango::SCALE);
                pl.set_alignment(if geo.rtl {
                    gtk::pango::Alignment::Right
                } else {
                    gtk::pango::Alignment::Left
                });
                item.title_layout = Some(pl);
                item.title_width_px = title_w;
            }
        }
    }

    fn paint_all(&self, cr: &cairo::Context, geo: &ComputedGeometry) {
        let w = f64::from(geo.panel_w);
        let h = f64::from(geo.panel_h);
        let p = &self.probes.palette;

        // 1. Clear surface to full transparency.
        cr.save().ok();
        cr.set_operator(Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = cr.paint();
        cr.restore().ok();

        // 2. Rounded Acrylic outer frame + 2px top bevel + 1px outline.
        cr.save().ok();
        cairo_rounded_rect(cr, 0.5, 0.5, w - 1.0, h - 1.0, 20.0);
        p.bg_popover.set_source(cr);
        let _ = cr.fill_preserve();
        cr.save().ok();
        cr.clip();
        p.top_bevel.set_source(cr);
        cr.rectangle(0.0, 1.0, w, 2.0);
        let _ = cr.fill();
        cr.restore().ok();
        p.shell_outline.set_source(cr);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
        cr.restore().ok();

        // 3. Overflow navigation buttons (top/bottom or left/right).
        if geo.needs_scroll {
            match self.mode() {
                SwitcherLayoutMode::Vertical => {
                    self.paint_nav_button(
                        cr,
                        &geo.nav_start,
                        self.probes.nav_up.as_ref(),
                        geo.hidden_start,
                        self.hover_alpha(HoverTarget::NavStart),
                        true,
                        false,
                    );
                    self.paint_nav_button(
                        cr,
                        &geo.nav_end,
                        self.probes.nav_down.as_ref(),
                        geo.hidden_end,
                        self.hover_alpha(HoverTarget::NavEnd),
                        true,
                        false,
                    );
                }
                SwitcherLayoutMode::Horizontal => {
                    self.paint_nav_button(
                        cr,
                        &geo.nav_start,
                        self.probes.nav_left.as_ref(),
                        geo.hidden_start,
                        self.hover_alpha(HoverTarget::NavStart),
                        false,
                        false,
                    );
                    self.paint_nav_button(
                        cr,
                        &geo.nav_end,
                        self.probes.nav_right.as_ref(),
                        geo.hidden_end,
                        self.hover_alpha(HoverTarget::NavEnd),
                        false,
                        true,
                    );
                }
            }
        }

        // 4. Viewport items + fast strip-only edge fade gradients.
        self.paint_viewport_items(cr, geo);

        // 5. Scrollbar thumb.
        if geo.needs_scroll && geo.scrollbar_thumb.w > 0.0 && geo.scrollbar_thumb.h > 0.0 {
            let color = if self.dragging_scrollbar {
                p.thumb_active
            } else if self.hovered == HoverTarget::Scrollbar {
                p.thumb_hover
            } else {
                p.thumb
            };
            cr.save().ok();
            let r = geo.scrollbar_thumb.w.min(geo.scrollbar_thumb.h) * 0.5;
            cairo_rounded_rect(
                cr,
                geo.scrollbar_thumb.x,
                geo.scrollbar_thumb.y,
                geo.scrollbar_thumb.w,
                geo.scrollbar_thumb.h,
                r,
            );
            color.set_source(cr);
            let _ = cr.fill();
            cr.restore().ok();
        }

        // 6. Horizontal centered title caption.
        if self.mode() == SwitcherLayoutMode::Horizontal
            && self.config.show_selected_title
            && geo.caption.h > 4.0
        {
            self.paint_horizontal_caption(cr, geo);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_nav_button(
        &self,
        cr: &cairo::Context,
        rect: &Rect,
        icon: Option<&cairo::ImageSurface>,
        count: usize,
        hover_a: f64,
        vertical: bool,
        count_first: bool,
    ) {
        if count == 0 || rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let p = &self.probes.palette;
        if hover_a > 0.001 {
            cr.save().ok();
            cairo_rounded_rect(cr, rect.x, rect.y, rect.w, rect.h, 8.0);
            p.hover.with_alpha_mul(hover_a).set_source(cr);
            let _ = cr.fill();
            cr.restore().ok();
        }
        let text = count.to_string();
        let probe = if vertical {
            &self.probes.v_count_probe
        } else {
            &self.probes.h_count_probe
        };
        let layout = probe.create_pango_layout(Some(&text));
        let (_, log) = layout.pixel_extents();
        let tw = f64::from(log.width());
        let th = f64::from(log.height());
        let iw = icon.map(|s| f64::from(s.width())).unwrap_or(0.0);
        let ih = icon.map(|s| f64::from(s.height())).unwrap_or(0.0);
        let gap = if vertical { 8.0 } else { 6.0 };
        let total_w = iw + gap + tw;
        let start_x = rect.x + (rect.w - total_w) * 0.5;

        let (ix, tx) = if count_first {
            (start_x + tw + gap, start_x)
        } else {
            (start_x, start_x + iw + gap)
        };
        if let Some(surf) = icon {
            cr.save().ok();
            let _ = cr.set_source_surface(surf, ix.round(), (rect.y + (rect.h - ih) * 0.5).round());
            let _ = cr.paint();
            cr.restore().ok();
        }
        cr.save().ok();
        let ty = (rect.y + (rect.h - th) * 0.5).round();
        gtk::render_layout(&probe.style_context(), cr, tx.round(), ty, &layout);
        cr.restore().ok();
    }

    fn paint_viewport_items(&self, cr: &cairo::Context, geo: &ComputedGeometry) {
        let vp = geo.viewport;
        let do_start = geo.hidden_start > 0;
        let do_end = geo.hidden_end > 0;
        let is_vert = self.mode() == SwitcherLayoutMode::Vertical;
        let fade_px = if is_vert {
            76.0_f64.min(vp.h * 0.24)
        } else {
            76.0_f64.min(vp.w * 0.24)
        };
        let edge_clear_px = 6.0_f64.min(fade_px * 0.25);

        // Draw un-faded middle directly onto the target SHM buffer (zero push_group!).
        let mid = if is_vert {
            let y0 = vp.y + if do_start { fade_px } else { 0.0 };
            let y1 = vp.y + vp.h - if do_end { fade_px } else { 0.0 };
            Rect {
                x: vp.x,
                y: y0,
                w: vp.w,
                h: (y1 - y0).max(0.0),
            }
        } else {
            let x0 = vp.x + if do_start { fade_px } else { 0.0 };
            let x1 = vp.x + vp.w - if do_end { fade_px } else { 0.0 };
            Rect {
                x: x0,
                y: vp.y,
                w: (x1 - x0).max(0.0),
                h: vp.h,
            }
        };

        if mid.w > 0.0 && mid.h > 0.0 {
            cr.save().ok();
            cr.rectangle(mid.x, mid.y, mid.w, mid.h);
            cr.clip();
            self.paint_visible_items_clipped(cr, geo, &mid);
            cr.restore().ok();
        }

        // Only allocate a tiny 76px offscreen group for active fade edge strips!
        if do_start {
            let strip = if is_vert {
                Rect {
                    x: vp.x,
                    y: vp.y,
                    w: vp.w,
                    h: fade_px,
                }
            } else {
                Rect {
                    x: vp.x,
                    y: vp.y,
                    w: fade_px,
                    h: vp.h,
                }
            };
            cr.save().ok();
            cr.rectangle(strip.x, strip.y, strip.w, strip.h);
            cr.clip();
            cr.push_group();
            self.paint_visible_items_clipped(cr, geo, &strip);
            let _ = cr.pop_group_to_source();
            let grad = if is_vert {
                cairo::LinearGradient::new(0.0, strip.y, 0.0, strip.y + strip.h)
            } else {
                cairo::LinearGradient::new(strip.x, 0.0, strip.x + strip.w, 0.0)
            };
            grad.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
            grad.add_color_stop_rgba(
                (edge_clear_px / fade_px).clamp(0.0, 0.4),
                0.0,
                0.0,
                0.0,
                0.0,
            );
            grad.add_color_stop_rgba(0.55, 0.0, 0.0, 0.0, 0.55);
            grad.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 1.0);
            let _ = cr.mask(&grad);
            cr.restore().ok();
        }

        if do_end {
            let strip = if is_vert {
                Rect {
                    x: vp.x,
                    y: vp.y + vp.h - fade_px,
                    w: vp.w,
                    h: fade_px,
                }
            } else {
                Rect {
                    x: vp.x + vp.w - fade_px,
                    y: vp.y,
                    w: fade_px,
                    h: vp.h,
                }
            };
            cr.save().ok();
            cr.rectangle(strip.x, strip.y, strip.w, strip.h);
            cr.clip();
            cr.push_group();
            self.paint_visible_items_clipped(cr, geo, &strip);
            let _ = cr.pop_group_to_source();
            let grad = if is_vert {
                cairo::LinearGradient::new(0.0, strip.y, 0.0, strip.y + strip.h)
            } else {
                cairo::LinearGradient::new(strip.x, 0.0, strip.x + strip.w, 0.0)
            };
            grad.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 1.0);
            grad.add_color_stop_rgba(0.45, 0.0, 0.0, 0.0, 0.55);
            grad.add_color_stop_rgba(
                (1.0 - edge_clear_px / fade_px).clamp(0.6, 1.0),
                0.0,
                0.0,
                0.0,
                0.0,
            );
            grad.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
            let _ = cr.mask(&grad);
            cr.restore().ok();
        }
    }

    fn paint_visible_items_clipped(
        &self,
        cr: &cairo::Context,
        geo: &ComputedGeometry,
        clip: &Rect,
    ) {
        let sel = self.session.as_ref().map(|s| s.selected).unwrap_or(0);
        for (idx, &(vid, ref rect)) in geo.item_rects.iter().enumerate() {
            if rect.x + rect.w <= clip.x
                || rect.x >= clip.x + clip.w
                || rect.y + rect.h <= clip.y
                || rect.y >= clip.y + clip.h
            {
                continue;
            }
            let is_selected = idx == sel;
            let hover_a = self.hover_alpha(HoverTarget::Item(vid));
            self.paint_single_item(
                cr,
                idx,
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                is_selected,
                hover_a,
            );
        }

        // Paint any collapsing middle-clicked items.
        if !self.closing.is_empty() {
            self.paint_closing_items(cr, geo);
        }
    }

    fn paint_closing_items(&self, cr: &cairo::Context, geo: &ComputedGeometry) {
        for c in &self.closing {
            if c.current_extent_px <= 0 || c.opacity <= 0.01 {
                continue;
            }
            let pos = if c.insert_index < geo.item_rects.len() {
                let r = geo.item_rects[c.insert_index].1;
                match self.mode() {
                    SwitcherLayoutMode::Vertical => (
                        geo.viewport.x,
                        r.y - f64::from(c.current_extent_px),
                        geo.viewport.w,
                        f64::from(c.current_extent_px),
                    ),
                    SwitcherLayoutMode::Horizontal => (
                        r.x - f64::from(c.current_extent_px),
                        geo.viewport.y,
                        f64::from(c.current_extent_px),
                        geo.viewport.h,
                    ),
                }
            } else if let Some((_, last)) = geo.item_rects.last() {
                match self.mode() {
                    SwitcherLayoutMode::Vertical => (
                        geo.viewport.x,
                        last.y + last.h + f64::from(self.config.vertical_row_spacing_px),
                        geo.viewport.w,
                        f64::from(c.current_extent_px),
                    ),
                    SwitcherLayoutMode::Horizontal => (
                        last.x + last.w + f64::from(self.config.card_spacing_px),
                        geo.viewport.y,
                        f64::from(c.current_extent_px),
                        geo.viewport.h,
                    ),
                }
            } else {
                continue;
            };
            let (x, y, w, h) = pos;
            cr.save().ok();
            cr.rectangle(x, y, w, h);
            cr.clip();
            match self.mode() {
                SwitcherLayoutMode::Vertical => {
                    let dy = collapse_content_offset(f64::from(c.snapshot.height()), h, 0.0);
                    let _ = cr.set_source_surface(&c.snapshot, x, y + dy);
                }
                SwitcherLayoutMode::Horizontal => {
                    let dx = collapse_content_offset(f64::from(c.snapshot.width()), w, 0.0);
                    let _ = cr.set_source_surface(&c.snapshot, x + dx, y);
                }
            }
            let _ = cr.paint_with_alpha(c.opacity);
            cr.restore().ok();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_single_item(
        &self,
        cr: &cairo::Context,
        idx: usize,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        is_selected: bool,
        hover_a: f64,
    ) {
        let Some(sess) = self.session.as_ref() else {
            return;
        };
        let Some(win) = sess.windows.get(idx) else {
            return;
        };
        let Some(item) = self.items.get(idx) else {
            return;
        };
        let p = &self.probes.palette;
        let rtl = gtk::Widget::default_direction() == gtk::TextDirection::Rtl;

        // Selection / hover rounded fill (12px radius).
        if is_selected || hover_a > 0.001 {
            cr.save().ok();
            cairo_rounded_rect(cr, x, y, w, h, 12.0);
            if is_selected && hover_a > 0.001 {
                let c = Color4 {
                    r: p.active.r + (p.accent_hover.r - p.active.r) * hover_a,
                    g: p.active.g + (p.accent_hover.g - p.active.g) * hover_a,
                    b: p.active.b + (p.accent_hover.b - p.active.b) * hover_a,
                    a: p.active.a + (p.accent_hover.a - p.active.a) * hover_a,
                };
                c.set_source(cr);
            } else if is_selected {
                p.active.set_source(cr);
            } else {
                p.hover.with_alpha_mul(hover_a).set_source(cr);
            }
            let _ = cr.fill();
            cr.restore().ok();
        }

        let item_alpha = if win.minimized { 0.76 } else { 1.0 };

        match self.mode() {
            SwitcherLayoutMode::Vertical => {
                let row_geo = self
                    .v_layout
                    .as_ref()
                    .and_then(|l| l.rows.get(idx))
                    .copied();
                let icon_sz = f64::from(
                    row_geo
                        .map(|r| r.icon_size)
                        .unwrap_or(self.config.vertical_icon_size_px),
                );
                let prev_sz = f64::from(row_geo.map(|r| r.preview_size).unwrap_or(icon_sz as i32));
                let radius = f64::from(
                    self.config
                        .preview_corner_radius_px
                        .clamp(0, (prev_sz as i32) / 2),
                );
                let pad_x = 11.0;
                let iy = y + (h - icon_sz) * 0.5;
                let py = y + (h - prev_sz) * 0.5;

                let (ix, px, tx) = if rtl {
                    let ix = x + w - pad_x - icon_sz;
                    let px = ix - 12.0 - prev_sz;
                    let tx = x + pad_x;
                    (ix, px, tx)
                } else {
                    let ix = x + pad_x;
                    let px = ix + icon_sz + 12.0;
                    let tx = px + prev_sz + 14.0;
                    (ix, px, tx)
                };

                // 1. App icon.
                if let Some(ref icon_surf) = item.icon_surf {
                    cr.save().ok();
                    let _ = cr.set_source_surface(icon_surf, ix.round(), iy.round());
                    if item_alpha < 0.999 {
                        let _ = cr.paint_with_alpha(item_alpha);
                    } else {
                        let _ = cr.paint();
                    }
                    cr.restore().ok();
                }

                // 2. Rounded live preview (or placeholder).
                self.paint_preview(cr, win.id, px, py, prev_sz, prev_sz, radius, item_alpha);

                // 3. Locked-baseline title text.
                if let Some(ref pl) = item.title_layout {
                    let (ref_h, ref_base) = self.probes.v_title_ref;
                    let base_y = vertical_title_baseline(h, ref_h, ref_base);
                    let layout_base = f64::from(pl.baseline()) / f64::from(gtk::pango::SCALE);
                    let ty = y + (base_y - layout_base).round();
                    cr.save().ok();
                    if item_alpha < 0.999 {
                        cr.push_group();
                        gtk::render_layout(
                            &self.probes.v_title_probe.style_context(),
                            cr,
                            tx.round(),
                            ty,
                            pl,
                        );
                        let _ = cr.pop_group_to_source();
                        let _ = cr.paint_with_alpha(item_alpha);
                    } else {
                        gtk::render_layout(
                            &self.probes.v_title_probe.style_context(),
                            cr,
                            tx.round(),
                            ty,
                            pl,
                        );
                    }
                    cr.restore().ok();
                }
            }
            SwitcherLayoutMode::Horizontal => {
                let card = self
                    .h_layout
                    .as_ref()
                    .and_then(|l| l.cards.get(idx))
                    .copied();
                let pw = f64::from(
                    card.map(|c| c.preview_width)
                        .unwrap_or(self.config.preview_width_px),
                );
                let ph = f64::from(
                    card.map(|c| c.preview_height)
                        .unwrap_or(self.config.preview_height_px),
                );
                let radius = f64::from(
                    self.config
                        .preview_corner_radius_px
                        .clamp(0, (ph as i32) / 2),
                );
                let px = x + (w - pw) * 0.5;
                let py = y + 9.0;
                self.paint_preview(cr, win.id, px, py, pw, ph, radius, 1.0);

                if let Some(ref icon_surf) = item.icon_surf {
                    let iw = f64::from(icon_surf.width());
                    let ix = x + (w - iw) * 0.5;
                    let iy = py + ph + 10.0;
                    cr.save().ok();
                    let _ = cr.set_source_surface(icon_surf, ix.round(), iy.round());
                    if item_alpha < 0.999 {
                        let _ = cr.paint_with_alpha(item_alpha);
                    } else {
                        let _ = cr.paint();
                    }
                    cr.restore().ok();
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_preview(
        &self,
        cr: &cairo::Context,
        view_id: i64,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        radius: f64,
        alpha: f64,
    ) {
        cr.save().ok();
        cairo_rounded_rect(cr, x, y, w, h, radius);
        cr.clip();
        if let Some(thumb) = capture::get_cached_thumb(view_id) {
            let tw = f64::from(thumb.width()).max(1.0);
            let th = f64::from(thumb.height()).max(1.0);
            let scale = (w / tw).max(h / th);
            let dw = tw * scale;
            let dh = th * scale;
            let ox = x + (w - dw) * 0.5;
            let oy = y + (h - dh) * 0.5;
            cr.translate(ox, oy);
            cr.scale(scale, scale);
            let _ = cr.set_source_surface(&thumb, 0.0, 0.0);
            cr.source().set_filter(cairo::Filter::Bilinear);
            if alpha < 0.999 {
                let _ = cr.paint_with_alpha(alpha);
            } else {
                let _ = cr.paint();
            }
        } else {
            self.probes
                .palette
                .preview_placeholder
                .with_alpha_mul(alpha)
                .set_source(cr);
            let _ = cr.paint();
        }
        cr.restore().ok();
    }

    fn paint_horizontal_caption(&self, cr: &cairo::Context, geo: &ComputedGeometry) {
        let Some(ref sess) = self.session else {
            return;
        };
        let target = if self.caption_follows_hover {
            if let HoverTarget::Item(vid) = self.hovered {
                sess.windows.iter().find(|w| w.id == vid)
            } else {
                sess.selected_window()
            }
        } else {
            sess.selected_window()
        };
        let Some(win) = target else {
            return;
        };
        let text = win.display_title().replace(['\r', '\n', '\t'], " ");
        let max_w = (geo.caption.w as i32 - 16).max(60);
        let pl = self.probes.h_caption_probe.create_pango_layout(Some(&text));
        pl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        pl.set_single_paragraph_mode(true);
        pl.set_width(max_w * gtk::pango::SCALE);
        pl.set_alignment(gtk::pango::Alignment::Center);

        let (ref_h, ref_base) = self.probes.h_caption_ref;
        let base_y = caption_target_baseline(geo.caption.h, ref_h, ref_base, 0.0, 0.0);
        let layout_base = f64::from(pl.baseline()) / f64::from(gtk::pango::SCALE);
        let tx = geo.caption.x + 8.0;
        let ty = geo.caption.y + (base_y - layout_base).round();
        cr.save().ok();
        gtk::render_layout(
            &self.probes.h_caption_probe.style_context(),
            cr,
            tx,
            ty,
            &pl,
        );
        cr.restore().ok();
    }
}

fn compute_horizontal_panel_size(
    layout: &StripLayout,
    config: &SwitcherConfig,
    closing_extra: i32,
) -> (i32, i32) {
    let card_h = config.preview_height_px + config.icon_size_px + 34;
    let frame_w = if layout.needs_scroll {
        layout.viewport_width + (H_NAV_BTN_W + H_NAV_GAP) * 2 + 38
    } else {
        let max_vp_w = (layout.max_strip_width - 38).max(160);
        animated_viewport_extent(layout.content_width, closing_extra, 160, max_vp_w) + 38
    };
    let mut frame_h = 17 + card_h;
    if layout.needs_scroll {
        frame_h += H_SCROLLBAR_H + 2;
    }
    if config.show_selected_title {
        frame_h += H_CAPTION_H;
    } else {
        frame_h += 15;
    }
    (frame_w.max(220), frame_h.max(120))
}
