use crate::config::{LauncherConfig, PinnedAppEntry, PinnedTileSize};
use crate::model::LauncherItem;
use crate::provider::LauncherIndex;

/// Default Kanso OS starter apps pinned on first run (only installed entries are seeded).
pub const DEFAULT_STARTER_PINS: &[&str] = &[
    "firefox.desktop",
    "thunar.desktop",
    "foot.desktop",
    "kanso-settings.desktop",
];

pub const DEFAULT_SMALL_TILE_PX: i32 = 50;
pub const DEFAULT_GRID_GAP_PX: i32 = 8;
pub const DEFAULT_BOARD_PADDING_PX: i32 = 14;
/// Fixed Kanso UI target, verified against the themed rail by the GTK test.
/// The headless client and daemon must seed the same grid before any window is mapped.
pub const SCROLLBAR_TARGET_PX: i32 = 14;
const MIN_SIDE_PADDING_PX: i32 = 12;
pub const FREE_EDGE_MARGIN_PX: i32 = 4;

/// Inner edge hot-zone (in pixels from top/bottom of the pinned viewport) where dragging
/// begins auto-scrolling smoothly; dragging beyond the viewport edge accelerates up to max speed.
pub const DRAG_EDGE_SCROLL_ZONE_PX: f64 = 32.0;
pub const DRAG_EDGE_SCROLL_MIN_PX_PER_SEC: f64 = 140.0;
pub const DRAG_EDGE_SCROLL_EDGE_PX_PER_SEC: f64 = 420.0;
pub const DRAG_EDGE_SCROLL_MAX_PX_PER_SEC: f64 = 900.0;
pub const DRAG_EDGE_SCROLL_OVERSHOOT_PX: f64 = 96.0;

/// Geometric metrics for the pinned Start board.
///
/// Small tiles occupy 1x1 cell (`small_tile_px x small_tile_px`).
/// Big tiles occupy 2x2 cells (`(2 * small_tile_px + gap_px)^2`), so two small tiles
/// side-by-side (including their gap) match one big tile to the exact pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinnedBoardMetrics {
    pub small_tile_px: i32,
    pub gap_px: i32,
    pub padding_px: i32,
    pub columns: i32,
    pub canvas_width_px: i32,
}

impl Default for PinnedBoardMetrics {
    fn default() -> Self {
        Self::for_launcher(&LauncherConfig::default())
    }
}

impl PinnedBoardMetrics {
    pub fn for_launcher(cfg: &LauncherConfig) -> Self {
        // Reserve both frame edges and room for the right bevel on any taskbar edge.
        let frame_and_bevel = 2 + 2;
        let width = cfg.width_px - cfg.action_rail_width_px - cfg.sidebar_width_px;
        Self::for_viewport_width(width - SCROLLBAR_TARGET_PX - frame_and_bevel)
    }

    /// Computes responsive grid column count for the available pinned canvas viewport width.
    /// Defaults to 6 small-unit columns (3 big tiles across) at the standard 704px launcher width.
    pub fn for_viewport_width(viewport_width_px: i32) -> Self {
        let small = DEFAULT_SMALL_TILE_PX;
        let gap = DEFAULT_GRID_GAP_PX;
        // Share the wider rail's extra 4px equally between the two side gutters.
        // This keeps saved grid columns valid even at a column breakpoint.
        let pad = MIN_SIDE_PADDING_PX;
        let pitch = small + gap;
        let usable = (viewport_width_px - 2 * pad + gap).max(pitch * 4);
        let columns = (usable / pitch).max(4);
        let min_canvas = 2 * pad + columns * small + (columns - 1).max(0) * gap;
        Self {
            small_tile_px: small,
            gap_px: gap,
            padding_px: DEFAULT_BOARD_PADDING_PX,
            columns,
            canvas_width_px: viewport_width_px.max(min_canvas),
        }
    }

    pub fn pitch_px(self) -> i32 {
        self.small_tile_px + self.gap_px
    }

    pub fn tile_size_px(self, size: PinnedTileSize) -> i32 {
        match size {
            PinnedTileSize::Small => self.small_tile_px,
            PinnedTileSize::Big => self.small_tile_px * 2 + self.gap_px,
        }
    }

    /// Horizontal origin offset so the grid stays optically centered in the pinned pane.
    pub fn grid_origin_x(self) -> i32 {
        let grid_w = self.columns * self.small_tile_px + (self.columns - 1).max(0) * self.gap_px;
        ((self.canvas_width_px - grid_w) / 2).max(MIN_SIDE_PADDING_PX)
    }

    pub fn grid_to_px(self, col: i32, row: i32) -> (i32, i32) {
        let pitch = self.pitch_px();
        (
            self.grid_origin_x() + col.max(0) * pitch,
            self.padding_px + row.max(0) * pitch,
        )
    }

    /// Converts a dragged tile's top-left pixel coordinates into the nearest valid
    /// in-bounds grid cell `(col, row)` for `size`.
    pub fn px_to_grid_nearest(self, x: i32, y: i32, size: PinnedTileSize) -> (i32, i32) {
        let pitch = f64::from(self.pitch_px().max(1));
        let span = size.cell_span();
        let max_col = (self.columns - span).max(0);
        let col = (f64::from(x - self.grid_origin_x()) / pitch)
            .round()
            .clamp(0.0, f64::from(max_col)) as i32;
        let row = (f64::from(y - self.padding_px) / pitch).round().max(0.0) as i32;
        (col, row)
    }

    /// Clamps free-placement pixel coordinates cleanly inside the pinned canvas width
    /// while permitting arbitrary vertical placement (with automatic scrolling).
    pub fn clamp_free_pos(self, x: i32, y: i32, size: PinnedTileSize) -> (i32, i32) {
        let tile = self.tile_size_px(size);
        let max_x = (self.canvas_width_px - tile - FREE_EDGE_MARGIN_PX).max(FREE_EDGE_MARGIN_PX);
        (
            x.clamp(FREE_EDGE_MARGIN_PX, max_x),
            y.max(FREE_EDGE_MARGIN_PX),
        )
    }

    /// Computes the pixel rectangle `(x, y, width, height)` of a pinned entry in the active mode.
    pub fn entry_rect_px(self, entry: &PinnedAppEntry, grid_enabled: bool) -> (i32, i32, i32, i32) {
        let side = self.tile_size_px(entry.size);
        let (x, y) = if grid_enabled {
            let max_col = (self.columns - entry.size.cell_span()).max(0);
            self.grid_to_px(entry.grid_col.clamp(0, max_col), entry.grid_row.max(0))
        } else {
            self.clamp_free_pos(entry.free_x, entry.free_y, entry.size)
        };
        (x, y, side, side)
    }

    /// Computes the required scrollable canvas height for the given pinned entries.
    pub fn required_canvas_height(
        self,
        entries: &[PinnedAppEntry],
        grid_enabled: bool,
        min_height_px: i32,
        extra_bottom_px: i32,
    ) -> i32 {
        let mut max_bottom = 0;
        for entry in entries {
            let (_, y, _, h) = self.entry_rect_px(entry, grid_enabled);
            max_bottom = max_bottom.max(y + h);
        }
        (max_bottom + self.padding_px + extra_bottom_px).max(min_height_px)
    }
}

/// Resolved drop outcome for a tile dragged in grid mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GridDropPlan {
    /// Target cell(s) are empty — tile lands right there (preserving skipped empty space).
    Place { col: i32, row: i32 },
    /// Target overlaps a single tile of the same size — swap their cells cleanly.
    Swap {
        col: i32,
        row: i32,
        swap_with_id: String,
        swap_to_col: i32,
        swap_to_row: i32,
    },
    /// Target overlaps mixed-size or multiple tiles — snap to nearest unoccupied valid cell.
    NearestFree { col: i32, row: i32 },
}

