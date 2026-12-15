use kanso_notifications_core::paths::KansoNotificationPaths;
use kanso_notifications_core::taskbar::AnchorGeometry;
use kanso_ui::foundation::LiveStyle;

const STATIC_NOTIFICATIONS_CSS: &str = r#"
window.kanso-notif-center-window,
window.kanso-notif-backdrop,
window.kanso-notif-toast-window {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

/* ---------------- Center Header ---------------- */

.kanso-notif-header {
    padding: 12px 14px 10px 14px;
    min-height: 30px;
}

.kanso-notif-title {
    color: @kanso_fg;
}

.kanso-notif-count-pill {
    background-color: @kanso_active;
    color: @kanso_accent_text;
    border: 1px solid @kanso_accent_edge;
    border-radius: 999px;
    padding: 1px 7px;
    min-width: 16px;
}

/* Persistent state toggle pill (Mute / Muted) */
button.kanso-notif-dnd-btn {
    background-color: @kanso_control_bg;
    border: 1px solid @kanso_border;
    padding: 0 9px;
    min-width: 72px;
}

button.kanso-notif-dnd-btn:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
}

button.kanso-notif-dnd-btn.active {
    background-color: @kanso_active;
    border-color: @kanso_accent_edge;
    color: @kanso_accent_text;
}

.kanso-notif-undo-bar {
    background-color: @kanso_accent_subtle;
    border-top: 1px solid @kanso_accent_edge;
    padding: 6px 14px;
}

.kanso-notif-undo-label {
    color: @kanso_fg;
}

.kanso-notif-footer {
    background-color: @kanso_bg_recessed;
    padding: 7px 14px 8px 14px;
    min-height: 28px;
}

.kanso-notif-footer-note {
    color: @kanso_fg_muted;
}

.kanso-notif-archive-pill {
    background-color: @kanso_active;
    color: @kanso_accent_text;
    border-radius: 999px;
    padding: 0px 6px;
    min-width: 14px;
}

separator.kanso-notif-divider {
    background-color: @kanso_border;
    min-height: 1px;
    margin: 0px;
}

/* ---------------- Auto-Paused Inhibitor Banner ---------------- */

.kanso-notif-inhibit-banner {
    background-color: @kanso_accent_subtle;
    border-bottom: 1px solid @kanso_accent_edge;
    padding: 7px 14px;
}

.kanso-notif-inhibit-label {
    color: @kanso_fg;
}

/* ---------------- Scrollable Feed ---------------- */

scrolledwindow.kanso-notif-scroll {
    background-color: transparent;
    border: none;
}

scrolledwindow.kanso-notif-scroll viewport {
    background-color: transparent;
}

.kanso-notif-feed {
    padding: 10px 12px 12px 12px;
}

.kanso-notif-feed.scrolling {
    padding-right: 4px;
}

/* ---------------- Empty State ---------------- */

.kanso-notif-empty-box {
    padding: 28px 18px 32px 18px;
}

.kanso-notif-empty-icon {
    color: @kanso_fg_muted;
    opacity: 0.65;
}

.kanso-notif-empty-title {
    color: @kanso_fg;
}

.kanso-notif-empty-sub {
    color: @kanso_fg_muted;
}

/* ---------------- Center Notification Cards & Groups ---------------- */

.kanso-notif-card {
    background-color: @kanso_control_bg;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 10px 12px;
    color: @kanso_fg;
    transition: background-color 120ms ease, border-color 120ms ease, opacity 120ms ease;
}

.kanso-notif-card:hover,
.kanso-notif-card.hovered {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
}

.kanso-notif-card.low {
    opacity: 0.88;
}

.kanso-notif-card.low:hover,
.kanso-notif-card.low.hovered {
    opacity: 0.98;
}

.kanso-notif-card.archived {
    background-color: @kanso_subtle_hover;
    border-color: @kanso_subtle_border;
    opacity: 0.90;
}

.kanso-notif-card.archived:hover,
.kanso-notif-card.archived.hovered {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
    opacity: 0.98;
}

.kanso-notif-card.critical {
    border-color: @kanso_urgent_edge;
    box-shadow: inset 3px 0 0 @kanso_urgent;
}

.kanso-notif-card.critical:hover,
.kanso-notif-card.critical.hovered {
    background-color: @kanso_hover;
    border-color: @kanso_urgent;
    box-shadow: inset 3px 0 0 @kanso_urgent;
}

