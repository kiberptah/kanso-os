use crate::pages::{bind_setting_label_highlight, quiet_setting_row as make_setting_row};
use gtk::pango::EllipsizeMode;
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, EventBox, FlowBox, IconSize, Image, Label, Orientation,
    SelectionMode,
};
use kanso_settings_core::audio_routing::{
    clean_device_label, find_pro_audio_preview_candidates, sanitize_id, stable_source_device_match,
    AudioDiagnostics, InputSplit, OutputMirror, OutputSplit, OutputSplitPair, RouterStatus,
    VirtualChannel,
};
use kanso_settings_core::sound::SoundSnapshot;
use kanso_ui::{self as ui, settings::toggle, Action, Dropdown};
use std::cell::RefCell;
use std::rc::Rc;

/* ── Inline Stereo Pair Split Builder ─────────────────────────────────────── */

#[derive(Debug, Clone)]
pub struct SplitBuilderDraft {
    pub editing_id: Option<String>,
    pub device_match: String,
    pub device_label: String,
    pub test_node_name: String,
    pub channel_count: usize,
    pub profile_mode: String,
    pub pairs: Vec<OutputSplitPair>,
    /// `Some((card_index, current_profile))` when the device exposes an available `pro-audio`
    /// profile and is not currently using it, allowing an inline one-click preview switch.
    pub pro_audio_preview_card: Option<(u32, String)>,
    /// True while waiting for the card's `pro-output-*` sink to appear after clicking Apply.
    pub pro_audio_switching: bool,
    /// Previous `(card_index, profile_name)` to restore cleanly if the user cancels after previewing Pro Audio.
    pub revert_profile_on_cancel: Option<(u32, String)>,
}

impl SplitBuilderDraft {
    pub fn into_output_split(self, existing_ids: &[String]) -> OutputSplit {
        let base_id = self
            .editing_id
            .clone()
            .unwrap_or_else(|| format!("{}-out", sanitize_id(&self.device_label)));
        let id = if self.editing_id.is_some() {
            base_id
        } else {
            kanso_settings_core::audio_routing::unique_id(&base_id, existing_ids)
        };
        let mut used_pair_ids: Vec<String> = Vec::new();
        let pairs = self
            .pairs
            .into_iter()
            .enumerate()
            .map(|(i, mut pair)| {
                let raw_pid = if pair.id.trim().is_empty() {
                    format!("pair-{}", i + 1)
                } else {
                    pair.id.clone()
                };
                let pid = kanso_settings_core::audio_routing::unique_id(&raw_pid, &used_pair_ids);
                used_pair_ids.push(pid.clone());
                pair.id = pid;
                if pair.name.trim().is_empty() {
                    let ch_l = pair.channels.first().copied().unwrap_or(0) + 1;
                    let ch_r = pair.channels.get(1).copied().unwrap_or(1) + 1;
                    pair.name = format!("{} Output ({ch_l}-{ch_r})", self.device_label);
                }
                if pair.icon != "audio-headphones-symbolic" {
                    pair.icon = "audio-speakers-symbolic".to_string();
                }
                pair
            })
            .collect();

        OutputSplit {
            id,
            enabled: true,
            device_match: self.device_match,
            device_label: self.device_label,
            profile_mode: if self.profile_mode == "current" || self.profile_mode == "keep" {
                "current".to_string()
            } else {
                "pro-audio".to_string()
            },
            hide_parent: true,
            pairs,
        }
    }
}