impl GridDropPlan {
    pub fn destination_cell(&self) -> (i32, i32) {
        match *self {
            Self::Place { col, row }
            | Self::Swap { col, row, .. }
            | Self::NearestFree { col, row } => (col, row),
        }
    }
}

/// Checks whether two square grid areas `(c1, r1, s1)` and `(c2, r2, s2)` intersect.
pub fn cells_overlap(c1: i32, r1: i32, s1: i32, c2: i32, r2: i32, s2: i32) -> bool {
    c1 < c2 + s2 && c1 + s1 > c2 && r1 < r2 + s2 && r1 + s1 > r2
}

/// Checks whether a candidate `(col, row)` with `span` is inside `[0, cols)` and unoccupied
/// by every entry in `entries` (excluding `ignore_id` if provided).
pub fn is_grid_area_free(
    entries: &[PinnedAppEntry],
    ignore_id: Option<&str>,
    col: i32,
    row: i32,
    span: i32,
    cols: i32,
) -> bool {
    if col < 0 || row < 0 || col + span > cols {
        return false;
    }
    for entry in entries {
        if ignore_id.is_some_and(|id| entry.desktop_id.eq_ignore_ascii_case(id)) {
            continue;
        }
        let other_span = entry.size.cell_span();
        let other_col = entry.grid_col.clamp(0, (cols - other_span).max(0));
        let other_row = entry.grid_row.max(0);
        if cells_overlap(col, row, span, other_col, other_row, other_span) {
            return false;
        }
    }
    true
}

/// Finds the first unoccupied grid slot scanning row-by-row.
/// Big tiles prefer 2-cell aligned slots first for crisp visual rhythm.
pub fn find_first_free_slot(
    entries: &[PinnedAppEntry],
    size: PinnedTileSize,
    cols: i32,
) -> (i32, i32) {
    let span = size.cell_span();
    let max_col = (cols - span).max(0);
    let max_occupied_row = entries
        .iter()
        .map(|e| e.grid_row.max(0) + e.size.cell_span())
        .max()
        .unwrap_or(0);
    let search_rows = max_occupied_row + span + 4;

    if size == PinnedTileSize::Big {
        let mut row = 0;
        while row <= search_rows {
            let mut col = 0;
            while col <= max_col {
                if is_grid_area_free(entries, None, col, row, span, cols) {
                    return (col, row);
                }
                col += 2;
            }
            row += 2;
        }
    }

    for row in 0..=search_rows {
        for col in 0..=max_col {
            if is_grid_area_free(entries, None, col, row, span, cols) {
                return (col, row);
            }
        }
    }

    (0, max_occupied_row)
}

/// Finds the closest valid unoccupied grid cell to `(target_col, target_row)` without
/// compacting or shifting unrelated tiles.
pub fn find_nearest_free_slot(
    entries: &[PinnedAppEntry],
    ignore_id: Option<&str>,
    target_col: i32,
    target_row: i32,
    size: PinnedTileSize,
    cols: i32,
) -> (i32, i32) {
    let span = size.cell_span();
    let max_col = (cols - span).max(0);
    let clamped_col = target_col.clamp(0, max_col);
    let clamped_row = target_row.max(0);

    if is_grid_area_free(entries, ignore_id, clamped_col, clamped_row, span, cols) {
        return (clamped_col, clamped_row);
    }

    let max_radius = (entries.len() as i32 * 2 + cols + 8).max(16);
    let mut best: Option<(i32, i32, i32)> = None; // (dist_sq, row, col)

    for radius in 1..=max_radius {
        let r_min = (clamped_row - radius).max(0);
        let r_max = clamped_row + radius;
        let c_min = (clamped_col - radius).max(0);
        let c_max = (clamped_col + radius).min(max_col);

        for row in r_min..=r_max {
            for col in c_min..=c_max {
                if (row - clamped_row).abs().max((col - clamped_col).abs()) != radius {
                    continue;
                }
                if is_grid_area_free(entries, ignore_id, col, row, span, cols) {
                    let dc = col - clamped_col;
                    let dr = row - clamped_row;
                    let dist_sq = dc * dc + dr * dr;
                    let candidate = (dist_sq, row, col);
                    if best.is_none_or(|b| candidate < b) {
                        best = Some(candidate);
                    }
                }
            }
        }

        if let Some((_, row, col)) = best {
            return (col, row);
        }
    }

    find_first_free_slot(entries, size, cols)
}

/// Resolves what will happen if `dragged_id` is dropped at `(target_col, target_row)` in grid mode.
/// Called both during drag preview rendering and on drop release so preview and drop match 1:1.
pub fn resolve_grid_drop(
    entries: &[PinnedAppEntry],
    dragged_id: &str,
    target_col: i32,
    target_row: i32,
    cols: i32,
) -> Option<GridDropPlan> {
    let dragged = entries
        .iter()
        .find(|e| e.desktop_id.eq_ignore_ascii_case(dragged_id))?;
    let span = dragged.size.cell_span();
    let max_col = (cols - span).max(0);
    let col = target_col.clamp(0, max_col);
    let row = target_row.max(0);

    let mut overlapping: Vec<&PinnedAppEntry> = Vec::new();
    for other in entries {
        if other.desktop_id.eq_ignore_ascii_case(dragged_id) {
            continue;
        }
        let other_span = other.size.cell_span();
        let other_col = other.grid_col.clamp(0, (cols - other_span).max(0));
        let other_row = other.grid_row.max(0);
        if cells_overlap(col, row, span, other_col, other_row, other_span) {
            overlapping.push(other);
        }
    }

    if overlapping.is_empty() {
        return Some(GridDropPlan::Place { col, row });
    }

    if overlapping.len() == 1 && overlapping[0].size == dragged.size {
        let other = overlapping[0];
        let orig_col = dragged.grid_col.clamp(0, max_col);
        let orig_row = dragged.grid_row.max(0);
        // Only swap if the dragged tile's original cell is actually free of all third tiles.
        let orig_clear = entries.iter().all(|e| {
            if e.desktop_id.eq_ignore_ascii_case(dragged_id)
                || e.desktop_id.eq_ignore_ascii_case(&other.desktop_id)
            {
                return true;
            }
            let s = e.size.cell_span();
            let c = e.grid_col.clamp(0, (cols - s).max(0));
            let r = e.grid_row.max(0);
            !cells_overlap(orig_col, orig_row, span, c, r, s)
        });
        if orig_clear {
            let dest_col = other.grid_col.clamp(0, max_col);
            let dest_row = other.grid_row.max(0);
            return Some(GridDropPlan::Swap {
                col: dest_col,
                row: dest_row,
                swap_with_id: other.desktop_id.clone(),
                swap_to_col: orig_col,
                swap_to_row: orig_row,
            });
        }
    }

    let (free_col, free_row) =
        find_nearest_free_slot(entries, Some(dragged_id), col, row, dragged.size, cols);
    Some(GridDropPlan::NearestFree {
        col: free_col,
        row: free_row,
    })
}

/// Axis-aligned rectangle in launcher window coordinates used for cross-pane drag hit-testing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl PaneRect {
    pub fn contains_point(self, px: f64, py: f64) -> bool {
        if self.width <= 0 || self.height <= 0 || !px.is_finite() || !py.is_finite() {
            return false;
        }
        let x0 = f64::from(self.x);
        let y0 = f64::from(self.y);
        let x1 = x0 + f64::from(self.width);
        let y1 = y0 + f64::from(self.height);
        px >= x0 && px < x1 && py >= y0 && py < y1
    }
}

/// High-level drop zone classification for pointer coordinates inside the launcher window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrossPaneDropZone {
    AppsList,
    PinnedBoard,
    Outside,
}

