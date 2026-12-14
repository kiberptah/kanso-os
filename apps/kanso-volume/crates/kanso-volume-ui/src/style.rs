use kanso_ui::foundation::LiveStyle;
use kanso_volume_core::paths::KansoVolumePaths;
use kanso_volume_core::taskbar::AnchorGeometry;

const STATIC_VOLUME_CSS: &str = r#"
window.kanso-volume-window,
window.kanso-volume-output-window,
window.kanso-volume-backdrop {
    background-color: transparent;
    background-image: none;
    border: none;
    box-shadow: none;
}

.kanso-volume-section-header {
    padding: 14px 18px 4px;
    color: @kanso_fg;
}

scrolledwindow.kanso-volume-scroll {
    background-color: transparent;
    border: none;
}

scrolledwindow.kanso-volume-scroll viewport {
    background-color: transparent;
}

scrolledwindow.kanso-volume-scroll scrollbar,
scrolledwindow.kanso-volume-scroll scrollbar:hover {
    margin: 4px 4px 4px 0px;
}

.kanso-volume-apps-list {
    padding: 6px 12px 10px 12px;
}

.kanso-volume-empty-box {
    padding: 18px 16px;
}

.kanso-volume-empty-label {
    color: @kanso_fg_muted;
}

.kanso-volume-app-row {
    padding: 4px 6px;
}

.kanso-volume-app-title {
    color: @kanso_fg;
}

.kanso-volume-muted-label {
    color: @kanso_fg_muted;
}

.kanso-volume-pct {
    color: @kanso_fg_muted;
    min-width: 40px;
}

separator.kanso-volume-divider {
    background-color: @kanso_border;
    min-height: 1px;
    margin: 0px;
}

.kanso-volume-master-section {
    background-color: transparent;
    padding: 10px 12px 12px 12px;
}

.kanso-volume-device-label {
    color: @kanso_fg;
}

button.ku-button.kanso-volume-output-btn {
    border: 1px solid transparent;
    padding: 0 6px;
}

/* A single output is a read-only device label. */
button.ku-button.kanso-volume-output-btn:disabled {
    color: @kanso_fg;
    opacity: 1;
    background: transparent;
}

button.ku-button.kanso-volume-output-btn.expanded {
    background: @window_bg_color;
    border-color: transparent @kanso_border @kanso_border;
    border-radius: 0 0 9px 9px;
}

.kanso-volume-output-icon,
.kanso-volume-chevron {
    color: @kanso_fg_muted;
}

.kanso-volume-output-drawer {
    background-color: @window_bg_color;
    border-color: @kanso_border;
    border-radius: 8px 8px 0px 0px;
    border-bottom-width: 0px;
    box-shadow: inset 0px 2px 0 @kanso_top_bevel;
    padding: 10px 4px;
}

scrolledwindow.kanso-volume-output-scroll {
    background-color: transparent;
    border: none;
}

scrolledwindow.kanso-volume-output-scroll viewport {
    background-color: transparent;
}

scrolledwindow.kanso-volume-output-scroll scrollbar,
scrolledwindow.kanso-volume-output-scroll scrollbar:hover {
    margin: 2px 0px 2px 3px;
}

.kanso-volume-output-list {
    background-color: transparent;
    border: none;
    border-radius: 0px;
    padding: 0px;
    margin: 0px;
}

button.ku-choice.kanso-volume-output-row {
    padding: 2px 8px;
}

button.ku-choice.output-cursor { box-shadow: inset 3px 0 @kanso_focus_ring; }
button.ku-choice.output-cursor:dir(rtl) { box-shadow: inset -3px 0 @kanso_focus_ring; }

button.kanso-volume-mute-btn.muted,
button.kanso-volume-mic-btn.muted {
    color: @kanso_urgent;
    background-color: @kanso_urgent_subtle;
    border-color: @kanso_urgent_edge;
}

button.kanso-volume-mute-btn.muted:hover,
button.kanso-volume-mic-btn.muted:hover {
    background-color: @kanso_urgent_hover;
    border-color: @kanso_urgent;
}

scale.kanso-volume-slider marks indicator {
    color: @kanso_control_edge;
    min-height: 5px;
    min-width: 1px;
}

scale.ku-scale.kanso-volume-slider.muted contents trough highlight {
    background: @kanso_border_hi;
}
"#;

pub fn build_frame_css(anchor: &AnchorGeometry) -> String {
    let [_, _, br, bl] = anchor.corner_radii;
    let master_bl = (bl - 1).max(0);
    let master_br = (br - 1).max(0);

    format!(
        r#"
.kanso-volume-master-section {{
    border-radius: 0px 0px {master_br}px {master_bl}px;
}}
"#
    )
}

pub fn create_provider(paths: &KansoVolumePaths, anchor: &AnchorGeometry) -> LiveStyle {
    let anchor = anchor.clone();
    LiveStyle::with_frame(paths.kanso_dir(), STATIC_VOLUME_CSS, move |_| {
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
    use kanso_ui::foundation::FALLBACK_EXTRUDED;
    use kanso_volume_core::taskbar::{resolve_anchor_geometry, TaskbarEdge, TaskbarHints};

    #[test]
    fn only_shell_clearance_is_specific_to_volume_scrollbars() {
        let rules: Vec<_> = STATIC_VOLUME_CSS
            .split('}')
            .filter_map(|block| block.split_once('{'))
            .filter(|(selector, _)| selector.contains("scrollbar"))
            .map(|(_, declarations)| declarations.trim())
            .collect();
        assert_eq!(
            rules,
            ["margin: 4px 4px 4px 0px;", "margin: 2px 0px 2px 3px;"]
        );
    }

    #[test]
    fn extruded_css_and_master_section_radii_cover_all_edges() {
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded {"));
        assert!(FALLBACK_EXTRUDED.contains("background-color: @kanso_bg_bar;"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.seam-bottom {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.seam-top {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.seam-left {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.seam-right {"));
        assert!(FALLBACK_EXTRUDED.contains(".kanso-extruded.floating {"));

        for (edge, expected_master_radii) in [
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
            assert!(css.contains(expected_master_radii), "{edge:?}: {css}");
            assert!(!css.contains("-1px"), "{edge:?} negative radius: {css}");
        }

        let floating = resolve_anchor_geometry(&TaskbarHints {
            edge: TaskbarEdge::Bottom,
            margin_px: 4,
            ..TaskbarHints::default()
        });
        let float_css = build_frame_css(&floating);
        assert!(float_css.contains("border-radius: 0px 0px 9px 9px;"));
    }
}
