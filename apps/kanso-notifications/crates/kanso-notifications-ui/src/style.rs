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

/* ---------------- Center Header, Banners & Footer ---------------- */

.kanso-notif-header {
    padding: 12px 12px 8px 12px;
    min-height: 30px;
}

.kanso-notif-count-pill {
    background-color: @kanso_active;
    color: @kanso_accent_text;
    border: 1px solid @kanso_accent_edge;
    border-radius: 999px;
    padding: 0px 8px;
    min-width: 16px;
}

.kanso-notif-banner {
    margin: 4px 12px;
}

.kanso-notif-footer {
    background-color: transparent;
    padding: 8px 12px;
    min-height: 30px;
}

.kanso-notif-archive-pill {
    background-color: @kanso_active;
    color: @kanso_accent_text;
    border-radius: 999px;
    padding: 0px 8px;
    min-width: 16px;
}

/* ---------------- Scrollable Feed ---------------- */

.kanso-notif-feed {
    padding: 8px 12px 12px 12px;
}

.kanso-notif-feed.scrolling {
    padding-right: 4px;
}

.kanso-notif-feed.scrolling:dir(rtl) {
    padding-right: 12px;
    padding-left: 4px;
}

/* ---------------- Empty State ---------------- */

.kanso-notif-empty-box {
    padding: 28px 16px 32px 16px;
}

.kanso-notif-empty-icon {
    opacity: 0.65;
}

/* ---------------- Center Notification Cards & Groups ---------------- */

.kanso-notif-focus-target:focus {
    outline: none;
}