/// Classifies a pointer coordinate in launcher window space into the All Apps list,
/// the Pinned board, or outside both interactive panes.
pub fn classify_drop_zone(
    win_x: f64,
    win_y: f64,
    apps_rect: PaneRect,
    pinned_rect: PaneRect,
) -> CrossPaneDropZone {
    if pinned_rect.contains_point(win_x, win_y) {
        CrossPaneDropZone::PinnedBoard
    } else if apps_rect.contains_point(win_x, win_y) {
        CrossPaneDropZone::AppsList
    } else {
        CrossPaneDropZone::Outside
    }
}

/// Active pointer drag lifecycle state for a drag-capable pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragGestureState {
    /// No pointer drag is armed or active.
    Idle,
    /// Left mouse button was pressed, but movement has not yet exceeded the drag threshold.
    Armed,
    /// Active drag is in progress (ghost visible, threshold exceeded).
    Dragging,
}

/// Outcome of pressing the right mouse button relative to any active drag gesture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightClickAction {
    /// No active drag to interrupt — proceed to open the context menu normally.
    OpenContextMenu,
    /// Cancel the active/armed drag and suppress opening any context menu.
    CancelDragOnly,
}

/// Determines whether a right-click should cancel an in-progress drag without opening a
/// context menu, or proceed to open a context menu normally.
///
/// * If either a pinned-tile drag or an app-list drag is actively `Dragging`, right-click
///   always cancels the drag and suppresses the context menu.
/// * If either drag is `Armed` (left mouse button still held before crossing the threshold),
///   right-click also cancels the gesture without opening a context menu.
/// * Only when no drag is active (or a stale `Armed` state exists with the primary button
///   already released) does right-click open the context menu.
pub fn resolve_right_click_action(
    pinned_drag: DragGestureState,
    app_list_drag: DragGestureState,
    primary_button_held: bool,
) -> RightClickAction {
    let active = matches!(pinned_drag, DragGestureState::Dragging)
        || matches!(app_list_drag, DragGestureState::Dragging)
        || (primary_button_held
            && (matches!(pinned_drag, DragGestureState::Armed)
                || matches!(app_list_drag, DragGestureState::Armed)));
    if active {
        RightClickAction::CancelDragOnly
    } else {
        RightClickAction::OpenContextMenu
    }
}

/// Resolved drop outcome when releasing an app dragged from the All Apps list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppListDropAction {
    /// Dropped onto the Pinned board — pin (or reposition if already pinned).
    PinOrMove,
    /// Released back over the All Apps list or outside both panes — cancel without unpinning.
    CancelNoUnpin,
}

/// Determines what should happen when an app dragged from the All Apps list is released.
/// Returning an already-pinned app back to the All Apps list never unpins it.
pub fn resolve_app_list_drop_action(zone: CrossPaneDropZone) -> AppListDropAction {
    match zone {
        CrossPaneDropZone::PinnedBoard => AppListDropAction::PinOrMove,
        CrossPaneDropZone::AppsList | CrossPaneDropZone::Outside => {
            AppListDropAction::CancelNoUnpin
        }
    }
}

/// Returns the matching pinned entry's `desktop_id` if `desktop_id` is already pinned
/// (case-insensitive), so the UI can show a transparent origin copy at its pinned position
/// while it is dragged from the All Apps list.
pub fn pinned_drag_origin_id<'a>(
    entries: &'a [PinnedAppEntry],
    desktop_id: &str,
) -> Option<&'a str> {
    entries
        .iter()
        .find(|e| e.desktop_id.eq_ignore_ascii_case(desktop_id))
        .map(|e| e.desktop_id.as_str())
}

/// Returns the tile size to use when dragging `desktop_id` from the All Apps list:
/// preserves the existing pinned tile size if already pinned, otherwise defaults to `Big`.
pub fn dragged_app_tile_size(entries: &[PinnedAppEntry], desktop_id: &str) -> PinnedTileSize {
    entries
        .iter()
        .find(|e| e.desktop_id.eq_ignore_ascii_case(desktop_id))
        .map(|e| e.size)
        .unwrap_or(PinnedTileSize::Big)
}

/// Resolves the grid drop preview/destination for an app dragged from the All Apps list
/// onto the pinned board.
///
/// * If `desktop_id` is already pinned, delegates to `resolve_grid_drop` (preserving its
///   existing tile size and supporting same-size swaps).
/// * If `desktop_id` is not yet pinned, places a new `Big` tile directly at
///   `(target_col, target_row)` when free, or snaps to the nearest unoccupied `Big` cell.
pub fn resolve_external_grid_drop(
    entries: &[PinnedAppEntry],
    desktop_id: &str,
    target_col: i32,
    target_row: i32,
    cols: i32,
) -> GridDropPlan {
    if let Some(plan) = resolve_grid_drop(entries, desktop_id, target_col, target_row, cols) {
        return plan;
    }

    let size = PinnedTileSize::Big;
    let span = size.cell_span();
    let max_col = (cols - span).max(0);
    let col = target_col.clamp(0, max_col);
    let row = target_row.max(0);

    if is_grid_area_free(entries, None, col, row, span, cols) {
        GridDropPlan::Place { col, row }
    } else {
        let (free_col, free_row) = find_nearest_free_slot(entries, None, col, row, size, cols);
        GridDropPlan::NearestFree {
            col: free_col,
            row: free_row,
        }
    }
}

/// Pins `desktop_id` at `(target_col, target_row)` in grid mode (or repositions it if
/// already pinned), keeping `free_x`/`free_y` synchronized.
pub fn pin_or_move_entry_at_grid(
    entries: &mut Vec<PinnedAppEntry>,
    desktop_id: &str,
    target_col: i32,
    target_row: i32,
    metrics: PinnedBoardMetrics,
) -> bool {
    let trimmed = desktop_id.trim();
    if trimmed.is_empty() {
        return false;
    }

    if is_pinned(entries, trimmed) {
        return apply_grid_drop(entries, trimmed, target_col, target_row, metrics);
    }

    let plan =
        resolve_external_grid_drop(entries, trimmed, target_col, target_row, metrics.columns);
    let (col, row) = plan.destination_cell();
    let (fx, fy) = metrics.grid_to_px(col, row);
    entries.push(PinnedAppEntry {
        desktop_id: trimmed.to_string(),
        size: PinnedTileSize::Big,
        grid_col: col,
        grid_row: row,
        free_x: fx,
        free_y: fy,
    });
    true
}

/// Pins `desktop_id` at arbitrary free-placement coordinates `(raw_x, raw_y)` (or moves it
/// and brings it to top of z-order if already pinned).
pub fn pin_or_move_entry_at_free(
    entries: &mut Vec<PinnedAppEntry>,
    desktop_id: &str,
    raw_x: i32,
    raw_y: i32,
    metrics: PinnedBoardMetrics,
) -> bool {
    let trimmed = desktop_id.trim();
    if trimmed.is_empty() {
        return false;
    }

    if is_pinned(entries, trimmed) {
        return apply_free_move(entries, trimmed, raw_x, raw_y, metrics);
    }

    let size = PinnedTileSize::Big;
    let (cx, cy) = metrics.clamp_free_pos(raw_x, raw_y, size);
    let (target_col, target_row) = metrics.px_to_grid_nearest(cx, cy, size);
    let (col, row) =
        find_nearest_free_slot(entries, None, target_col, target_row, size, metrics.columns);
    entries.push(PinnedAppEntry {
        desktop_id: trimmed.to_string(),
        size,
        grid_col: col,
        grid_row: row,
        free_x: cx,
        free_y: cy,
    });
    true
}

