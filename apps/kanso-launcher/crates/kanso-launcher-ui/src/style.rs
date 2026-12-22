use kanso_launcher_core::paths::KansoLauncherPaths;
use kanso_launcher_core::taskbar::{AnchorGeometry, BevelSide};
use kanso_ui::foundation::LiveStyle;

const STATIC_LAUNCHER_CSS: &str = r#"
window.kanso-launcher-window,
window.kanso-launcher-backdrop,
window.popup,
window.popup.background,
window.menu,
window.menu.background,
window.popup decoration,
window.menu decoration {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

/* GTK reserves shadow margins on the popup decoration. A shadow on the
   menu itself would be clipped to the command area. */
window.popup decoration {
    border-radius: 10px;
    box-shadow: 0 3px 7px @kanso_shadow, 0 8px 18px @kanso_shadow;
}

.kanso-search-bar {
    padding: 12px 12px;
    background-color: transparent;
}

.kanso-action-rail {
    background-color: transparent;
    padding: 8px 6px;
}

.kanso-apps-pane {
    background-color: transparent;
    border-right: 1px solid @kanso_border;
    transition: background-color 120ms ease-out, box-shadow 120ms ease-out;
}

.kanso-apps-pane:dir(rtl) {
    border-right: none;
    border-left: 1px solid @kanso_border;
}

.kanso-apps-pane.unpin-target {
    background-color: @kanso_urgent_subtle;
    box-shadow: inset 0 0 0 1px @kanso_urgent_edge;
}

.kanso-unpin-banner {
    background-color: @kanso_bg_popover;
    border: 1px solid @kanso_urgent_edge;
    border-radius: 9px;
    box-shadow: inset 0 1px 0 @kanso_top_bevel;
    padding: 8px 12px;
    margin: 12px;
    color: @kanso_urgent;
}

.kanso-unpin-banner image,
.kanso-unpin-banner label {
    color: @kanso_urgent;
}

.kanso-pinned-pane {
    background-color: transparent;
    transition: background-color 120ms ease-out, box-shadow 120ms ease-out;
}

.kanso-pinned-pane.drop-target {
    background-color: @kanso_accent_subtle;
    box-shadow: inset 0 0 0 1px @kanso_accent_edge;
}

.kanso-drag-overlay {
    background-color: transparent;
}

.kanso-pane-header {
    background-color: transparent;
    padding: 8px 12px 4px 12px;
    min-height: 30px;
}

.kanso-pinned-header {
    padding: 8px 12px 4px 14px;
}

menu.kanso-power-menu,
menu.kanso-context-menu {
    /* Boost contrast over tiles most at half opacity, preserving both endpoints. */
    background-color: mix(@kanso_bg_popover, alpha(@kanso_bg_popover, 2), 0.4);
    border: 1px solid @kanso_shell_outline;
    border-radius: 10px;
    padding: 6px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    min-width: 0px;
}

menuitem.kanso-power-item,
menuitem.kanso-context-item {
    background-color: transparent;
    background-image: none;
    border: none;
    border-radius: 8px;
    box-shadow: none;
    outline-style: none;
    color: @kanso_fg;
    min-width: 0px;
    min-height: 34px;
    padding: 4px 10px;
    margin: 1px 0px;
    transition: background-color 120ms ease-out;
}

menuitem.kanso-power-item:hover,
menuitem.kanso-power-item:focus,
menuitem.kanso-context-item:hover,
menuitem.kanso-context-item:focus {
    background-color: @kanso_hover;
}

menuitem.kanso-power-item:active,
menuitem.kanso-context-item:active {
    background-color: @kanso_pressed;
}

menuitem.kanso-context-item.active {
    background-color: @kanso_active;
}

menuitem.kanso-context-item.active:hover,
menuitem.kanso-context-item.active:focus {
    background-color: @kanso_accent_hover;
}

menuitem.kanso-context-item:disabled,
menuitem.kanso-context-item:disabled .kanso-context-item-label,
menuitem.kanso-context-item:disabled .kanso-context-item-icon {
    color: @kanso_fg_disabled;
}

menuitem.kanso-context-item:disabled:hover,
menuitem.kanso-context-item:disabled:focus,
menuitem.kanso-context-item:disabled:active {
    background-color: transparent;
}

menuitem.kanso-power-item-danger:hover,
menuitem.kanso-power-item-danger:focus,
menuitem.kanso-context-item-danger:hover,
menuitem.kanso-context-item-danger:focus {
    background-color: @kanso_urgent_hover;
    color: @kanso_fg;
}

.kanso-power-item-icon,
.kanso-context-item-icon {
    color: @kanso_fg_muted;
}

menuitem.kanso-context-item.active .kanso-context-item-icon {
    color: @kanso_accent_text;
}

menuitem.kanso-power-item-danger:hover .kanso-power-item-icon,
menuitem.kanso-power-item-danger:focus .kanso-power-item-icon,
menuitem.kanso-context-item-danger:hover .kanso-context-item-icon,
menuitem.kanso-context-item-danger:focus .kanso-context-item-icon {
    color: @kanso_urgent;
}

.kanso-power-item-label,
.kanso-context-item-label {
    color: @kanso_fg;
}

menu.kanso-power-menu separator.kanso-power-sep,
menu.kanso-context-menu separator.kanso-context-sep {
    background-color: @kanso_border;
    min-height: 1px;
    margin: 4px 6px;
}

.kanso-scroll,
.kanso-scroll > viewport {
    background-color: transparent;
}

list.kanso-app-list {
    background-color: transparent;
    padding: 6px 4px 8px 10px;
}

list.kanso-app-list:dir(rtl) {
    padding: 6px 10px 8px 4px;
}

list.kanso-app-list row.kanso-app-row {
    padding: 4px 8px;
}

list.kanso-app-list row.drag-origin,
list.kanso-app-list row.drag-origin:hover,
list.kanso-app-list row.drag-origin:selected {
    background-color: transparent;
    border-color: transparent;
    box-shadow: none;
    opacity: 0.45;
}

list.kanso-app-list row.kanso-section-header-row,
list.kanso-app-list row.kanso-section-header-row:hover,
list.kanso-app-list row.kanso-section-header-row:active,
list.kanso-app-list row.kanso-section-header-row:selected {
    background-color: transparent;
    box-shadow: none;
    border-radius: 0px;
    min-height: 0px;
    padding: 10px 8px 4px 8px;
    margin: 0px;
}

list.kanso-app-list row.kanso-section-header-row.kanso-section-header-first {
    padding-top: 2px;
}

list.kanso-app-list row.kanso-category-section-row,
list.kanso-app-list row.kanso-category-section-row:hover,
list.kanso-app-list row.kanso-category-section-row:active,
list.kanso-app-list row.kanso-category-section-row:selected {
    background-color: transparent;
    box-shadow: none;
    border-radius: 0px;
    min-height: 0px;
    padding: 12px 8px 5px 8px;
    margin: 0px;
}

list.kanso-app-list row.kanso-category-section-row.kanso-section-header-first {
    padding-top: 4px;
}

list.kanso-app-list row.kanso-empty-row,
list.kanso-app-list row.kanso-empty-row:hover,
list.kanso-app-list row.kanso-empty-row:active,
list.kanso-app-list row.kanso-empty-row:selected {
    background-color: transparent;
    box-shadow: none;
    border-radius: 0px;
    min-height: 0px;
    padding: 0px;
    margin: 0px;
}

.kanso-category-icon {
    color: @kanso_fg_muted;
}

.kanso-category-label {
    color: @kanso_fg;
}

.kanso-category-count {
    color: @kanso_fg_muted;
}

.kanso-app-title {
    color: @kanso_fg;
}

.kanso-empty-state {
    padding: 24px 12px;
}

.kanso-pinned-board-host:focus {
    outline: none;
}

.kanso-pinned-canvas {
    background-color: transparent;
}

.kanso-pinned-empty {
    padding: 18px;
}

.kanso-pinned-tile {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    color: @kanso_fg;
    transition: background-color 120ms ease-out, border-color 120ms ease-out;
}

.kanso-pinned-tile-small {
    border-radius: 10px;
    padding: 0px;
}

.kanso-pinned-tile-big {
    border-radius: 12px;
    padding: 10px 9px 7px 9px;
}

.kanso-pinned-tile.hovered {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
}

window.keyboard-focus .kanso-pinned-tile.kb-focused {
    background-image: linear-gradient(to right, transparent, @kanso_focus_ring 10%, @kanso_focus_ring 90%, transparent),
                      radial-gradient(ellipse closest-side, @ku_key_glow, transparent);
    background-size: 24px 3px, 38px 11px;
    background-repeat: no-repeat;
    background-position: center 94%, center bottom;
}

.kanso-pinned-tile.swap-target {
    background-color: @kanso_active;
    border-color: @kanso_accent_edge;
}

.kanso-pinned-tile.dragging {
    background-color: transparent;
    border-color: transparent;
    box-shadow: none;
    opacity: 0.94;
}

.kanso-pinned-tile.dragging.unpin-ready {
    background-color: transparent;
    border-color: transparent;
    box-shadow: none;
    opacity: 0.86;
}

.kanso-pinned-tile.drag-origin {
    background-color: transparent;
    border-color: transparent;
    box-shadow: none;
    opacity: 0.38;
}

.kanso-pinned-tile-label {
    color: @kanso_fg;
}
"#;

pub(crate) fn tokens_have_visible_bevel(tokens_css: &str) -> bool {
    let mut visible = true;
    for line in tokens_css.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("@define-color") else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(after_name) = rest.strip_prefix("kanso_top_bevel") else {
            continue;
        };
        if !after_name.starts_with(char::is_whitespace) {
            continue;
        }
        let val = after_name.trim().trim_end_matches(';').trim();
        if let Some(inner) = val.strip_prefix("rgba(").and_then(|s| s.strip_suffix(')')) {
            if let Some(alpha_str) = inner.split(',').nth(3) {
                if let Ok(alpha) = alpha_str.trim().parse::<f64>() {
                    visible = alpha > 0.001;
                    continue;
                }
            }
        }
        visible = !val.eq_ignore_ascii_case("transparent");
    }
    visible
}