pub struct SplitBuilderCallbacks {
    pub on_test_channel: Rc<dyn Fn(String, u32, u32, &'static str)>,
    pub on_preview_pro_audio: Rc<dyn Fn()>,
    pub on_apply: Rc<dyn Fn(SplitBuilderDraft)>,
    pub on_remove: Rc<dyn Fn(String)>,
    pub on_cancel: Rc<dyn Fn()>,
}

pub fn render_split_builder(
    container: &GtkBox,
    draft_cell: &Rc<RefCell<Option<SplitBuilderDraft>>>,
    callbacks: SplitBuilderCallbacks,
) {
    for child in container.children() {
        container.remove(&child);
    }
    let Some(draft_snapshot) = draft_cell.borrow().clone() else {
        container.set_visible(false);
        return;
    };

    container.set_visible(true);
    let ch_count = draft_snapshot.channel_count.max(2);
    let ch_labels: Vec<String> = (1..=ch_count).map(|n| format!("Ch {n}")).collect();
    let ch_refs: Vec<&str> = ch_labels.iter().map(String::as_str).collect();

    // Header row
    let hdr = GtkBox::new(Orientation::Horizontal, 8);
    let title = Label::new(Some(&format!(
        "Split Stereo Pairs — {}",
        draft_snapshot.device_label
    )));
    title.set_halign(Align::Start);
    title.set_xalign(0.0);
    title.set_hexpand(true);
    title.set_ellipsize(EllipsizeMode::End);
    title.style_context().add_class("kanso-body-strong");

    let close_btn = Button::new();
    close_btn.set_relief(gtk::ReliefStyle::None);
    close_btn.set_focus_on_click(false);
    close_btn.set_tooltip_text(Some("Close pair builder"));
    ui::set_action(&close_btn, Action::Quiet);
    close_btn.style_context().add_class("ku-icon");
    close_btn.style_context().add_class("ku-compact");
    let close_icon = Image::from_icon_name(Some("window-close-symbolic"), IconSize::Menu);
    close_icon.set_pixel_size(14);
    close_btn.set_image(Some(&close_icon));
    {
        let on_cancel = Rc::clone(&callbacks.on_cancel);
        close_btn.connect_clicked(move |_| on_cancel());
    }
    hdr.pack_start(&title, true, true, 0);
    hdr.pack_end(&close_btn, false, false, 0);
    container.pack_start(&hdr, false, false, 0);

    let hint = Label::new(Some(
        "Assign hardware output channels to virtual stereo devices.",
    ));
    hint.set_halign(Align::Start);
    hint.set_xalign(0.0);
    hint.set_line_wrap(true);
    hint.style_context().add_class("kanso-caption");
    hint.style_context().add_class("kanso-muted");
    container.pack_start(&hint, false, false, 0);

    // Pair rows
    let pairs_box = GtkBox::new(Orientation::Vertical, 8);
    let pair_total = draft_snapshot.pairs.len();
    for (idx, pair) in draft_snapshot.pairs.iter().enumerate() {
        let pair_card = GtkBox::new(Orientation::Vertical, 6);
        pair_card.style_context().add_class("kanso-sound-pair-row");

        // Top line: Icon toggle + Name entry + Remove button
        let top = GtkBox::new(Orientation::Horizontal, 8);
        let is_hp = pair.icon == "audio-headphones-symbolic";
        let icon_btn = Button::new();
        icon_btn.set_relief(gtk::ReliefStyle::None);
        icon_btn.set_focus_on_click(false);
        ui::set_action(&icon_btn, Action::Quiet);
        icon_btn.style_context().add_class("ku-icon");
        icon_btn.style_context().add_class("ku-compact");
        icon_btn.set_tooltip_text(Some(if is_hp {
            "Icon: Headphones (click to switch to Speakers)"
        } else {
            "Icon: Speakers (click to switch to Headphones)"
        }));
        let icon_img = Image::from_icon_name(
            Some(if is_hp {
                "audio-headphones-symbolic"
            } else {
                "audio-speakers-symbolic"
            }),
            IconSize::Menu,
        );
        icon_img.set_pixel_size(16);
        icon_btn.set_image(Some(&icon_img));
        {
            let dcell = Rc::clone(draft_cell);
            let img = icon_img.clone();
            icon_btn.connect_clicked(move |btn| {
                if let Some(d) = dcell.borrow_mut().as_mut() {
                    if let Some(p) = d.pairs.get_mut(idx) {
                        if p.icon == "audio-headphones-symbolic" {
                            p.icon = "audio-speakers-symbolic".to_string();
                            img.set_from_icon_name(Some("audio-speakers-symbolic"), IconSize::Menu);
                            btn.set_tooltip_text(Some(
                                "Icon: Speakers (click to switch to Headphones)",
                            ));
                        } else {
                            p.icon = "audio-headphones-symbolic".to_string();
                            img.set_from_icon_name(
                                Some("audio-headphones-symbolic"),
                                IconSize::Menu,
                            );
                            btn.set_tooltip_text(Some(
                                "Icon: Headphones (click to switch to Speakers)",
                            ));
                        }
                    }
                }
            });
        }

        let name_entry = ui::entry();
        name_entry.set_hexpand(true);
        name_entry.set_text(&pair.name);
        name_entry.set_placeholder_text(Some("Output name (e.g. Monitors, Headphones)"));
        {
            let dcell = Rc::clone(draft_cell);
            name_entry.connect_changed(move |e| {
                if let Some(d) = dcell.borrow_mut().as_mut() {
                    if let Some(p) = d.pairs.get_mut(idx) {
                        p.name = e.text().to_string();
                    }
                }
            });
        }

        let del_btn = Button::new();
        del_btn.set_relief(gtk::ReliefStyle::None);
        del_btn.set_focus_on_click(false);
        del_btn.set_tooltip_text(Some("Remove stereo pair"));
        ui::set_action(&del_btn, Action::Quiet);
        del_btn.style_context().add_class("ku-icon");
        del_btn.style_context().add_class("ku-compact");
        del_btn.set_sensitive(pair_total > 1);
        let del_img = Image::from_icon_name(Some("edit-delete-symbolic"), IconSize::Menu);
        del_img.set_pixel_size(14);
        del_btn.set_image(Some(&del_img));
        {
            let dcell = Rc::clone(draft_cell);
            let cont = container.clone();
            let on_test = Rc::clone(&callbacks.on_test_channel);
            let on_preview_pro = Rc::clone(&callbacks.on_preview_pro_audio);
            let on_apply = Rc::clone(&callbacks.on_apply);
            let on_remove = Rc::clone(&callbacks.on_remove);
            let on_cancel = Rc::clone(&callbacks.on_cancel);
            del_btn.connect_clicked(move |_| {
                let removed = {
                    let mut guard = dcell.borrow_mut();
                    if let Some(d) = guard.as_mut() {
                        if d.pairs.len() > 1 && idx < d.pairs.len() {
                            d.pairs.remove(idx);
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if removed {
                    render_split_builder(
                        &cont,
                        &dcell,
                        SplitBuilderCallbacks {
                            on_test_channel: Rc::clone(&on_test),
                            on_preview_pro_audio: Rc::clone(&on_preview_pro),
                            on_apply: Rc::clone(&on_apply),
                            on_remove: Rc::clone(&on_remove),
                            on_cancel: Rc::clone(&on_cancel),
                        },
                    );
                }
            });
        }

        top.pack_start(&icon_btn, false, false, 0);
        top.pack_start(&name_entry, true, true, 0);
        top.pack_end(&del_btn, false, false, 0);
        pair_card.pack_start(&top, false, false, 0);

        // Bottom line: L dropdown, R dropdown, Test L, Test R
        let bottom = GtkBox::new(Orientation::Horizontal, 8);
        let cur_l = pair.channels.first().copied().unwrap_or(0) as usize;
        let cur_r = pair.channels.get(1).copied().unwrap_or(1) as usize;

        let l_lbl = Label::new(Some("Left"));
        l_lbl.style_context().add_class("kanso-caption");
        l_lbl.style_context().add_class("kanso-muted");
        let l_dd = Dropdown::new(
            &ch_refs,
            ch_labels.get(cur_l).map(String::as_str).unwrap_or("Ch 1"),
        );
        l_dd.set_width(82);
        {
            let dcell = Rc::clone(draft_cell);
            l_dd.connect_selected(move |ch_i, _| {
                if let Some(d) = dcell.borrow_mut().as_mut() {
                    if let Some(p) = d.pairs.get_mut(idx) {
                        if p.channels.is_empty() {
                            p.channels.push(ch_i as u32);
                        } else {
                            p.channels[0] = ch_i as u32;
                        }
                    }
                }
            });
        }

        let r_lbl = Label::new(Some("Right"));
        r_lbl.style_context().add_class("kanso-caption");
        r_lbl.style_context().add_class("kanso-muted");
        let r_dd = Dropdown::new(
            &ch_refs,
            ch_labels.get(cur_r).map(String::as_str).unwrap_or("Ch 2"),
        );
        r_dd.set_width(82);
        {
            let dcell = Rc::clone(draft_cell);
            r_dd.connect_selected(move |ch_i, _| {
                if let Some(d) = dcell.borrow_mut().as_mut() {
                    if let Some(p) = d.pairs.get_mut(idx) {
                        while p.channels.len() < 2 {
                            p.channels.push(ch_i as u32);
                        }
                        p.channels[1] = ch_i as u32;
                    }
                }
            });
        }

        let test_l_btn = make_compact_play_btn(
            "Test L",
            "Play test chime on this pair's Left hardware channel",
        );
        {
            let dcell = Rc::clone(draft_cell);
            let on_test = Rc::clone(&callbacks.on_test_channel);
            test_l_btn.connect_clicked(move |_| {
                let target = dcell.borrow().as_ref().and_then(|d| {
                    d.pairs.get(idx).map(|p| {
                        let ch0 = p.channels.first().copied().unwrap_or(0);
                        let ch1 = p.channels.get(1).copied().unwrap_or(ch0);
                        (d.test_node_name.clone(), ch0, ch1)
                    })
                });
                if let Some((node, ch0, ch1)) = target {
                    on_test(node, ch0, ch1, "left");
                }
            });
        }

        let test_r_btn = make_compact_play_btn(
            "Test R",
            "Play test chime on this pair's Right hardware channel",
        );
        {
            let dcell = Rc::clone(draft_cell);
            let on_test = Rc::clone(&callbacks.on_test_channel);
            test_r_btn.connect_clicked(move |_| {
                let target = dcell.borrow().as_ref().and_then(|d| {
                    d.pairs.get(idx).map(|p| {
                        let ch0 = p.channels.first().copied().unwrap_or(0);
                        let ch1 = p.channels.get(1).copied().unwrap_or(ch0);
                        (d.test_node_name.clone(), ch0, ch1)
                    })
                });
                if let Some((node, ch0, ch1)) = target {
                    on_test(node, ch0, ch1, "right");
                }
            });
        }

        bottom.pack_start(&l_lbl, false, false, 0);
        bottom.pack_start(&l_dd.button, false, false, 0);
        bottom.pack_start(&r_lbl, false, false, 0);
        bottom.pack_start(&r_dd.button, false, false, 0);
        bottom.pack_end(&test_r_btn, false, false, 0);
        bottom.pack_end(&test_l_btn, false, false, 0);
        pair_card.pack_start(&bottom, false, false, 0);

        pairs_box.pack_start(&pair_card, false, false, 0);
    }
    container.pack_start(&pairs_box, false, false, 0);

    // Contextual Pro Audio preview hint (only when card supports Pro Audio and isn't using it yet)
    if draft_snapshot.pro_audio_preview_card.is_some() {
        let pro_hint_row = GtkBox::new(Orientation::Horizontal, 8);
        pro_hint_row
            .style_context()
            .add_class("kanso-sound-pair-row");

        let info_icon = Image::from_icon_name(Some("dialog-information-symbolic"), IconSize::Menu);
        info_icon.set_pixel_size(14);
        info_icon.set_valign(Align::Center);
        info_icon.style_context().add_class("kanso-muted");

        let pro_hint_lbl = Label::new(Some("Missing channels? Try applying \"Pro Audio\" first."));
        pro_hint_lbl.set_halign(Align::Start);
        pro_hint_lbl.set_xalign(0.0);
        pro_hint_lbl.set_hexpand(true);
        pro_hint_lbl.set_line_wrap(true);
        pro_hint_lbl.style_context().add_class("kanso-caption");
        pro_hint_lbl.style_context().add_class("kanso-muted");

        let pro_apply_btn = Button::with_label(if draft_snapshot.pro_audio_switching {
            "Switching…"
        } else {
            "Apply"
        });
        pro_apply_btn.set_focus_on_click(false);
        pro_apply_btn.set_valign(Align::Center);
        pro_apply_btn.set_sensitive(!draft_snapshot.pro_audio_switching);
        ui::set_action(&pro_apply_btn, Action::Secondary);
        pro_apply_btn.set_tooltip_text(Some(
            "Switch this interface to Pro Audio now to reveal all hardware channels for splitting and testing (reverts if you Cancel)",
        ));
        {
            let on_preview_pro = Rc::clone(&callbacks.on_preview_pro_audio);
            pro_apply_btn.connect_clicked(move |_| on_preview_pro());
        }

        pro_hint_row.pack_start(&info_icon, false, false, 0);
        pro_hint_row.pack_start(&pro_hint_lbl, true, true, 0);
        pro_hint_row.pack_end(&pro_apply_btn, false, false, 0);
        container.pack_start(&pro_hint_row, false, false, 0);
    }

    // Add Pair + Profile Mode row
    let opts_row = GtkBox::new(Orientation::Horizontal, 8);
    let add_pair_btn = Button::new();
    let add_pair_box = GtkBox::new(Orientation::Horizontal, 6);
    let add_icon = Image::from_icon_name(Some("list-add-symbolic"), IconSize::Menu);
    add_icon.set_pixel_size(14);
    add_pair_box.pack_start(&add_icon, false, false, 0);
    add_pair_box.pack_start(&Label::new(Some("Add Pair")), false, false, 0);
    add_pair_btn.add(&add_pair_box);
    add_pair_btn.set_focus_on_click(false);
    ui::set_action(&add_pair_btn, Action::Secondary);
    {
        let dcell = Rc::clone(draft_cell);
        let cont = container.clone();
        let on_test = Rc::clone(&callbacks.on_test_channel);
        let on_preview_pro = Rc::clone(&callbacks.on_preview_pro_audio);
        let on_apply = Rc::clone(&callbacks.on_apply);
        let on_remove = Rc::clone(&callbacks.on_remove);
        let on_cancel = Rc::clone(&callbacks.on_cancel);
        add_pair_btn.connect_clicked(move |_| {
            {
                let mut guard = dcell.borrow_mut();
                if let Some(d) = guard.as_mut() {
                    let next_l = (d.pairs.len() * 2).min(ch_count.saturating_sub(2)) as u32;
                    let next_r = (next_l + 1).min(ch_count.saturating_sub(1) as u32);
                    let n = d.pairs.len() + 1;
                    d.pairs.push(OutputSplitPair {
                        id: format!("pair-{n}"),
                        name: format!("{} Out ({}-{})", d.device_label, next_l + 1, next_r + 1),
                        icon: "audio-speakers-symbolic".to_string(),
                        channels: vec![next_l, next_r],
                    });
                }
            }
            render_split_builder(
                &cont,
                &dcell,
                SplitBuilderCallbacks {
                    on_test_channel: Rc::clone(&on_test),
                    on_preview_pro_audio: Rc::clone(&on_preview_pro),
                    on_apply: Rc::clone(&on_apply),
                    on_remove: Rc::clone(&on_remove),
                    on_cancel: Rc::clone(&on_cancel),
                },
            );
        });
    }

    let prof_lbl = Label::new(Some("Profile:"));
    prof_lbl.style_context().add_class("kanso-caption");
    prof_lbl.style_context().add_class("kanso-muted");
    let prof_options = ["Pro Audio (Recommended)", "Keep Current Profile"];
    let cur_prof =
        if draft_snapshot.profile_mode == "current" || draft_snapshot.profile_mode == "keep" {
            prof_options[1]
        } else {
            prof_options[0]
        };
    let prof_dd = Dropdown::new(&prof_options, cur_prof);
    prof_dd.set_width(196);
    {
        let dcell = Rc::clone(draft_cell);
        prof_dd.connect_selected(move |idx, _| {
            if let Some(d) = dcell.borrow_mut().as_mut() {
                d.profile_mode = if idx == 1 {
                    "current".to_string()
                } else {
                    "pro-audio".to_string()
                };
            }
        });
    }

    let prof_help = EventBox::new();
    prof_help.set_visible_window(false);
    prof_help.set_valign(Align::Center);
    prof_help.set_size_request(22, 22);
    prof_help.set_tooltip_text(Some(
        "Pro Audio (Recommended): Uses raw hardware channels with lower latency and exposes every physical output cleanly.\n\nKeep Current Profile: Splits your existing surround profile without switching modes. Only needed if your interface has hardware volume controls that disappear in Pro Audio.",
    ));
    let prof_help_icon = Image::from_icon_name(Some("dialog-question-symbolic"), IconSize::Menu);
    prof_help_icon.set_pixel_size(16);
    prof_help_icon.style_context().add_class("kanso-muted");
    prof_help.add(&prof_help_icon);

    opts_row.pack_start(&add_pair_btn, false, false, 0);
    opts_row.pack_end(&prof_help, false, false, 0);
    opts_row.pack_end(&prof_dd.button, false, false, 0);
    opts_row.pack_end(&prof_lbl, false, false, 0);
    container.pack_start(&opts_row, false, false, 0);

    // Footer buttons: Apply Split / Remove Split / Cancel
    let footer_row = GtkBox::new(Orientation::Horizontal, 8);
    let apply_btn = Button::with_label("Apply Split");
    apply_btn.set_focus_on_click(false);
    ui::set_action(&apply_btn, Action::Primary);
    {
        let dcell = Rc::clone(draft_cell);
        let on_apply = Rc::clone(&callbacks.on_apply);
        apply_btn.connect_clicked(move |_| {
            let draft_opt = dcell.borrow().clone();
            if let Some(draft) = draft_opt {
                on_apply(draft);
            }
        });
    }

    let cancel_btn = Button::with_label("Cancel");
    cancel_btn.set_focus_on_click(false);
    ui::set_action(&cancel_btn, Action::Secondary);
    {
        let on_cancel = Rc::clone(&callbacks.on_cancel);
        cancel_btn.connect_clicked(move |_| on_cancel());
    }

    if let Some(edit_id) = draft_snapshot.editing_id.clone() {
        let remove_btn = Button::with_label("Remove Split");
        remove_btn.set_focus_on_click(false);
        ui::set_action(&remove_btn, Action::Destructive);
        let on_remove = Rc::clone(&callbacks.on_remove);
        remove_btn.connect_clicked(move |_| on_remove(edit_id.clone()));
        footer_row.pack_start(&remove_btn, false, false, 0);
    }

    footer_row.pack_end(&apply_btn, false, false, 0);
    footer_row.pack_end(&cancel_btn, false, false, 0);
    container.pack_start(&footer_row, false, false, 0);

    container.foreach(|child| child.show_all());
}

fn make_compact_play_btn(label: &str, tooltip: &str) -> Button {
    let btn = Button::new();
    btn.set_focus_on_click(false);
    btn.set_tooltip_text(Some(tooltip));
    ui::set_action(&btn, Action::Secondary);
    btn.style_context().add_class("ku-compact");
    let bx = GtkBox::new(Orientation::Horizontal, 4);
    let icon = Image::from_icon_name(Some("media-playback-start-symbolic"), IconSize::Menu);
    icon.set_pixel_size(12);
    let lbl = Label::new(Some(label));
    lbl.style_context().add_class("kanso-caption-strong");
    bx.pack_start(&icon, false, false, 0);
    bx.pack_start(&lbl, false, false, 0);
    btn.add(&bx);
    btn
}

/* ── Add Virtual Device Inline Template Chooser & Forms ───────────────────── */

#[derive(Debug, Clone)]
pub enum VirtualAddView {
    Hidden,
    Templates,
    PickSplitDevice,
    MonoMicForm,
    MirrorForm {
        editing_id: Option<String>,
        name: String,
        targets: Vec<String>,
        latency_compensate: bool,
    },
    VirtualChannelForm {
        editing_id: Option<String>,
        name: String,
        role: String,
        target_sink: String,
    },
}

pub struct VirtualAddCallbacks {
    pub on_change_view: Rc<dyn Fn(VirtualAddView)>,
    pub on_open_split_for_sink: Rc<dyn Fn(u32)>,
    pub on_switch_card_pro_audio: Rc<dyn Fn(u32)>,
    pub on_create_mono_mic: Rc<dyn Fn(InputSplit)>,
    pub on_save_mirror: Rc<dyn Fn(Option<String>, OutputMirror)>,
    pub on_save_vchan: Rc<dyn Fn(Option<String>, VirtualChannel)>,
}

pub fn render_virtual_add_panel(
    container: &GtkBox,
    view: &VirtualAddView,
    snapshot: &SoundSnapshot,
    callbacks: VirtualAddCallbacks,
) {
    for child in container.children() {
        container.remove(&child);
    }

    match view {
        VirtualAddView::Hidden => {
            container.set_visible(false);
            return;
        }
        VirtualAddView::Templates => {
            container.set_visible(true);
            let hdr = GtkBox::new(Orientation::Horizontal, 8);
            let title = Label::new(Some("Choose Virtual Device Template"));
            title.set_halign(Align::Start);
            title.set_hexpand(true);
            title.style_context().add_class("kanso-body-strong");
            hdr.pack_start(&title, true, true, 0);
            container.pack_start(&hdr, false, false, 0);

            let templates: [(&str, &str, &str, VirtualAddView); 4] = [
                (
                    "view-dual-symbolic",
                    "Split Stereo Pairs",
                    "Turn a multi-channel interface into separate Speakers & Headphones devices",
                    VirtualAddView::PickSplitDevice,
                ),
                (
                    "audio-input-microphone-symbolic",
                    "Mono Mic Extractor",
                    "Extract a single XLR channel into a centered mono microphone",
                    VirtualAddView::MonoMicForm,
                ),
                (
                    "audio-speakers-symbolic",
                    "Simultaneous Output (Mirror)",
                    "Play audio to two or more output devices at the same time",
                    VirtualAddView::MirrorForm {
                        editing_id: None,
                        name: "Simultaneous Output".to_string(),
                        targets: Vec::new(),
                        latency_compensate: true,
                    },
                ),
                (
                    "applications-games-symbolic",
                    "App Category Mixer Channel",
                    "Create a dedicated virtual volume bus (Game, Voice, Media, Stream)",
                    VirtualAddView::VirtualChannelForm {
                        editing_id: None,
                        name: "Game Audio".to_string(),
                        role: "game".to_string(),
                        target_sink: String::new(),
                    },
                ),
            ];

            for (icon, title_txt, desc_txt, next_view) in templates {
                let btn = Button::new();
                btn.set_relief(gtk::ReliefStyle::None);
                btn.set_focus_on_click(false);
                ui::set_action(&btn, Action::Secondary);
                btn.style_context().add_class("kanso-sound-template-btn");

                let row = GtkBox::new(Orientation::Horizontal, 10);
                let img = Image::from_icon_name(Some(icon), IconSize::Menu);
                img.set_pixel_size(18);
                img.set_valign(Align::Center);

                let text = GtkBox::new(Orientation::Vertical, 2);
                text.set_hexpand(true);
                let t = Label::new(Some(title_txt));
                t.set_halign(Align::Start);
                t.set_xalign(0.0);
                t.style_context().add_class("kanso-body-strong");
                let d = Label::new(Some(desc_txt));
                d.set_halign(Align::Start);
                d.set_xalign(0.0);
                d.set_line_wrap(true);
                d.style_context().add_class("kanso-caption");
                d.style_context().add_class("kanso-muted");
                text.pack_start(&t, false, false, 0);
                text.pack_start(&d, false, false, 0);

                row.pack_start(&img, false, false, 0);
                row.pack_start(&text, true, true, 0);
                btn.add(&row);

                let on_change = Rc::clone(&callbacks.on_change_view);
                btn.connect_clicked(move |_| on_change(next_view.clone()));
                container.pack_start(&btn, false, false, 0);
            }
        }
        VirtualAddView::PickSplitDevice => {
            container.set_visible(true);
            pack_form_header(container, "Split Stereo Pairs", &callbacks.on_change_view);

            let candidates: Vec<_> = snapshot
                .sinks
                .iter()
                .filter(|s| !s.kanso_managed && s.channels.len() >= 4)
                .collect();
            let pro_candidates = find_pro_audio_preview_candidates(snapshot);

            if candidates.is_empty() && pro_candidates.is_empty() {
                let msg = Label::new(Some(
                    "No multi-channel (4+ output) audio interfaces are currently connected.",
                ));
                msg.set_halign(Align::Start);
                msg.set_xalign(0.0);
                msg.set_line_wrap(true);
                msg.style_context().add_class("kanso-caption");
                msg.style_context().add_class("kanso-muted");
                container.pack_start(&msg, false, false, 2);
            } else {
                if !candidates.is_empty() {
                    let msg = Label::new(Some(
                        "Select a multi-channel interface to configure its stereo output pairs:",
                    ));
                    msg.set_halign(Align::Start);
                    msg.set_xalign(0.0);
                    msg.set_line_wrap(true);
                    msg.style_context().add_class("kanso-caption");
                    msg.style_context().add_class("kanso-muted");
                    container.pack_start(&msg, false, false, 0);

                    for sink in candidates {
                        let btn = Button::new();
                        btn.set_relief(gtk::ReliefStyle::None);
                        btn.set_focus_on_click(false);
                        ui::set_action(&btn, Action::Secondary);
                        btn.style_context().add_class("kanso-sound-template-btn");
                        let bx = GtkBox::new(Orientation::Horizontal, 8);
                        let lbl = Label::new(Some(&format!(
                            "{} ({} channels)",
                            clean_device_label(&sink.description),
                            sink.channels.len()
                        )));
                        lbl.set_halign(Align::Start);
                        lbl.set_hexpand(true);
                        lbl.style_context().add_class("kanso-body-strong");
                        bx.pack_start(&lbl, true, true, 0);
                        btn.add(&bx);

                        let sink_idx = sink.index;
                        let on_open = Rc::clone(&callbacks.on_open_split_for_sink);
                        btn.connect_clicked(move |_| on_open(sink_idx));
                        container.pack_start(&btn, false, false, 0);
                    }
                }

                if !pro_candidates.is_empty() {
                    let hint = Label::new(Some(
                        "Missing a device or channels? Try applying \"Pro Audio\" first:",
                    ));
                    hint.set_halign(Align::Start);
                    hint.set_xalign(0.0);
                    hint.set_line_wrap(true);
                    hint.style_context().add_class("kanso-caption");
                    hint.style_context().add_class("kanso-muted");
                    container.pack_start(&hint, false, false, 4);

                    for card in pro_candidates {
                        let row = GtkBox::new(Orientation::Horizontal, 8);
                        row.style_context().add_class("kanso-sound-pair-row");

                        let lbl = Label::new(Some(&clean_device_label(&card.description)));
                        lbl.set_halign(Align::Start);
                        lbl.set_xalign(0.0);
                        lbl.set_hexpand(true);
                        lbl.set_ellipsize(EllipsizeMode::End);
                        lbl.style_context().add_class("kanso-body-strong");

                        let apply_btn = Button::with_label("Apply");
                        apply_btn.set_focus_on_click(false);
                        apply_btn.set_valign(Align::Center);
                        ui::set_action(&apply_btn, Action::Secondary);
                        apply_btn.set_tooltip_text(Some(
                            "Switch this card to Pro Audio to reveal all physical outputs",
                        ));
                        let card_idx = card.index;
                        let on_switch = Rc::clone(&callbacks.on_switch_card_pro_audio);
                        apply_btn.connect_clicked(move |_| on_switch(card_idx));

                        row.pack_start(&lbl, true, true, 0);
                        row.pack_end(&apply_btn, false, false, 0);
                        container.pack_start(&row, false, false, 0);
                    }
                }
            }
        }
        VirtualAddView::MonoMicForm => {
            container.set_visible(true);
            pack_form_header(container, "Mono Mic Extractor", &callbacks.on_change_view);

            let candidates: Vec<_> = snapshot
                .sources
                .iter()
                .filter(|s| !s.is_monitor && !s.kanso_managed && s.channels.len() >= 2)
                .collect();

            if candidates.is_empty() {
                let msg = Label::new(Some("No stereo or multi-channel input devices detected."));
                msg.set_halign(Align::Start);
                msg.style_context().add_class("kanso-caption");
                msg.style_context().add_class("kanso-muted");
                container.pack_start(&msg, false, false, 2);
            } else {
                let src_labels: Vec<String> = candidates
                    .iter()
                    .map(|s| {
                        format!(
                            "{} ({}ch)",
                            clean_device_label(&s.description),
                            s.channels.len()
                        )
                    })
                    .collect();
                let src_refs: Vec<&str> = src_labels.iter().map(String::as_str).collect();
                let src_data: Vec<(String, String, usize)> = candidates
                    .iter()
                    .map(|s| {
                        (
                            stable_source_device_match(s),
                            clean_device_label(&s.description),
                            s.channels.len(),
                        )
                    })
                    .collect();

                let selected_src = Rc::new(RefCell::new(0usize));
                let selected_ch = Rc::new(RefCell::new(0u32));

                let (dev_row, dev_ctrl) = make_setting_row("Hardware Input", "");
                let dev_dd = Dropdown::new(&src_refs, &src_labels[0]);
                dev_dd.set_width(210);
                dev_ctrl.pack_start(&dev_dd.button, false, false, 0);
                container.pack_start(&dev_row, false, false, 0);

                let max_ch = src_data[0].2.clamp(2, 16);
                let ch_opts: Vec<String> = (1..=max_ch).map(|n| format!("Channel {n}")).collect();
                let ch_refs: Vec<&str> = ch_opts.iter().map(String::as_str).collect();
                let (ch_row, ch_ctrl) = make_setting_row("Extract Channel", "");
                let ch_dd = Dropdown::new(&ch_refs, &ch_opts[0]);
                ch_dd.set_width(140);
                ch_ctrl.pack_start(&ch_dd.button, false, false, 0);
                container.pack_start(&ch_row, false, false, 0);

                let (name_row, name_ctrl) = make_setting_row("Microphone Name", "");
                let name_entry = ui::entry();
                name_entry.set_width_request(210);
                name_entry.set_text(&format!("{} Mic 1 (Mono)", src_data[0].1));
                name_ctrl.pack_start(&name_entry, false, false, 0);
                container.pack_start(&name_row, false, false, 0);

                {
                    let sel_src = Rc::clone(&selected_src);
                    let sel_ch = Rc::clone(&selected_ch);
                    let data = src_data.clone();
                    let ch_dd_c = ch_dd.clone();
                    let entry_c = name_entry.clone();
                    dev_dd.connect_selected(move |idx, _| {
                        *sel_src.borrow_mut() = idx;
                        *sel_ch.borrow_mut() = 0;
                        if let Some((_, label, ch_n)) = data.get(idx) {
                            let opts: Vec<String> = (1..=(*ch_n).clamp(2, 16))
                                .map(|n| format!("Channel {n}"))
                                .collect();
                            ch_dd_c.set_options(&opts, &opts[0]);
                            entry_c.set_text(&format!("{label} Mic 1 (Mono)"));
                        }
                    });
                }
                {
                    let sel_src = Rc::clone(&selected_src);
                    let sel_ch = Rc::clone(&selected_ch);
                    let data = src_data.clone();
                    let entry_c = name_entry.clone();
                    ch_dd.connect_selected(move |ch_idx, _| {
                        *sel_ch.borrow_mut() = ch_idx as u32;
                        let src_idx = *sel_src.borrow();
                        if let Some((_, label, _)) = data.get(src_idx) {
                            entry_c.set_text(&format!("{label} Mic {} (Mono)", ch_idx + 1));
                        }
                    });
                }

                let foot = GtkBox::new(Orientation::Horizontal, 8);
                let create_btn = Button::with_label("Create Mono Mic");
                create_btn.set_focus_on_click(false);
                ui::set_action(&create_btn, Action::Primary);
                {
                    let sel_src = Rc::clone(&selected_src);
                    let sel_ch = Rc::clone(&selected_ch);
                    let data = src_data;
                    let entry_c = name_entry.clone();
                    let on_create = Rc::clone(&callbacks.on_create_mono_mic);
                    create_btn.connect_clicked(move |_| {
                        let s_idx = *sel_src.borrow();
                        let ch = *sel_ch.borrow();
                        if let Some((dev_match, label, _)) = data.get(s_idx) {
                            let custom_name = entry_c.text().trim().to_string();
                            let final_name = if custom_name.is_empty() {
                                format!("{label} Mic {} (Mono)", ch + 1)
                            } else {
                                custom_name
                            };
                            let split = InputSplit {
                                id: format!("{}-mic{}", sanitize_id(label), ch + 1),
                                enabled: true,
                                device_match: dev_match.clone(),
                                device_label: label.clone(),
                                name: final_name,
                                mode: "mono".to_string(),
                                channels: vec![ch],
                            };
                            on_create(split);
                        }
                    });
                }
                foot.pack_end(&create_btn, false, false, 0);
                container.pack_start(&foot, false, false, 0);
            }
        }
        VirtualAddView::MirrorForm {
            editing_id,
            name,
            targets,
            latency_compensate,
        } => {
            container.set_visible(true);
            pack_form_header(
                container,
                if editing_id.is_some() {
                    "Edit Simultaneous Output (Mirror)"
                } else {
                    "Simultaneous Output (Mirror)"
                },
                &callbacks.on_change_view,
            );

            let (name_row, name_ctrl) = make_setting_row("Virtual Output Name", "");
            let name_entry = ui::entry();
            name_entry.set_width_request(220);
            name_entry.set_text(name);
            name_entry.set_placeholder_text(Some("Simultaneous Output"));
            name_ctrl.pack_start(&name_entry, false, false, 0);
            container.pack_start(&name_row, false, false, 0);

            let picked = Rc::new(RefCell::new(targets.clone()));
            let lat_comp = Rc::new(RefCell::new(*latency_compensate));

            let picks_lbl = Label::new(Some("Select 2 or more output devices to mirror:"));
            picks_lbl.set_halign(Align::Start);
            picks_lbl.style_context().add_class("kanso-caption");
            picks_lbl.style_context().add_class("kanso-muted");
            container.pack_start(&picks_lbl, false, false, 0);

            let apply_btn = Button::with_label(if editing_id.is_some() {
                "Save Mirror"
            } else {
                "Create Mirror"
            });
            apply_btn.set_focus_on_click(false);
            ui::set_action(&apply_btn, Action::Primary);
            apply_btn.set_sensitive(targets.len() >= 2);

            let eligible: Vec<_> = snapshot
                .sinks
                .iter()
                .filter(|s| {
                    !s.name.starts_with("kanso_mirror_") && !s.name.starts_with("kanso_vchan_")
                })
                .collect();

            if eligible.len() < 2 {
                let warn = Label::new(Some(
                    "Connect at least two output devices (or split a multi-channel interface into stereo pairs) to create a simultaneous output mirror.",
                ));
                warn.set_halign(Align::Start);
                warn.set_xalign(0.0);
                warn.set_line_wrap(true);
                warn.style_context().add_class("kanso-caption");
                warn.style_context().add_class("kanso-muted");
                container.pack_start(&warn, false, false, 0);
            } else {
                let checks_box = GtkBox::new(Orientation::Vertical, 4);
                for sink in eligible {
                    let cb = ui::checkbox(&sink.description);
                    cb.set_focus_on_click(false);
                    cb.set_active(targets.iter().any(|t| t == &sink.name));
                    let sname = sink.name.clone();
                    let picked_c = Rc::clone(&picked);
                    let btn_c = apply_btn.clone();
                    cb.connect_toggled(move |c| {
                        let mut list = picked_c.borrow_mut();
                        if c.is_active() {
                            if !list.iter().any(|x| x == &sname) {
                                list.push(sname.clone());
                            }
                        } else {
                            list.retain(|x| x != &sname);
                        }
                        btn_c.set_sensitive(list.len() >= 2);
                    });
                    checks_box.pack_start(&cb, false, false, 0);
                }
                container.pack_start(&checks_box, false, false, 0);
            }

            let (lat_row, lat_ctrl) = make_setting_row(
                "Latency Compensation",
                "Align playback timing across mismatched outputs (e.g. speakers + Bluetooth)",
            );
            let lat_sw = toggle(*latency_compensate);
            {
                let lc = Rc::clone(&lat_comp);
                lat_sw.connect_state_set(move |_, active| {
                    *lc.borrow_mut() = active;
                    gtk::glib::Propagation::Proceed
                });
            }
            lat_ctrl.pack_start(&lat_sw, false, false, 0);
            container.pack_start(&lat_row, false, false, 0);

            let foot = GtkBox::new(Orientation::Horizontal, 8);
            {
                let edit_id = editing_id.clone();
                let picked_c = Rc::clone(&picked);
                let lc = Rc::clone(&lat_comp);
                let entry_c = name_entry.clone();
                let on_save = Rc::clone(&callbacks.on_save_mirror);
                apply_btn.connect_clicked(move |_| {
                    let tgts = picked_c.borrow().clone();
                    if tgts.len() < 2 {
                        return;
                    }
                    let nm = entry_c.text().trim().to_string();
                    let final_name = if nm.is_empty() {
                        "Simultaneous Output".to_string()
                    } else {
                        nm
                    };
                    let id = edit_id.clone().unwrap_or_else(|| sanitize_id(&final_name));
                    let latency_compensate = *lc.borrow();
                    on_save(
                        edit_id.clone(),
                        OutputMirror {
                            id,
                            enabled: true,
                            name: final_name,
                            targets: tgts,
                            latency_compensate,
                        },
                    );
                });
            }
            foot.pack_end(&apply_btn, false, false, 0);
            container.pack_start(&foot, false, false, 0);
        }
        VirtualAddView::VirtualChannelForm {
            editing_id,
            name,
            role,
            target_sink,
        } => {
            container.set_visible(true);
            pack_form_header(
                container,
                if editing_id.is_some() {
                    "Edit App Mixer Channel"
                } else {
                    "App Category Mixer Channel"
                },
                &callbacks.on_change_view,
            );

            let role_cell = Rc::new(RefCell::new(role.clone()));
            let target_cell = Rc::new(RefCell::new(target_sink.clone()));

            let (name_row, name_ctrl) = make_setting_row("Channel Name", "");
            let name_entry = ui::entry();
            name_entry.set_width_request(210);
            name_entry.set_text(name);
            name_entry.set_placeholder_text(Some("e.g. Game Audio, Voice Chat"));
            name_ctrl.pack_start(&name_entry, false, false, 0);

            // Preset quick-select pills
            let preset_flow = FlowBox::new();
            preset_flow.set_selection_mode(SelectionMode::None);
            preset_flow.set_column_spacing(6);
            preset_flow.set_row_spacing(6);
            preset_flow.set_max_children_per_line(5);
            preset_flow.style_context().add_class("kanso-pill-flow");

            let presets = [
                ("Game Audio", "game"),
                ("Voice Chat", "chat"),
                ("Media", "media"),
                ("Stream Mix", "stream"),
                ("Custom", "custom"),
            ];
            for (label, r_slug) in presets {
                let pill = Button::with_label(label);
                pill.set_focus_on_click(false);
                ui::set_action(&pill, Action::Secondary);
                if role == r_slug {
                    pill.style_context().add_class("kanso-display-pill-active");
                }
                let rc_role = Rc::clone(&role_cell);
                let entry_c = name_entry.clone();
                let slug = r_slug.to_string();
                let lbl_s = label.to_string();
                pill.connect_clicked(move |_| {
                    *rc_role.borrow_mut() = slug.clone();
                    if slug != "custom" {
                        entry_c.set_text(&lbl_s);
                    }
                });
                preset_flow.insert(&pill, -1);
            }
            container.pack_start(&preset_flow, false, false, 0);
            container.pack_start(&name_row, false, false, 0);

            // Target output sink dropdown
            let mut tgt_labels = vec!["Follow Default Output".to_string()];
            let mut tgt_nodes = vec![String::new()];
            for sink in &snapshot.sinks {
                if !sink.name.starts_with("kanso_vchan_") {
                    tgt_labels.push(sink.description.clone());
                    tgt_nodes.push(sink.name.clone());
                }
            }
            let cur_tgt_label = tgt_nodes
                .iter()
                .position(|n| n == target_sink)
                .and_then(|i| tgt_labels.get(i))
                .cloned()
                .unwrap_or_else(|| tgt_labels[0].clone());
            let tgt_refs: Vec<&str> = tgt_labels.iter().map(String::as_str).collect();

            let (tgt_row, tgt_ctrl) = make_setting_row(
                "Target Output",
                "Where apps routed to this channel will play",
            );
            let tgt_dd = Dropdown::new(&tgt_refs, &cur_tgt_label);
            tgt_dd.set_width(210);
            {
                let tc = Rc::clone(&target_cell);
                let nodes = tgt_nodes;
                tgt_dd.connect_selected(move |idx, _| {
                    if let Some(node) = nodes.get(idx) {
                        *tc.borrow_mut() = node.clone();
                    }
                });
            }
            tgt_ctrl.pack_start(&tgt_dd.button, false, false, 0);
            container.pack_start(&tgt_row, false, false, 0);

            let tip = Label::new(Some(
                "Once created, assign applications to this channel directly from Volume Mixer above.",
            ));
            tip.set_halign(Align::Start);
            tip.set_xalign(0.0);
            tip.set_line_wrap(true);
            tip.style_context().add_class("kanso-caption");
            tip.style_context().add_class("kanso-muted");
            container.pack_start(&tip, false, false, 0);

            let foot = GtkBox::new(Orientation::Horizontal, 8);
            let save_btn = Button::with_label(if editing_id.is_some() {
                "Save Channel"
            } else {
                "Create Channel"
            });
            save_btn.set_focus_on_click(false);
            ui::set_action(&save_btn, Action::Primary);
            {
                let edit_id = editing_id.clone();
                let entry_c = name_entry.clone();
                let rc_role = Rc::clone(&role_cell);
                let tc = Rc::clone(&target_cell);
                let on_save = Rc::clone(&callbacks.on_save_vchan);
                save_btn.connect_clicked(move |_| {
                    let nm = entry_c.text().trim().to_string();
                    let final_name = if nm.is_empty() {
                        "Virtual Channel".to_string()
                    } else {
                        nm
                    };
                    let id = edit_id.clone().unwrap_or_else(|| sanitize_id(&final_name));
                    let role = rc_role.borrow().clone();
                    let target_sink = tc.borrow().clone();
                    on_save(
                        edit_id.clone(),
                        VirtualChannel {
                            id,
                            enabled: true,
                            name: final_name,
                            role,
                            target_sink,
                        },
                    );
                });
            }
            foot.pack_end(&save_btn, false, false, 0);
            container.pack_start(&foot, false, false, 0);
        }
    }

    container.foreach(|child| child.show_all());
}

fn pack_form_header(
    container: &GtkBox,
    title_text: &str,
    on_change_view: &Rc<dyn Fn(VirtualAddView)>,
) {
    let hdr = GtkBox::new(Orientation::Horizontal, 8);
    let back_btn = Button::new();
    back_btn.set_relief(gtk::ReliefStyle::None);
    back_btn.set_focus_on_click(false);
    back_btn.set_tooltip_text(Some("Back to templates"));
    ui::set_action(&back_btn, Action::Quiet);
    back_btn.style_context().add_class("ku-icon");
    back_btn.style_context().add_class("ku-compact");
    let back_icon = Image::from_icon_name(Some("go-previous-symbolic"), IconSize::Menu);
    back_icon.set_pixel_size(14);
    back_btn.set_image(Some(&back_icon));
    {
        let cb = Rc::clone(on_change_view);
        back_btn.connect_clicked(move |_| cb(VirtualAddView::Templates));
    }

    let title = Label::new(Some(title_text));
    title.set_halign(Align::Start);
    title.set_hexpand(true);
    title.style_context().add_class("kanso-body-strong");

    let close_btn = Button::new();
    close_btn.set_relief(gtk::ReliefStyle::None);
    close_btn.set_focus_on_click(false);
    close_btn.set_tooltip_text(Some("Close"));
    ui::set_action(&close_btn, Action::Quiet);
    close_btn.style_context().add_class("ku-icon");
    close_btn.style_context().add_class("ku-compact");
    let close_icon = Image::from_icon_name(Some("window-close-symbolic"), IconSize::Menu);
    close_icon.set_pixel_size(14);
    close_btn.set_image(Some(&close_icon));
    {
        let cb = Rc::clone(on_change_view);
        close_btn.connect_clicked(move |_| cb(VirtualAddView::Hidden));
    }

    hdr.pack_start(&back_btn, false, false, 0);
    hdr.pack_start(&title, true, true, 0);
    hdr.pack_end(&close_btn, false, false, 0);
    container.pack_start(&hdr, false, false, 0);
}

/* ── Route Status Classification & Diagnostics Renderer ───────────────────── */

pub fn resolve_route_status_badge(
    enabled: bool,
    route_id: &str,
    expected_nodes: &[String],
    router_status: &RouterStatus,
    snapshot: &SoundSnapshot,
) -> (&'static str, &'static str) {
    if !enabled {
        return ("Disabled", "kanso-badge-neutral");
    }

    for r in &router_status.routes {
        if r.id == route_id
            || expected_nodes
                .iter()
                .any(|n| !n.is_empty() && (r.node_name == *n || r.id == *n))
        {
            return match r.state.to_ascii_lowercase().as_str() {
                "active" | "running" | "ok" | "ready" => ("Active", "kanso-badge-accent"),
                "waiting" | "pending" | "waiting_device" | "waiting_for_device"
                | "waiting-for-device" => ("Waiting for device", "kanso-badge-neutral"),
                "daemon_offline" => ("Router offline", "kanso-badge-neutral"),
                "disabled" => ("Disabled", "kanso-badge-neutral"),
                "error" | "failed" => ("Error", "kanso-badge-warn"),
                _ => ("Active", "kanso-badge-accent"),
            };
        }
    }

    // Fallback: inspect live PipeWire nodes directly
    let live_match = expected_nodes.iter().any(|node| {
        !node.is_empty()
            && (snapshot.sinks.iter().any(|s| s.name == *node)
                || snapshot.sources.iter().any(|s| s.name == *node))
    });
    if live_match {
        return ("Active", "kanso-badge-accent");
    }

    if router_status.daemon_running {
        ("Waiting for device", "kanso-badge-neutral")
    } else {
        ("Saved", "kanso-badge-neutral")
    }
}

pub fn render_diagnostics_results(container: &GtkBox, diag: &AudioDiagnostics) {
    for child in container.children() {
        container.remove(&child);
    }

    for chk in &diag.checks {
        let row = GtkBox::new(Orientation::Horizontal, 10);
        row.style_context().add_class("kanso-sound-diag-row");

        let left = GtkBox::new(Orientation::Vertical, 1);
        left.set_hexpand(true);
        let name = Label::new(Some(&chk.name));
        name.set_halign(Align::Start);
        name.set_xalign(0.0);
        name.style_context().add_class("kanso-caption-strong");
        let detail = Label::new(Some(&chk.detail));
        detail.set_halign(Align::Start);
        detail.set_xalign(0.0);
        detail.set_line_wrap(true);
        detail.style_context().add_class("kanso-caption");
        detail.style_context().add_class("kanso-muted");
        left.pack_start(&name, false, false, 0);
        left.pack_start(&detail, false, false, 0);

        let (badge_txt, badge_cls) = match chk.status.to_ascii_lowercase().as_str() {
            "ok" | "pass" | "active" => ("OK", "kanso-badge-accent"),
            "warn" | "warning" => ("Warn", "kanso-badge-warn"),
            "error" | "fail" => ("Error", "kanso-badge-warn"),
            _ => ("Info", "kanso-badge-neutral"),
        };
        let badge = Label::new(Some(badge_txt));
        badge.set_valign(Align::Center);
        badge.style_context().add_class("kanso-micro-strong");
        badge.style_context().add_class(badge_cls);

        row.pack_start(&left, true, true, 0);
        row.pack_end(&badge, false, false, 0);
        container.pack_start(&row, false, false, 0);
    }

    if !diag.warnings.is_empty() {
        let warn_box = GtkBox::new(Orientation::Vertical, 4);
        warn_box.set_margin_top(6);
        for w in &diag.warnings {
            let line = GtkBox::new(Orientation::Horizontal, 6);
            let icon = Image::from_icon_name(Some("dialog-warning-symbolic"), IconSize::Menu);
            icon.set_pixel_size(14);
            icon.set_valign(Align::Start);
            let lbl = Label::new(Some(w));
            lbl.set_halign(Align::Start);
            lbl.set_xalign(0.0);
            lbl.set_line_wrap(true);
            lbl.style_context().add_class("kanso-caption");
            lbl.style_context().add_class("kanso-status-warn");
            line.pack_start(&icon, false, false, 0);
            line.pack_start(&lbl, true, true, 0);
            warn_box.pack_start(&line, false, false, 0);
        }
        container.pack_start(&warn_box, false, false, 0);
    }

    container.foreach(|child| child.show_all());
}

/// Builds a compact virtual device row inside `#routing`.
#[allow(clippy::too_many_arguments)]
pub fn build_virtual_route_row(
    icon_name: &str,
    title: &str,
    subtitle: &str,
    badge_text: &str,
    badge_class: &str,
    enabled: bool,
    show_edit: bool,
    on_toggle: impl Fn(bool) + 'static,
    on_edit: Option<Box<dyn Fn()>>,
    on_delete: impl Fn() + 'static,
) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 10);
    row.style_context().add_class("kanso-sound-route-row");

    let icon = Image::from_icon_name(Some(icon_name), IconSize::Menu);
    icon.set_pixel_size(18);
    icon.set_valign(Align::Center);

    let text_col = GtkBox::new(Orientation::Vertical, 2);
    text_col.set_hexpand(true);
    text_col.set_valign(Align::Center);

    let title_line = GtkBox::new(Orientation::Horizontal, 6);
    let title_lbl = Label::new(Some(title));
    title_lbl.set_halign(Align::Start);
    title_lbl.set_xalign(0.0);
    title_lbl.set_ellipsize(EllipsizeMode::End);
    title_lbl.style_context().add_class("kanso-body-strong");
    title_lbl.style_context().add_class("kanso-setting-title");

    let badge = Label::new(Some(badge_text));
    badge.set_valign(Align::Center);
    badge.style_context().add_class("kanso-micro-strong");
    badge.style_context().add_class(badge_class);

    title_line.pack_start(&title_lbl, false, true, 0);
    title_line.pack_start(&badge, false, false, 0);
    text_col.pack_start(&title_line, false, false, 0);

    if !subtitle.trim().is_empty() {
        let sub_lbl = Label::new(Some(subtitle));
        sub_lbl.set_halign(Align::Start);
        sub_lbl.set_xalign(0.0);
        sub_lbl.set_ellipsize(EllipsizeMode::End);
        sub_lbl.style_context().add_class("kanso-caption");
        sub_lbl.style_context().add_class("kanso-muted");
        text_col.pack_start(&sub_lbl, false, false, 0);
    }

    let controls = GtkBox::new(Orientation::Horizontal, 6);
    controls.set_valign(Align::Center);

    let sw = toggle(enabled);
    sw.set_valign(Align::Center);
    sw.connect_state_set(move |_, active| {
        on_toggle(active);
        gtk::glib::Propagation::Proceed
    });
    controls.pack_start(&sw, false, false, 0);

    if show_edit {
        if let Some(edit_cb) = on_edit {
            let edit_btn = Button::new();
            edit_btn.set_relief(gtk::ReliefStyle::None);
            edit_btn.set_focus_on_click(false);
            edit_btn.set_tooltip_text(Some("Edit virtual device"));
            ui::set_action(&edit_btn, Action::Quiet);
            edit_btn.style_context().add_class("ku-icon");
            edit_btn.style_context().add_class("ku-compact");
            let edit_img = Image::from_icon_name(Some("document-edit-symbolic"), IconSize::Menu);
            edit_img.set_pixel_size(14);
            edit_btn.set_image(Some(&edit_img));
            edit_btn.connect_clicked(move |_| edit_cb());
            controls.pack_start(&edit_btn, false, false, 0);
        }
    }

    let del_btn = Button::new();
    del_btn.set_relief(gtk::ReliefStyle::None);
    del_btn.set_focus_on_click(false);
    del_btn.set_tooltip_text(Some("Remove virtual device"));
    ui::set_action(&del_btn, Action::Quiet);
    del_btn.style_context().add_class("ku-icon");
    del_btn.style_context().add_class("ku-compact");
    let del_img = Image::from_icon_name(Some("edit-delete-symbolic"), IconSize::Menu);
    del_img.set_pixel_size(14);
    del_btn.set_image(Some(&del_img));
    del_btn.connect_clicked(move |_| on_delete());
    controls.pack_start(&del_btn, false, false, 0);

    bind_setting_label_highlight(&title_lbl, &controls);

    row.pack_start(&icon, false, false, 0);
    row.pack_start(&text_col, true, true, 0);
    row.pack_end(&controls, false, false, 0);
    row.show_all();
    row
}