/// Applies a grid drop plan, keeping `free_x`/`free_y` synchronized so disabling the grid
/// leaves every icon at its exact visual position.
pub fn apply_grid_drop(
    entries: &mut [PinnedAppEntry],
    dragged_id: &str,
    target_col: i32,
    target_row: i32,
    metrics: PinnedBoardMetrics,
) -> bool {
    let Some(plan) =
        resolve_grid_drop(entries, dragged_id, target_col, target_row, metrics.columns)
    else {
        return false;
    };

    match plan {
        GridDropPlan::Place { col, row } | GridDropPlan::NearestFree { col, row } => {
            if let Some(entry) = entries
                .iter_mut()
                .find(|e| e.desktop_id.eq_ignore_ascii_case(dragged_id))
            {
                let (fx, fy) = metrics.grid_to_px(col, row);
                entry.grid_col = col;
                entry.grid_row = row;
                entry.free_x = fx;
                entry.free_y = fy;
                return true;
            }
        }
        GridDropPlan::Swap {
            col,
            row,
            swap_with_id,
            swap_to_col,
            swap_to_row,
        } => {
            let (fx1, fy1) = metrics.grid_to_px(col, row);
            let (fx2, fy2) = metrics.grid_to_px(swap_to_col, swap_to_row);
            for entry in entries.iter_mut() {
                if entry.desktop_id.eq_ignore_ascii_case(dragged_id) {
                    entry.grid_col = col;
                    entry.grid_row = row;
                    entry.free_x = fx1;
                    entry.free_y = fy1;
                } else if entry.desktop_id.eq_ignore_ascii_case(&swap_with_id) {
                    entry.grid_col = swap_to_col;
                    entry.grid_row = swap_to_row;
                    entry.free_x = fx2;
                    entry.free_y = fy2;
                }
            }
            return true;
        }
    }

    false
}

/// Moves a pinned app to arbitrary pixel coordinates in free-placement mode and brings
/// it to the top of the z-order (end of `entries`).
pub fn apply_free_move(
    entries: &mut Vec<PinnedAppEntry>,
    dragged_id: &str,
    raw_x: i32,
    raw_y: i32,
    metrics: PinnedBoardMetrics,
) -> bool {
    let Some(pos) = entries
        .iter()
        .position(|e| e.desktop_id.eq_ignore_ascii_case(dragged_id))
    else {
        return false;
    };

    let mut entry = entries.remove(pos);
    let (cx, cy) = metrics.clamp_free_pos(raw_x, raw_y, entry.size);
    entry.free_x = cx;
    entry.free_y = cy;
    entries.push(entry);
    true
}

/// Synchronizes all entries' free coordinates from their grid positions when disabling the grid,
/// so icons stay visually motionless until dragged freely.
pub fn sync_free_from_grid(entries: &mut [PinnedAppEntry], metrics: PinnedBoardMetrics) {
    for entry in entries.iter_mut() {
        let max_col = (metrics.columns - entry.size.cell_span()).max(0);
        entry.grid_col = entry.grid_col.clamp(0, max_col);
        entry.grid_row = entry.grid_row.max(0);
        let (fx, fy) = metrics.grid_to_px(entry.grid_col, entry.grid_row);
        entry.free_x = fx;
        entry.free_y = fy;
    }
}

/// Snaps every free-placed entry to its nearest unoccupied grid cell when re-enabling the grid,
/// preserving relative positioning and skipped empty space without overlapping tiles.
pub fn snap_all_to_grid(entries: &mut Vec<PinnedAppEntry>, metrics: PinnedBoardMetrics) {
    let mut placed: Vec<PinnedAppEntry> = Vec::with_capacity(entries.len());
    for entry in entries.iter() {
        let (target_col, target_row) =
            metrics.px_to_grid_nearest(entry.free_x, entry.free_y, entry.size);
        let (col, row) = find_nearest_free_slot(
            &placed,
            None,
            target_col,
            target_row,
            entry.size,
            metrics.columns,
        );
        let (fx, fy) = metrics.grid_to_px(col, row);
        let mut snapped = entry.clone();
        snapped.grid_col = col;
        snapped.grid_row = row;
        snapped.free_x = fx;
        snapped.free_y = fy;
        placed.push(snapped);
    }
    *entries = placed;
}

/// Returns whether `desktop_id` is currently pinned (case-insensitive).
pub fn is_pinned(entries: &[PinnedAppEntry], desktop_id: &str) -> bool {
    entries
        .iter()
        .any(|e| e.desktop_id.eq_ignore_ascii_case(desktop_id))
}

/// Pins an application with the default `Big` tile size at the first free slot.
/// Returns `true` if newly pinned, `false` if already pinned.
pub fn pin_app(cfg: &mut LauncherConfig, desktop_id: &str, metrics: PinnedBoardMetrics) -> bool {
    let trimmed = desktop_id.trim();
    if trimmed.is_empty() || is_pinned(&cfg.pinned_items, trimmed) {
        return false;
    }

    let size = PinnedTileSize::Big;
    let (col, row) = if cfg.pinned_grid_enabled {
        find_first_free_slot(&cfg.pinned_items, size, metrics.columns)
    } else {
        find_first_free_slot_from_free_positions(&cfg.pinned_items, size, metrics)
    };
    let (fx, fy) = metrics.grid_to_px(col, row);

    cfg.pinned_items.push(PinnedAppEntry {
        desktop_id: trimmed.to_string(),
        size,
        grid_col: col,
        grid_row: row,
        free_x: fx,
        free_y: fy,
    });
    cfg.pinned_initialized = true;
    true
}

fn find_first_free_slot_from_free_positions(
    entries: &[PinnedAppEntry],
    size: PinnedTileSize,
    metrics: PinnedBoardMetrics,
) -> (i32, i32) {
    let tile = metrics.tile_size_px(size);
    let span = size.cell_span();
    let max_col = (metrics.columns - span).max(0);
    let max_y = entries
        .iter()
        .map(|e| e.free_y + metrics.tile_size_px(e.size))
        .max()
        .unwrap_or(0);
    let max_row = (max_y / metrics.pitch_px().max(1)) + span + 4;

    let mut row = 0;
    while row <= max_row {
        let mut col = 0;
        while col <= max_col {
            let (cx, cy) = metrics.grid_to_px(col, row);
            let overlaps = entries.iter().any(|other| {
                let (ox, oy, ow, oh) = metrics.entry_rect_px(other, false);
                cx < ox + ow && cx + tile > ox && cy < oy + oh && cy + tile > oy
            });
            if !overlaps {
                return (col, row);
            }
            col += span;
        }
        row += span;
    }

    (0, max_row)
}

/// Unpins an application without disturbing any remaining pinned icons' coordinates.
pub fn unpin_app(cfg: &mut LauncherConfig, desktop_id: &str) -> bool {
    let before = cfg.pinned_items.len();
    cfg.pinned_items
        .retain(|e| !e.desktop_id.eq_ignore_ascii_case(desktop_id));
    if cfg.pinned_items.len() != before {
        cfg.pinned_initialized = true;
        true
    } else {
        false
    }
}