pub(crate) fn build_frame_css(geo: &AnchorGeometry, has_bevel: bool) -> String {
    let [r_tl, r_tr, r_br, r_bl] = geo.corner_radii;
    let [b_t, b_r, b_b, b_l] = geo.border_widths;
    let inner_r_tl = (r_tl - b_t.max(b_l)).max(0);
    let inner_r_tr = (r_tr - b_t.max(b_r)).max(0);
    let inner_r_br = (r_br - b_b.max(b_r)).max(0);
    let inner_r_bl = (r_bl - b_b.max(b_l)).max(0);
    let pinned_scroll_bottom_pad = (inner_r_br - 4).max(0);
    let pinned_scroll_right_pad = if has_bevel && geo.bevel_side == BevelSide::Right {
        2
    } else {
        0
    };

    format!(
        r#"
.kanso-launcher-frame.kanso-extruded,
.kanso-launcher-frame.kanso-extruded.seam-bottom,
.kanso-launcher-frame.kanso-extruded.seam-top,
.kanso-launcher-frame.kanso-extruded.seam-left,
.kanso-launcher-frame.kanso-extruded.seam-right,
.kanso-launcher-frame.kanso-extruded.floating,
.kanso-extruded-bevel,
.kanso-extruded-bevel.seam-bottom,
.kanso-extruded-bevel.seam-top,
.kanso-extruded-bevel.seam-left,
.kanso-extruded-bevel.seam-right,
.kanso-extruded-bevel.floating {{
    border-radius: {r_tl}px {r_tr}px {r_br}px {r_bl}px;
}}
.kanso-search-bar {{
    border-radius: {inner_r_tl}px {inner_r_tr}px 0px 0px;
}}
.kanso-action-rail {{
    border-radius: 0px 0px 0px {inner_r_bl}px;
}}
.kanso-apps-pane {{
    border-radius: 0px;
}}
.kanso-pinned-pane {{
    border-radius: 0px 0px {inner_r_br}px 0px;
}}
.kanso-pinned-pane .kanso-scroll scrollbar.vertical {{
    margin-right: {pinned_scroll_right_pad}px;
    margin-bottom: {pinned_scroll_bottom_pad}px;
}}
"#
    )
}