.kanso-notif-card.selected {
    border-color: @kanso_accent_edge;
    background-color: @kanso_accent_subtle;
}

.kanso-notif-card.selected:hover,
.kanso-notif-card.selected.hovered {
    border-color: @kanso_accent;
    background-color: @kanso_active;
}

.kanso-notif-unread-dot {
    background-color: @kanso_accent;
    border-radius: 999px;
    min-width: 6px;
    min-height: 6px;
}

.kanso-notif-restored-tag {
    color: @kanso_fg_muted;
}

.kanso-notif-group-header-bubble {
    background-color: @kanso_bg_elevated;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 7px 10px 7px 12px;
    color: @kanso_fg;
    transition: background-color 120ms ease, border-color 120ms ease;
}

.kanso-notif-group-header-bubble:hover,
.kanso-notif-group-header-bubble.hovered {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
}

.kanso-notif-group-header-bubble.selected {
    border-color: @kanso_accent_edge;
    background-color: @kanso_accent_subtle;
}

.kanso-notif-group-header-bubble.selected:hover,
.kanso-notif-group-header-bubble.selected.hovered {
    border-color: @kanso_accent;
    background-color: @kanso_active;
}

.kanso-notif-group-title {
    color: @kanso_fg;
}

.kanso-notif-group-count-pill {
    background-color: @kanso_hover;
    color: @kanso_fg_muted;
    border: 1px solid @kanso_border;
    border-radius: 999px;
    padding: 1px 6px;
    min-width: 14px;
}

.kanso-notif-group-chevron {
    color: @kanso_fg_muted;
}

.kanso-notif-group-toggle-bubble {
    background-color: @kanso_control_bg;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 6px 12px;
    color: @kanso_accent_text;
    transition: background-color 120ms ease, border-color 120ms ease;
}

.kanso-notif-group-toggle-bubble:hover,
.kanso-notif-group-toggle-bubble.hovered {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
}

.kanso-notif-group-toggle-bubble.selected {
    border-color: @kanso_accent_edge;
    background-color: @kanso_accent_subtle;
}

.kanso-notif-group-toggle-bubble.selected:hover,
.kanso-notif-group-toggle-bubble.selected.hovered {
    border-color: @kanso_accent;
    background-color: @kanso_active;
}

.kanso-notif-group-toggle-icon,
.kanso-notif-group-toggle-label {
    color: @kanso_accent_text;
}

/* ---------------- Floating Toast Cards ---------------- */

.kanso-notif-toast-stack {
    padding: 0px;
}

.kanso-notif-toast-card {
    background-color: @kanso_bg_popover;
    background-image: none;
    border: 1px solid @kanso_shell_outline;
    border-radius: 10px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    padding: 11px 13px;
    color: @kanso_fg;
    transition: background-image 120ms ease, border-color 120ms ease, opacity 120ms ease;
}

.kanso-notif-toast-card:hover,
.kanso-notif-toast-card.hovered {
    background-image: linear-gradient(to bottom, @kanso_hover, @kanso_hover);
    border-color: @kanso_border_hi;
}

.kanso-notif-toast-card.low {
    opacity: 0.92;
}

.kanso-notif-toast-card.low:hover,
.kanso-notif-toast-card.low.hovered {
    opacity: 1.0;
}

.kanso-notif-toast-card.critical {
    border-color: @kanso_urgent_edge;
    box-shadow: inset 0 2px 0 @kanso_top_bevel, inset 3px 0 0 @kanso_urgent;
}

.kanso-notif-toast-card.critical:hover,
.kanso-notif-toast-card.critical.hovered {
    border-color: @kanso_urgent;
}

button.kanso-notif-overflow-btn {
    background-color: @kanso_bg_popover;
    background-image: none;
    border: 1px solid @kanso_shell_outline;
    border-radius: 999px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    color: @kanso_fg;
    padding: 4px 12px;
    outline-style: none;
}

button.kanso-notif-overflow-btn:hover {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
}

/* ---------------- Card Interior Typography & Controls ---------------- */

.kanso-notif-app-name {
    color: @kanso_fg_muted;
}

.kanso-notif-time {
    color: @kanso_fg_muted;
}

.kanso-notif-expiry-ring {
    color: @kanso_accent;
}

.kanso-notif-toast-card.critical .kanso-notif-expiry-ring {
    color: @kanso_urgent;
}