/// Resizes a pinned icon between `Small` (1x1, icon-only) and `Big` (2x2, icon + label).
/// In grid mode, expanding `Small -> Big` prefers staying in place or shifting minimally
/// before falling back to the nearest free 2x2 cell so tiles never overlap.
pub fn resize_pinned_app(
    cfg: &mut LauncherConfig,
    desktop_id: &str,
    new_size: PinnedTileSize,
    metrics: PinnedBoardMetrics,
) -> bool {
    let Some(idx) = cfg
        .pinned_items
        .iter()
        .position(|e| e.desktop_id.eq_ignore_ascii_case(desktop_id))
    else {
        return false;
    };

    if cfg.pinned_items[idx].size == new_size {
        return false;
    }

    if cfg.pinned_grid_enabled {
        let cur_col = cfg.pinned_items[idx].grid_col;
        let cur_row = cfg.pinned_items[idx].grid_row;
        let span = new_size.cell_span();
        let max_col = (metrics.columns - span).max(0);

        let (dest_col, dest_row) = if new_size == PinnedTileSize::Small {
            (cur_col.clamp(0, max_col), cur_row.max(0))
        } else {
            // Try expanding anchored at top-left, then adjacent 2x2 boxes containing the small cell.
            let candidates = [
                (cur_col.clamp(0, max_col), cur_row.max(0)),
                ((cur_col - 1).clamp(0, max_col), cur_row.max(0)),
                (cur_col.clamp(0, max_col), (cur_row - 1).max(0)),
                ((cur_col - 1).clamp(0, max_col), (cur_row - 1).max(0)),
            ];
            candidates
                .into_iter()
                .find(|&(c, r)| {
                    is_grid_area_free(
                        &cfg.pinned_items,
                        Some(desktop_id),
                        c,
                        r,
                        span,
                        metrics.columns,
                    )
                })
                .unwrap_or_else(|| {
                    find_nearest_free_slot(
                        &cfg.pinned_items,
                        Some(desktop_id),
                        cur_col,
                        cur_row,
                        new_size,
                        metrics.columns,
                    )
                })
        };

        let (fx, fy) = metrics.grid_to_px(dest_col, dest_row);
        let entry = &mut cfg.pinned_items[idx];
        entry.size = new_size;
        entry.grid_col = dest_col;
        entry.grid_row = dest_row;
        entry.free_x = fx;
        entry.free_y = fy;
    } else {
        let entry = &mut cfg.pinned_items[idx];
        entry.size = new_size;
        let (cx, cy) = metrics.clamp_free_pos(entry.free_x, entry.free_y, new_size);
        entry.free_x = cx;
        entry.free_y = cy;
    }

    cfg.pinned_initialized = true;
    true
}

/// Seeds the starter Kanso OS apps (Firefox, Thunar, Foot, Kanso Settings — only those installed)
/// into `cfg.pinned_items` when no pinned layout has ever been configured yet.
/// Returns `true` if starter items were seeded.
pub fn seed_default_pins_if_needed(
    cfg: &mut LauncherConfig,
    index: &LauncherIndex,
    metrics: PinnedBoardMetrics,
) -> bool {
    if cfg.pinned_initialized || !cfg.pinned_items.is_empty() {
        return false;
    }

    for &starter_id in DEFAULT_STARTER_PINS {
        if let Some(item) = index.find_item_by_id(starter_id) {
            let (col, row) =
                find_first_free_slot(&cfg.pinned_items, PinnedTileSize::Big, metrics.columns);
            let (fx, fy) = metrics.grid_to_px(col, row);
            cfg.pinned_items.push(PinnedAppEntry {
                desktop_id: item.id.clone(),
                size: PinnedTileSize::Big,
                grid_col: col,
                grid_row: row,
                free_x: fx,
                free_y: fy,
            });
        }
    }

    !cfg.pinned_items.is_empty()
}

/// Resolves currently installed pinned entries paired with their `LauncherItem`.
pub fn resolve_installed_pins<'a>(
    entries: &'a [PinnedAppEntry],
    index: &'a LauncherIndex,
) -> Vec<(&'a PinnedAppEntry, &'a LauncherItem)> {
    entries
        .iter()
        .filter_map(|entry| {
            index
                .find_item_by_id(&entry.desktop_id)
                .map(|item| (entry, item))
        })
        .collect()
}

/// Computes signed vertical auto-scroll velocity (in px/sec) while dragging a pinned tile.
///
/// * Returns `0.0` while `pointer_view_y` stays inside the safe interior of the viewport.
/// * Returns a negative velocity (scroll up) near or above the top viewport edge.
/// * Returns a positive velocity (scroll down) near or below the bottom viewport edge.
/// * Dragging beyond the viewport edge accelerates smoothly up to `DRAG_EDGE_SCROLL_MAX_PX_PER_SEC`.
pub fn drag_edge_scroll_velocity(
    pointer_view_y: f64,
    viewport_height: f64,
    edge_zone_px: f64,
) -> f64 {
    if !pointer_view_y.is_finite() || !viewport_height.is_finite() || viewport_height <= 0.0 {
        return 0.0;
    }

    let zone = edge_zone_px.clamp(0.0, viewport_height * 0.25);

    let (dir, dist_from_edge) = if pointer_view_y < zone {
        // Negative `dist_from_edge` means still inside hot-zone; positive means beyond top edge.
        (-1.0, -pointer_view_y)
    } else if pointer_view_y > viewport_height - zone {
        // Negative `dist_from_edge` means still inside hot-zone; positive means beyond bottom edge.
        (1.0, pointer_view_y - viewport_height)
    } else {
        return 0.0;
    };

    let speed = if dist_from_edge <= 0.0 {
        // Inside the inner edge hot-zone `[0, zone)`.
        if zone <= f64::EPSILON {
            DRAG_EDGE_SCROLL_EDGE_PX_PER_SEC
        } else {
            let t = ((zone + dist_from_edge) / zone).clamp(0.0, 1.0);
            DRAG_EDGE_SCROLL_MIN_PX_PER_SEC
                + t * (DRAG_EDGE_SCROLL_EDGE_PX_PER_SEC - DRAG_EDGE_SCROLL_MIN_PX_PER_SEC)
        }
    } else {
        // Dragged beyond the viewport edge: ramp from edge speed up to max speed.
        let t = (dist_from_edge / DRAG_EDGE_SCROLL_OVERSHOOT_PX).clamp(0.0, 1.0);
        DRAG_EDGE_SCROLL_EDGE_PX_PER_SEC
            + t * (DRAG_EDGE_SCROLL_MAX_PX_PER_SEC - DRAG_EDGE_SCROLL_EDGE_PX_PER_SEC)
    };

    dir * speed
}

/// Applies a vertical scroll delta during an active pinned-tile drag, optionally expanding
/// the scrollable canvas downward up to `max_canvas_height` when scrolling past the current
/// bottom so the user can drop tiles into new rows below existing pins.
///
/// Returns `(clamped_new_scroll_y, new_canvas_height)`.
pub fn apply_drag_scroll_delta(
    current_scroll_y: f64,
    delta_y: f64,
    viewport_height: f64,
    current_canvas_height: i32,
    max_canvas_height: i32,
) -> (f64, i32) {
    let vp_h = viewport_height.max(0.0);
    let base_h = current_canvas_height.max(vp_h.ceil() as i32);
    let cap_h = max_canvas_height.max(base_h);

    if !current_scroll_y.is_finite() || !delta_y.is_finite() {
        let max_scroll = (f64::from(base_h) - vp_h).max(0.0);
        return (current_scroll_y.clamp(0.0, max_scroll), base_h);
    }

    let desired_scroll = (current_scroll_y + delta_y).max(0.0);
    let new_canvas_height = if delta_y > 0.0 {
        let needed_h = (desired_scroll + vp_h).ceil() as i32;
        needed_h.clamp(base_h, cap_h)
    } else {
        base_h
    };

    let max_scroll = (f64::from(new_canvas_height) - vp_h).max(0.0);
    (desired_scroll.clamp(0.0, max_scroll), new_canvas_height)
}

/// Tracks live pointer hover state for the pinned board so GTK3/Wayland cannot
/// display a stale tooltip for a previously launched app across hide/show cycles,
/// close animations, or drags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PinnedHoverTooltipState {
    hovered_desktop_id: Option<String>,
}