// The launcher's decoded icon cache has its own lifecycle. Compare against
// the last index refresh even when the file monitor has already reloaded GTK.
pub struct AppliedStyleState(Option<gtk::glib::GString>);

fn icon_theme() -> Option<gtk::glib::GString> {
    use gtk::prelude::*;
    gtk::Settings::default().and_then(|s| s.gtk_icon_theme_name())
}

fn frame(geo: &AnchorGeometry) -> impl Fn(&str) -> String {
    let geo = geo.clone();
    move |tokens| build_frame_css(&geo, tokens_have_visible_bevel(tokens))
}

pub fn create_provider(
    paths: &KansoLauncherPaths,
    geo: &AnchorGeometry,
) -> (LiveStyle, AppliedStyleState) {
    let provider = LiveStyle::with_frame(paths.kanso_config_dir(), STATIC_LAUNCHER_CSS, frame(geo));
    (provider, AppliedStyleState(icon_theme()))
}

pub fn reload_provider(
    provider: &LiveStyle,
    state: &mut AppliedStyleState,
    geo: &AnchorGeometry,
) -> bool {
    provider.update_frame(frame(geo));
    let current = icon_theme();
    let changed = state.0 != current;
    state.0 = current;
    changed
}

#[cfg(test)]
mod tests {
    use super::{build_frame_css, tokens_have_visible_bevel, STATIC_LAUNCHER_CSS};
    use kanso_launcher_core::config::LauncherConfig;
    use kanso_launcher_core::taskbar::{resolve_anchor_geometry, TaskbarEdge, TaskbarHints};
    use kanso_ui::foundation::FALLBACK_EXTRUDED;