.kanso-notif-summary {
    color: @kanso_fg;
}

.kanso-notif-body {
    color: @kanso_fg;
}

.kanso-notif-body link {
    color: @kanso_accent_text;
}

.kanso-notif-urgent-tag {
    background-color: @kanso_urgent_subtle;
    color: @kanso_urgent;
    border-radius: 5px;
    padding: 0px 5px;
}

/* The heading also carries an app name, a timestamp and an expiry ring. */
button.ku-icon.kanso-notif-mini-btn {
    min-width: 32px;
    min-height: 26px;
}

button.kanso-notif-expand-btn {
    color: @kanso_accent_text;
    padding: 0;
    min-height: 0;
}

button.kanso-notif-expand-btn:hover {
    text-decoration: underline;
}

.kanso-notif-tooltip {
    background-color: @kanso_bg_popover;
    border: 1px solid @kanso_shell_outline;
    border-radius: 8px;
    box-shadow: inset 0 1px 0 @kanso_top_bevel, 0 4px 12px @kanso_shadow;
    color: @kanso_fg;
    padding: 4px 9px;
}
"#;

pub fn build_frame_css(anchor: &AnchorGeometry) -> String {
    let [_, _, br, bl] = anchor.corner_radii;
    let footer_bl = (bl - 1).max(0);
    let footer_br = (br - 1).max(0);

    format!(
        r#"
.kanso-notif-footer {{
    border-radius: 0px 0px {footer_br}px {footer_bl}px;
}}
"#
    )
}

pub fn create_provider(paths: &KansoNotificationPaths, anchor: &AnchorGeometry) -> LiveStyle {
    let anchor = anchor.clone();
    LiveStyle::with_frame(paths.kanso_dir(), STATIC_NOTIFICATIONS_CSS, move |_| {
        build_frame_css(&anchor)
    })
}

pub fn reload_provider(provider: &LiveStyle, anchor: &AnchorGeometry) {
    let anchor = anchor.clone();
    provider.update_frame(move |_| build_frame_css(&anchor));
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanso_notifications_core::taskbar::{resolve_anchor_geometry, TaskbarEdge, TaskbarHints};
    use kanso_ui::foundation::FALLBACK_EXTRUDED;

    #[test]
    fn extruded_css_and_footer_radii_cover_all_taskbar_edges() {
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded {"));
        assert!(FALLBACK_EXTRUDED.contains("background-color: @kanso_bg_bar;"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.seam-bottom {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.seam-top {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.seam-left {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.seam-right {"));

        for (edge, expected_footer_radii) in [
            (TaskbarEdge::Bottom, "border-radius: 0px 0px 0px 0px;"),
            (TaskbarEdge::Top, "border-radius: 0px 0px 9px 9px;"),
            (TaskbarEdge::Right, "border-radius: 0px 0px 0px 9px;"),
            (TaskbarEdge::Left, "border-radius: 0px 0px 9px 0px;"),
        ] {
            let geo = resolve_anchor_geometry(&TaskbarHints {
                edge,
                margin_px: 0,
                ..TaskbarHints::default()
            });
            let css = build_frame_css(&geo);
            assert!(css.contains(expected_footer_radii), "{edge:?}: {css}");
            assert!(!css.contains("-1px"), "{edge:?} negative radius: {css}");
        }
    }

    #[test]
    fn static_css_defines_hovered_styles_for_list_and_toast_cards() {
        for selector in [
            ".kanso-notif-card.hovered",
            ".kanso-notif-card.low.hovered",
            ".kanso-notif-card.archived.hovered",
            ".kanso-notif-card.critical.hovered",
            ".kanso-notif-card.selected.hovered",
            ".kanso-notif-group-header-bubble.hovered",
            ".kanso-notif-group-header-bubble.selected.hovered",
            ".kanso-notif-group-toggle-bubble.hovered",
            ".kanso-notif-group-toggle-bubble.selected.hovered",
            ".kanso-notif-toast-card.hovered",
            ".kanso-notif-toast-card.low.hovered",
            ".kanso-notif-toast-card.critical.hovered",
            ".kanso-notif-expiry-ring",
            ".kanso-notif-toast-card.critical .kanso-notif-expiry-ring",
        ] {
            assert!(
                STATIC_NOTIFICATIONS_CSS.contains(selector),
                "missing hover selector: {selector}"
            );
        }
    }
}