impl PinnedHoverTooltipState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the desktop ID currently hovered by a live pointer motion event, if any.
    pub fn hovered_desktop_id(&self) -> Option<&str> {
        self.hovered_desktop_id.as_deref()
    }

    /// Updates hover state on live pointer motion. Returns whether tooltips should be
    /// enabled on the pinned canvas widget (`true` only while visible, not dragging,
    /// and pointing at a tile).
    pub fn on_pointer_motion(
        &mut self,
        launcher_visible: bool,
        dragging: bool,
        hit_desktop_id: Option<&str>,
    ) -> bool {
        if !launcher_visible || dragging {
            self.hovered_desktop_id = None;
            return false;
        }
        self.hovered_desktop_id = hit_desktop_id.map(str::to_owned);
        self.hovered_desktop_id.is_some()
    }

    /// Clears hover and disarms tooltips (called on pointer leave, button press,
    /// drag start, launcher hide/show, or pinned board rebuild).
    pub fn reset(&mut self) {
        self.hovered_desktop_id = None;
    }

    /// Determines whether a `query-tooltip` callback may display a tooltip for
    /// `hit_desktop_id`. Rejects keyboard queries, hidden/closing windows, active
    /// drags, stale pre-hide coordinates, and tile mismatches.
    pub fn should_show_tooltip(
        &self,
        launcher_visible: bool,
        dragging: bool,
        keyboard_tooltip: bool,
        hit_desktop_id: Option<&str>,
    ) -> bool {
        if !launcher_visible || dragging || keyboard_tooltip {
            return false;
        }
        let (Some(hovered), Some(hit)) = (self.hovered_desktop_id.as_deref(), hit_desktop_id)
        else {
            return false;
        };
        hovered.eq_ignore_ascii_case(hit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::category::StandardCategory;
    use crate::desktop::DesktopApp;
    use std::path::PathBuf;

    fn make_app(id: &str, name: &str) -> DesktopApp {
        DesktopApp {
            desktop_id: id.to_string(),
            name: name.to_string(),
            generic_name: None,
            comment: None,
            icon: Some("application-x-executable".to_string()),
            exec: format!("/usr/bin/{name}"),
            working_dir: None,
            terminal: false,
            categories: vec![StandardCategory::System],
            raw_categories: Vec::new(),
            keywords: Vec::new(),
            desktop_path: PathBuf::from(format!("/usr/share/applications/{id}")),
            appimage_id: None,
            flatpak_id: None,
            added_epoch_secs: 1000,
            modified_epoch_secs: 1000,
        }
    }

    #[test]
    fn shared_scrollbar_preserves_saved_columns_and_centers_the_grid() {
        for width_px in 600..=1400 {
            let cfg = LauncherConfig {
                width_px,
                ..LauncherConfig::default()
            };
            let metrics = PinnedBoardMetrics::for_launcher(&cfg);
            let pane = width_px - cfg.action_rail_width_px - cfg.sidebar_width_px;
            // Previous layout used a 10px rail, 4px frame and two 14px gutters.
            let expected = ((pane - 10 - 4 - 28 + 8) / 58).max(4);
            assert_eq!(metrics.columns, expected, "width {width_px}");
            let left = metrics.grid_origin_x();
            let right = metrics.canvas_width_px
                - metrics.grid_to_px(metrics.columns - 1, 0).0
                - metrics.small_tile_px;
            assert!(left >= MIN_SIDE_PADDING_PX && (left - right).abs() <= 1);
        }
    }

    #[test]
    fn big_tile_equals_two_small_tiles_plus_gap() {
        let m = PinnedBoardMetrics::for_viewport_width(372);
        assert_eq!(m.columns, 6);
        assert_eq!(
            m.tile_size_px(PinnedTileSize::Big),
            m.tile_size_px(PinnedTileSize::Small) * 2 + m.gap_px
        );
    }

    #[test]
    fn seeds_installed_starter_apps_only_once() {
        let mut cfg = LauncherConfig::default();
        let index = LauncherIndex::from_apps(
            vec![
                make_app("firefox.desktop", "Firefox"),
                make_app("foot.desktop", "Foot"),
                make_app("galculator.desktop", "Galculator"),
            ],
            &cfg,
        );
        let m = PinnedBoardMetrics::default();

        assert!(seed_default_pins_if_needed(&mut cfg, &index, m));
        let ids: Vec<&str> = cfg
            .pinned_items
            .iter()
            .map(|e| e.desktop_id.as_str())
            .collect();
        assert_eq!(ids, vec!["firefox.desktop", "foot.desktop"]);
        assert_eq!(cfg.pinned_items[0].size, PinnedTileSize::Big);
        assert_eq!(
            (cfg.pinned_items[0].grid_col, cfg.pinned_items[0].grid_row),
            (0, 0)
        );
        assert_eq!(
            (cfg.pinned_items[1].grid_col, cfg.pinned_items[1].grid_row),
            (2, 0)
        );

        // Once user unpins everything, pinned_initialized prevents re-seeding.
        assert!(unpin_app(&mut cfg, "firefox.desktop"));
        assert!(unpin_app(&mut cfg, "foot.desktop"));
        assert!(cfg.pinned_items.is_empty());
        assert!(cfg.pinned_initialized);
        assert!(!seed_default_pins_if_needed(&mut cfg, &index, m));
    }

    #[test]
    fn grid_drop_preserves_skipped_empty_space_and_swaps_same_size() {
        let m = PinnedBoardMetrics::for_viewport_width(372);
        let mut cfg = LauncherConfig::default();
        assert!(pin_app(&mut cfg, "a.desktop", m));
        assert!(pin_app(&mut cfg, "b.desktop", m));

        // Move "a.desktop" across empty space to (4, 4)
        assert!(apply_grid_drop(&mut cfg.pinned_items, "a.desktop", 4, 4, m));
        assert_eq!(
            (cfg.pinned_items[0].grid_col, cfg.pinned_items[0].grid_row),
            (4, 4)
        );
        // "b.desktop" stays untouched at (2, 0)
        assert_eq!(
            (cfg.pinned_items[1].grid_col, cfg.pinned_items[1].grid_row),
            (2, 0)
        );

        // Drag "a.desktop" onto "b.desktop" -> swaps their cells cleanly
        let plan = resolve_grid_drop(&cfg.pinned_items, "a.desktop", 2, 0, m.columns).unwrap();
        assert!(matches!(plan, GridDropPlan::Swap { .. }));
        assert!(apply_grid_drop(&mut cfg.pinned_items, "a.desktop", 2, 0, m));
        assert_eq!(
            (cfg.pinned_items[0].grid_col, cfg.pinned_items[0].grid_row),
            (2, 0)
        );
        assert_eq!(
            (cfg.pinned_items[1].grid_col, cfg.pinned_items[1].grid_row),
            (4, 4)
        );
    }

    #[test]
    fn free_mode_allows_arbitrary_coords_and_re_enabling_grid_snaps_without_overlap() {
        let m = PinnedBoardMetrics::for_viewport_width(372);
        let mut cfg = LauncherConfig::default();
        assert!(pin_app(&mut cfg, "a.desktop", m));
        assert!(pin_app(&mut cfg, "b.desktop", m));

        sync_free_from_grid(&mut cfg.pinned_items, m);
        cfg.pinned_grid_enabled = false;

        // Place both icons very close together in free mode
        assert!(apply_free_move(
            &mut cfg.pinned_items,
            "a.desktop",
            123,
            187,
            m
        ));
        assert!(apply_free_move(
            &mut cfg.pinned_items,
            "b.desktop",
            130,
            192,
            m
        ));
        assert_eq!(cfg.pinned_items[0].desktop_id, "a.desktop");
        assert_eq!(cfg.pinned_items[1].desktop_id, "b.desktop");
        assert_eq!(
            (cfg.pinned_items[0].free_x, cfg.pinned_items[0].free_y),
            (123, 187)
        );
        assert_eq!(
            (cfg.pinned_items[1].free_x, cfg.pinned_items[1].free_y),
            (130, 192)
        );

        // Re-enabling grid snaps both near where they were, with zero cell overlap
        snap_all_to_grid(&mut cfg.pinned_items, m);
        let a = &cfg.pinned_items[0];
        let b = &cfg.pinned_items[1];
        assert!(!cells_overlap(
            a.grid_col,
            a.grid_row,
            a.size.cell_span(),
            b.grid_col,
            b.grid_row,
            b.size.cell_span(),
        ));
        assert!(a.grid_row >= 2);
        assert!(b.grid_row >= 1);
    }

    #[test]
    fn resize_small_to_big_avoids_overlapping_neighbors() {
        let m = PinnedBoardMetrics::for_viewport_width(372);
        let mut cfg = LauncherConfig::default();
        assert!(pin_app(&mut cfg, "a.desktop", m));
        assert!(pin_app(&mut cfg, "b.desktop", m));
        assert!(resize_pinned_app(
            &mut cfg,
            "a.desktop",
            PinnedTileSize::Small,
            m
        ));
        assert!(resize_pinned_app(
            &mut cfg,
            "b.desktop",
            PinnedTileSize::Small,
            m
        ));
        // Put "b" right next to "a" at (1, 0)
        assert!(apply_grid_drop(&mut cfg.pinned_items, "b.desktop", 1, 0, m));
        // Expanding "a" back to Big must not overlap "b" at (1, 0)
        assert!(resize_pinned_app(
            &mut cfg,
            "a.desktop",
            PinnedTileSize::Big,
            m
        ));
        let a = &cfg.pinned_items[0];
        let b = &cfg.pinned_items[1];
        assert_eq!(a.size, PinnedTileSize::Big);
        assert!(!cells_overlap(
            a.grid_col,
            a.grid_row,
            a.size.cell_span(),
            b.grid_col,
            b.grid_row,
            b.size.cell_span(),
        ));
    }

    #[test]
    fn drag_edge_scroll_velocity_behaves_symmetrically_at_edges_and_beyond() {
        let vp = 400.0;
        let zone = DRAG_EDGE_SCROLL_ZONE_PX;

        // Safe interior produces zero velocity.
        assert_eq!(drag_edge_scroll_velocity(200.0, vp, zone), 0.0);
        assert_eq!(drag_edge_scroll_velocity(zone, vp, zone), 0.0);
        assert_eq!(drag_edge_scroll_velocity(vp - zone, vp, zone), 0.0);

        // Inside top hot-zone scrolls up, accelerating toward the edge and beyond it.
        let v_top_inner = drag_edge_scroll_velocity(zone - 4.0, vp, zone);
        let v_top_edge = drag_edge_scroll_velocity(0.0, vp, zone);
        let v_top_beyond = drag_edge_scroll_velocity(-48.0, vp, zone);
        let v_top_far = drag_edge_scroll_velocity(-200.0, vp, zone);
        assert!(v_top_inner < 0.0);
        assert!(v_top_edge < v_top_inner);
        assert!((v_top_edge + DRAG_EDGE_SCROLL_EDGE_PX_PER_SEC).abs() < 1e-6);
        assert!(v_top_beyond < v_top_edge);
        assert!((v_top_far + DRAG_EDGE_SCROLL_MAX_PX_PER_SEC).abs() < 1e-6);

        // Bottom edge is symmetric and positive.
        let v_bot_inner = drag_edge_scroll_velocity(vp - zone + 4.0, vp, zone);
        let v_bot_edge = drag_edge_scroll_velocity(vp, vp, zone);
        let v_bot_beyond = drag_edge_scroll_velocity(vp + 48.0, vp, zone);
        let v_bot_far = drag_edge_scroll_velocity(vp + 200.0, vp, zone);
        assert!((v_bot_inner + v_top_inner).abs() < 1e-6);
        assert!((v_bot_edge + v_top_edge).abs() < 1e-6);
        assert!((v_bot_beyond + v_top_beyond).abs() < 1e-6);
        assert!((v_bot_far + v_top_far).abs() < 1e-6);

        // Degenerate viewport returns 0.
        assert_eq!(drag_edge_scroll_velocity(-10.0, 0.0, zone), 0.0);
    }

    #[test]
    fn apply_drag_scroll_delta_clamps_and_expands_canvas_safely() {
        // Scrolling up clamps at 0 and never shrinks canvas height.
        let (scroll, h) = apply_drag_scroll_delta(20.0, -50.0, 400.0, 600, 1000);
        assert_eq!(scroll, 0.0);
        assert_eq!(h, 600);

        // Scrolling down within existing canvas height moves scroll without growing canvas.
        let (scroll, h) = apply_drag_scroll_delta(20.0, 60.0, 400.0, 600, 1000);
        assert_eq!(scroll, 80.0);
        assert_eq!(h, 600);

        // Scrolling down beyond current canvas grows canvas up to max_canvas_height.
        let (scroll, h) = apply_drag_scroll_delta(180.0, 100.0, 400.0, 600, 1000);
        assert_eq!(scroll, 280.0);
        assert_eq!(h, 680);

        // Never exceeds max_canvas_height.
        let (scroll, h) = apply_drag_scroll_delta(550.0, 300.0, 400.0, 680, 1000);
        assert_eq!(scroll, 600.0);
        assert_eq!(h, 1000);
    }

    #[test]
    fn classify_drop_zone_distinguishes_apps_pinned_and_outside() {
        let apps = PaneRect {
            x: 46,
            y: 56,
            width: 280,
            height: 500,
        };
        let pinned = PaneRect {
            x: 326,
            y: 56,
            width: 378,
            height: 500,
        };

        assert_eq!(
            classify_drop_zone(120.0, 200.0, apps, pinned),
            CrossPaneDropZone::AppsList
        );
        assert_eq!(
            classify_drop_zone(325.9, 200.0, apps, pinned),
            CrossPaneDropZone::AppsList
        );
        assert_eq!(
            classify_drop_zone(326.0, 200.0, apps, pinned),
            CrossPaneDropZone::PinnedBoard
        );
        assert_eq!(
            classify_drop_zone(520.0, 300.0, apps, pinned),
            CrossPaneDropZone::PinnedBoard
        );
        // Utility rail on the far left and search bar on top are outside both panes.
        assert_eq!(
            classify_drop_zone(20.0, 200.0, apps, pinned),
            CrossPaneDropZone::Outside
        );
        assert_eq!(
            classify_drop_zone(400.0, 20.0, apps, pinned),
            CrossPaneDropZone::Outside
        );
        assert_eq!(
            classify_drop_zone(f64::NAN, 200.0, apps, pinned),
            CrossPaneDropZone::Outside
        );
    }

    #[test]
    fn external_grid_drop_pins_new_app_at_target_or_nearest_free_and_moves_existing() {
        let m = PinnedBoardMetrics::for_viewport_width(372);
        let mut entries = Vec::new();

        // Pin brand-new app directly onto empty skipped cell (4, 2)
        assert_eq!(
            dragged_app_tile_size(&entries, "firefox.desktop"),
            PinnedTileSize::Big
        );
        assert_eq!(
            resolve_external_grid_drop(&entries, "firefox.desktop", 4, 2, m.columns),
            GridDropPlan::Place { col: 4, row: 2 }
        );
        assert!(pin_or_move_entry_at_grid(
            &mut entries,
            "firefox.desktop",
            4,
            2,
            m
        ));
        assert_eq!(entries.len(), 1);
        assert_eq!((entries[0].grid_col, entries[0].grid_row), (4, 2));

        // Dropping a second new app right on top of (4, 2) snaps to nearest free slot without overlap
        let plan = resolve_external_grid_drop(&entries, "foot.desktop", 4, 2, m.columns);
        assert!(matches!(plan, GridDropPlan::NearestFree { .. }));
        assert!(pin_or_move_entry_at_grid(
            &mut entries,
            "foot.desktop",
            4,
            2,
            m
        ));
        assert_eq!(entries.len(), 2);
        assert!(!cells_overlap(
            entries[0].grid_col,
            entries[0].grid_row,
            entries[0].size.cell_span(),
            entries[1].grid_col,
            entries[1].grid_row,
            entries[1].size.cell_span(),
        ));

        // Dragging an already-pinned small app from the left list preserves its Small size & moves it
        entries[1].size = PinnedTileSize::Small;
        assert_eq!(
            dragged_app_tile_size(&entries, "foot.desktop"),
            PinnedTileSize::Small
        );
        assert!(pin_or_move_entry_at_grid(
            &mut entries,
            "foot.desktop",
            0,
            0,
            m
        ));
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].size, PinnedTileSize::Small);
        assert_eq!((entries[1].grid_col, entries[1].grid_row), (0, 0));
    }

    #[test]
    fn external_free_drop_pins_new_app_at_clamped_coords_and_moves_existing() {
        let m = PinnedBoardMetrics::for_viewport_width(372);
        let mut entries = Vec::new();

        assert!(pin_or_move_entry_at_free(
            &mut entries,
            "thunar.desktop",
            142,
            195,
            m
        ));
        assert_eq!(entries.len(), 1);
        assert_eq!((entries[0].free_x, entries[0].free_y), (142, 195));

        // Dragging same app again repositions it instead of duplicating
        assert!(pin_or_move_entry_at_free(
            &mut entries,
            "thunar.desktop",
            48,
            88,
            m
        ));
        assert_eq!(entries.len(), 1);
        assert_eq!((entries[0].free_x, entries[0].free_y), (48, 88));
    }

    #[test]
    fn right_click_cancels_active_drag_without_opening_context_menu() {
        // Active pinned drag always cancels without opening context menu.
        assert_eq!(
            resolve_right_click_action(DragGestureState::Dragging, DragGestureState::Idle, true),
            RightClickAction::CancelDragOnly
        );
        assert_eq!(
            resolve_right_click_action(DragGestureState::Dragging, DragGestureState::Idle, false),
            RightClickAction::CancelDragOnly
        );

        // Active app-list drag always cancels without opening context menu.
        assert_eq!(
            resolve_right_click_action(DragGestureState::Idle, DragGestureState::Dragging, true),
            RightClickAction::CancelDragOnly
        );
        assert_eq!(
            resolve_right_click_action(DragGestureState::Idle, DragGestureState::Dragging, false),
            RightClickAction::CancelDragOnly
        );

        // Armed left-button press with primary button still held also cancels without menu.
        assert_eq!(
            resolve_right_click_action(DragGestureState::Armed, DragGestureState::Idle, true),
            RightClickAction::CancelDragOnly
        );
        assert_eq!(
            resolve_right_click_action(DragGestureState::Idle, DragGestureState::Armed, true),
            RightClickAction::CancelDragOnly
        );

        // Normal idle right-click (or stale Armed without primary button held) opens menu.
        assert_eq!(
            resolve_right_click_action(DragGestureState::Idle, DragGestureState::Idle, false),
            RightClickAction::OpenContextMenu
        );
        assert_eq!(
            resolve_right_click_action(DragGestureState::Armed, DragGestureState::Idle, false),
            RightClickAction::OpenContextMenu
        );
        assert_eq!(
            resolve_right_click_action(DragGestureState::Idle, DragGestureState::Armed, false),
            RightClickAction::OpenContextMenu
        );
    }

    #[test]
    fn already_pinned_list_drag_resolves_origin_and_returning_to_list_never_unpins() {
        let m = PinnedBoardMetrics::for_viewport_width(372);
        let mut cfg = LauncherConfig::default();
        assert!(pin_app(&mut cfg, "Firefox.desktop", m));

        // Already-pinned app resolves its matching pinned origin id (case-insensitively).
        assert_eq!(
            pinned_drag_origin_id(&cfg.pinned_items, "firefox.desktop"),
            Some("Firefox.desktop")
        );
        // Unpinned app has no pinned origin copy to dim.
        assert_eq!(
            pinned_drag_origin_id(&cfg.pinned_items, "foot.desktop"),
            None
        );

        // Dropping onto the pinned board pins/moves; returning to list or outside never unpins.
        assert_eq!(
            resolve_app_list_drop_action(CrossPaneDropZone::PinnedBoard),
            AppListDropAction::PinOrMove
        );
        assert_eq!(
            resolve_app_list_drop_action(CrossPaneDropZone::AppsList),
            AppListDropAction::CancelNoUnpin
        );
        assert_eq!(
            resolve_app_list_drop_action(CrossPaneDropZone::Outside),
            AppListDropAction::CancelNoUnpin
        );
        assert!(is_pinned(&cfg.pinned_items, "firefox.desktop"));
    }

    #[test]
    fn pinned_hover_tooltip_blocks_stale_app_after_launch_hide_and_reopen() {
        let mut hover = PinnedHoverTooltipState::new();

        // Initially disarmed before any live pointer motion.
        assert_eq!(hover.hovered_desktop_id(), None);
        assert!(!hover.should_show_tooltip(true, false, false, Some("firefox.desktop")));

        // Hovering a tile while visible arms its tooltip.
        assert!(hover.on_pointer_motion(true, false, Some("firefox.desktop")));
        assert_eq!(hover.hovered_desktop_id(), Some("firefox.desktop"));
        assert!(hover.should_show_tooltip(true, false, false, Some("firefox.desktop")));
        assert!(hover.should_show_tooltip(true, false, false, Some("Firefox.desktop")));

        // Stale coordinates for a different tile never pass.
        assert!(!hover.should_show_tooltip(true, false, false, Some("foot.desktop")));
        assert!(!hover.should_show_tooltip(true, false, false, None));

        // Clicking and hiding resets hover state; motion during close animation cannot re-arm.
        hover.reset();
        assert_eq!(hover.hovered_desktop_id(), None);
        assert!(!hover.on_pointer_motion(false, false, Some("firefox.desktop")));
        assert!(!hover.should_show_tooltip(false, false, false, Some("firefox.desktop")));

        // Reopening the launcher keeps tooltips disarmed until fresh pointer motion arrives.
        assert!(!hover.should_show_tooltip(true, false, false, Some("firefox.desktop")));

        // Fresh pointer motion onto a tile re-arms tooltips cleanly.
        assert!(hover.on_pointer_motion(true, false, Some("foot.desktop")));
        assert!(hover.should_show_tooltip(true, false, false, Some("foot.desktop")));
        assert!(!hover.should_show_tooltip(true, false, false, Some("firefox.desktop")));
    }

    #[test]
    fn pinned_hover_tooltip_disarms_on_empty_space_drag_or_keyboard_query() {
        let mut hover = PinnedHoverTooltipState::new();
        assert!(hover.on_pointer_motion(true, false, Some("thunar.desktop")));

        // Keyboard queries and active drags are always rejected.
        assert!(!hover.should_show_tooltip(true, false, true, Some("thunar.desktop")));
        assert!(!hover.should_show_tooltip(true, true, false, Some("thunar.desktop")));
        assert!(!hover.on_pointer_motion(true, true, Some("thunar.desktop")));
        assert_eq!(hover.hovered_desktop_id(), None);

        // Moving onto empty canvas space disarms tooltips immediately.
        assert!(hover.on_pointer_motion(true, false, Some("thunar.desktop")));
        assert!(!hover.on_pointer_motion(true, false, None));
        assert!(!hover.should_show_tooltip(true, false, false, Some("thunar.desktop")));
    }
}