    #[test]
    fn launcher_keeps_shared_group_labels_and_scrollbars() {
        assert!(!STATIC_LAUNCHER_CSS.contains(".ku-muted"));
        assert!(!STATIC_LAUNCHER_CSS.contains("scrollbar"));

        let search_block = STATIC_LAUNCHER_CSS
            .split(".kanso-search-bar {")
            .nth(1)
            .and_then(|s| s.split('}').next())
            .expect(".kanso-search-bar rule must exist");
        assert!(
            !search_block.contains("border-bottom"),
            "search bar must not render a bottom divider line"
        );

        let rail_block = STATIC_LAUNCHER_CSS
            .split(".kanso-action-rail {")
            .nth(1)
            .and_then(|s| s.split('}').next())
            .expect(".kanso-action-rail rule must exist");
        assert!(
            !rail_block.contains("border-right") && !rail_block.contains("border-left"),
            "action rail must not render a vertical divider to the left of the apps list"
        );
    }

    #[test]
    fn extruded_css_and_inner_pane_radii_cover_all_taskbar_edges() {
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded {"));
        assert!(FALLBACK_EXTRUDED.contains("background-color: @kanso_bg_bar;"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded-bevel.seam-bottom {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.flush-left,"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.floating {"));

        let cfg = LauncherConfig::default();

        let cases = [
            (
                TaskbarEdge::Bottom,
                "border-radius: 0px 9px 0px 0px;",
                "border-radius: 0px 0px 0px 0px;",
                "border-radius: 0px 0px 0px 0px;",
            ),
            (
                TaskbarEdge::Top,
                "border-radius: 0px 0px 0px 0px;",
                "border-radius: 0px 0px 0px 0px;",
                "border-radius: 0px 0px 9px 0px;",
            ),
            (
                TaskbarEdge::Left,
                "border-radius: 0px 0px 0px 0px;",
                "border-radius: 0px 0px 0px 0px;",
                "border-radius: 0px 0px 9px 0px;",
            ),
            (
                TaskbarEdge::Right,
                "border-radius: 0px 0px 0px 0px;",
                "border-radius: 0px 0px 0px 9px;",
                "border-radius: 0px 0px 0px 0px;",
            ),
        ];

        for (edge, expected_search_radius, expected_rail_radius, expected_pinned_radius) in cases {
            let hints = TaskbarHints {
                edge,
                ..TaskbarHints::default()
            };
            let geo = resolve_anchor_geometry(&cfg, &hints);
            let css = build_frame_css(&geo, true);

            let search_block = css
                .split(".kanso-search-bar {")
                .nth(1)
                .and_then(|s| s.split('}').next())
                .expect(".kanso-search-bar rule must exist");
            assert!(search_block.contains(expected_search_radius));

            let rail_block = css
                .split(".kanso-action-rail {")
                .nth(1)
                .and_then(|s| s.split('}').next())
                .expect(".kanso-action-rail rule must exist");
            assert!(rail_block.contains(expected_rail_radius));

            let pinned_block = css
                .split(".kanso-pinned-pane {")
                .nth(1)
                .and_then(|s| s.split('}').next())
                .expect(".kanso-pinned-pane rule must exist");
            assert!(pinned_block.contains(expected_pinned_radius));

            let scroll_block = css
                .split(".kanso-pinned-pane .kanso-scroll scrollbar.vertical {")
                .nth(1)
                .and_then(|s| s.split('}').next())
                .expect("pinned vertical scrollbar margin rule must exist");
            let expected_scroll_right = match edge {
                TaskbarEdge::Left => "margin-right: 2px;",
                TaskbarEdge::Bottom | TaskbarEdge::Top | TaskbarEdge::Right => "margin-right: 0px;",
            };
            let css_no_bevel = build_frame_css(&geo, false);
            assert!(
                css_no_bevel.contains("margin-right: 0px;"),
                "bevel disabled must not reserve 2px right scrollbar padding"
            );
            assert!(!tokens_have_visible_bevel(
                "@define-color kanso_top_bevel rgba(255, 255, 255, 0.00);"
            ));
            assert!(tokens_have_visible_bevel(
                "@define-color kanso_top_bevel rgba(255, 255, 255, 0.15);"
            ));
            let expected_scroll_margin = match edge {
                TaskbarEdge::Top | TaskbarEdge::Left => "margin-bottom: 5px;",
                TaskbarEdge::Bottom | TaskbarEdge::Right => "margin-bottom: 0px;",
            };
            assert!(scroll_block.contains(expected_scroll_right));
            assert!(scroll_block.contains(expected_scroll_margin));
        }
    }

    #[test]
    fn pinned_tiles_include_top_bevel_and_strip_chrome_while_dragging() {
        let tile_block = STATIC_LAUNCHER_CSS
            .split(".kanso-pinned-tile {")
            .nth(1)
            .and_then(|s| s.split('}').next())
            .expect(".kanso-pinned-tile rule must exist");
        assert!(
            tile_block.contains("box-shadow: inset 0 2px 0 @kanso_top_bevel;"),
            "expected .kanso-pinned-tile to include the Kanso inset top bevel"
        );

        for selector in [
            ".kanso-pinned-tile.dragging {",
            ".kanso-pinned-tile.dragging.unpin-ready {",
        ] {
            let block = STATIC_LAUNCHER_CSS
                .split(selector)
                .nth(1)
                .and_then(|s| s.split('}').next())
                .unwrap_or_else(|| panic!("{selector} rule must exist"));
            assert!(
                block.contains("background-color: transparent;"),
                "expected {selector} to have no highlight background"
            );
            assert!(
                block.contains("border-color: transparent;"),
                "expected {selector} to have no visible border"
            );
            assert!(
                block.contains("box-shadow: none;"),
                "expected {selector} to have no box-shadow"
            );
        }
    }

    #[test]
    fn pinned_tile_drag_origin_renders_borderless_transparent_copy() {
        assert!(
            !STATIC_LAUNCHER_CSS.contains(".kanso-pinned-tile.drag-origin-hidden"),
            "drag-origin-hidden must not hide the original pinned tile during drag"
        );
        let origin_block = STATIC_LAUNCHER_CSS
            .split(".kanso-pinned-tile.drag-origin {")
            .nth(1)
            .and_then(|s| s.split('}').next())
            .expect(".kanso-pinned-tile.drag-origin rule must exist");
        assert!(
            origin_block.contains("background-color: transparent;"),
            "expected .kanso-pinned-tile.drag-origin to have no highlight background"
        );
        assert!(
            origin_block.contains("border-color: transparent;"),
            "expected .kanso-pinned-tile.drag-origin to have no visible border"
        );
        assert!(
            origin_block.contains("box-shadow: none;"),
            "expected .kanso-pinned-tile.drag-origin to have no box-shadow"
        );
        let opacity_val: f64 = origin_block
            .lines()
            .find_map(|line| {
                let trimmed = line.trim();
                trimmed
                    .strip_prefix("opacity:")
                    .map(|v| v.trim().trim_end_matches(';'))
            })
            .expect("opacity property must be set on .kanso-pinned-tile.drag-origin")
            .parse()
            .expect("opacity must be a valid float");
        assert!(
            opacity_val > 0.0 && opacity_val < 1.0,
            "expected transparent copy opacity in (0.0, 1.0), got {opacity_val}"
        );

        let app_origin_block = STATIC_LAUNCHER_CSS
            .split("list.kanso-app-list row.drag-origin:selected {")
            .nth(1)
            .and_then(|s| s.split('}').next())
            .expect("list.kanso-app-list row.drag-origin rule must exist");
        assert!(
            app_origin_block.contains("background-color: transparent;"),
            "expected app list drag-origin row to have no highlight background"
        );
    }
}