.kanso-notif-card {
    background-color: @kanso_control_bg;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 12px;
    color: @kanso_fg;
    transition: background-color 120ms ease-out, border-color 120ms ease-out, opacity 120ms ease-out;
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

.kanso-notif-card.critical:dir(rtl) {
    box-shadow: inset -3px 0 0 @kanso_urgent;
}

.kanso-notif-card.critical:hover,
.kanso-notif-card.critical.hovered {
    background-color: @kanso_hover;
    border-color: @kanso_urgent;
    box-shadow: inset 3px 0 0 @kanso_urgent;
}

.kanso-notif-card.critical:dir(rtl):hover,
.kanso-notif-card.critical.hovered:dir(rtl) {
    box-shadow: inset -3px 0 0 @kanso_urgent;
}

window.keyboard-focus .kanso-notif-card.kb-focused,
window.keyboard-focus .kanso-notif-group-header-bubble.kb-focused {
    background-color: @kanso_hover;
}

.kanso-notif-unread-dot {
    background-color: @kanso_accent;
    border-radius: 999px;
    min-width: 6px;
    min-height: 6px;
}

.kanso-notif-group-header-bubble {
    background-color: @kanso_control_bg;
    border: 1px solid @kanso_border;
    border-radius: 10px;
    padding: 8px 12px;
    color: @kanso_fg;
    transition: background-color 120ms ease-out, border-color 120ms ease-out;
}

.kanso-notif-group-header-bubble:hover,
.kanso-notif-group-header-bubble.hovered {
    background-color: @kanso_hover;
    border-color: @kanso_border_hi;
}

.kanso-notif-group-count-pill {
    background-color: @kanso_hover;
    border: 1px solid @kanso_border;
    border-radius: 999px;
    padding: 0px 8px;
    min-width: 16px;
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
    padding: 12px;
    color: @kanso_fg;
    transition: background-image 120ms ease-out, border-color 120ms ease-out, opacity 120ms ease-out;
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

.kanso-notif-toast-card.critical:dir(rtl) {
    box-shadow: inset 0 2px 0 @kanso_top_bevel, inset -3px 0 0 @kanso_urgent;
}

.kanso-notif-toast-card.critical:hover,
.kanso-notif-toast-card.critical.hovered {
    border-color: @kanso_urgent;
}

.kanso-notif-overflow-chip {
    background-color: @kanso_bg_popover;
    border: 1px solid @kanso_shell_outline;
    border-radius: 10px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
}

/* ---------------- Card Interior Accents & Tooltips ---------------- */

.kanso-notif-expiry-ring {
    color: @kanso_accent;
}

.kanso-notif-toast-card.critical .kanso-notif-expiry-ring {
    color: @kanso_urgent;
}

.kanso-notif-body link {
    color: @kanso_accent_text;
}

.kanso-notif-urgent-tag {
    background-color: @kanso_urgent_subtle;
    color: @kanso_urgent;
    border-radius: 6px;
    padding: 0px 4px;
}

.kanso-notif-tooltip {
    background-color: @kanso_bg_popover;
    border: 1px solid @kanso_shell_outline;
    border-radius: 10px;
    box-shadow: inset 0 2px 0 @kanso_top_bevel;
    color: @kanso_fg;
    padding: 4px 8px;
}
"#;

pub fn build_frame_css(anchor: &AnchorGeometry) -> String {
    let [r_tl, r_tr, r_br, r_bl] = anchor.corner_radii;

    format!(
        r#"
.kanso-notif-center-frame.kanso-extruded,
.kanso-notif-center-frame.kanso-extruded.seam-bottom,
.kanso-notif-center-frame.kanso-extruded.seam-top,
.kanso-notif-center-frame.kanso-extruded.seam-left,
.kanso-notif-center-frame.kanso-extruded.seam-right,
.kanso-notif-center-frame.kanso-extruded.flush-left,
.kanso-notif-center-frame.kanso-extruded.flush-right,
.kanso-notif-center-frame.kanso-extruded.flush-top,
.kanso-notif-center-frame.kanso-extruded.flush-bottom,
.kanso-notif-center-frame.kanso-extruded.floating {{
    border-radius: {r_tl}px {r_tr}px {r_br}px {r_bl}px;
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
    fn extruded_css_and_frame_radii_cover_all_taskbar_edges() {
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded {"));
        assert!(FALLBACK_EXTRUDED.contains("background-color: @kanso_bg_bar;"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.seam-bottom {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.seam-top {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.seam-left {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.seam-right {"));

        for (edge, expected_radii) in [
            (TaskbarEdge::Bottom, "border-radius: 10px 10px 0px 0px;"),
            (TaskbarEdge::Top, "border-radius: 0px 0px 10px 10px;"),
            (TaskbarEdge::Right, "border-radius: 10px 0px 0px 10px;"),
            (TaskbarEdge::Left, "border-radius: 0px 10px 10px 0px;"),
        ] {
            let geo = resolve_anchor_geometry(&TaskbarHints {
                edge,
                margin_px: 0,
                ..TaskbarHints::default()
            });
            let css = build_frame_css(&geo);
            assert!(css.contains(expected_radii), "{edge:?}: {css}");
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
            ".kanso-notif-group-header-bubble.hovered",
            ".kanso-notif-toast-card.hovered",
            ".kanso-notif-toast-card.low.hovered",
            ".kanso-notif-toast-card.critical.hovered",
            ".kanso-notif-overflow-chip",
            ".kanso-notif-expiry-ring",
            ".kanso-notif-toast-card.critical .kanso-notif-expiry-ring",
        ] {
            assert!(
                STATIC_NOTIFICATIONS_CSS.contains(selector),
                "missing selector: {selector}"
            );
        }
    }

    #[test]
    fn static_css_follows_design_system_surfaces_rtl_and_motion() {
        // Zero control overrides, zero dividers, zero unconditional .selected accent frames.
        for forbidden in [
            "button.",
            "scrolledwindow.",
            "scrollbar",
            "separator.",
            ".ku-",
            ".kanso-notif-card.selected",
            ".kanso-notif-group-header-bubble.selected",
            ".kanso-notif-group-toggle-bubble",
            "120ms ease,",
            "120ms ease;",
            "@kanso_bg_recessed",
            "@kanso_bg_elevated",
            "alpha(",
        ] {
            assert!(
                !STATIC_NOTIFICATIONS_CSS.contains(forbidden),
                "unexpected legacy/forbidden CSS token: {forbidden}"
            );
        }

        // Transparent footer, shared shell outline + 2px top bevel on floating surfaces & tooltips.
        let footer_block = STATIC_NOTIFICATIONS_CSS
            .split(".kanso-notif-footer {")
            .nth(1)
            .and_then(|s| s.split('}').next())
            .expect(".kanso-notif-footer rule must exist");
        assert!(footer_block.contains("background-color: transparent;"));

        let tooltip_block = STATIC_NOTIFICATIONS_CSS
            .split(".kanso-notif-tooltip {")
            .nth(1)
            .and_then(|s| s.split('}').next())
            .expect(".kanso-notif-tooltip rule must exist");
        assert!(tooltip_block.contains("border: 1px solid @kanso_shell_outline;"));
        assert!(tooltip_block.contains("box-shadow: inset 0 2px 0 @kanso_top_bevel;"));

        // RTL mirrors for critical bar and scrolling gutter.
        assert!(STATIC_NOTIFICATIONS_CSS.contains(".kanso-notif-card.critical:dir(rtl)"));
        assert!(STATIC_NOTIFICATIONS_CSS.contains(".kanso-notif-toast-card.critical:dir(rtl)"));
        assert!(STATIC_NOTIFICATIONS_CSS.contains("inset -3px 0 0 @kanso_urgent"));
        assert!(STATIC_NOTIFICATIONS_CSS.contains(".kanso-notif-feed.scrolling:dir(rtl)"));

        // Keyboard focus tint gated on window.keyboard-focus.
        assert!(
            STATIC_NOTIFICATIONS_CSS.contains("window.keyboard-focus .kanso-notif-card.kb-focused")
        );
        assert!(STATIC_NOTIFICATIONS_CSS.contains("120ms ease-out"));
    }
}
