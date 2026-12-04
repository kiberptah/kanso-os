use crate::pages::{
    disable_scroll_wheel, make_card, make_page_scaffold_with_undo, make_setting_row,
    schedule_refocus_own_window, BuiltPage, FontPickerButton, PageUndoHandle,
};
use gtk::glib;
use gtk::prelude::*;
use gtk::{Adjustment, Box as GtkBox, Button, Orientation, SpinButton};
use kanso_settings_core::fonts::{
    apply_font_config, discover_fonts, load_font_config, FontConfig, CURATED_MONO_FONTS,
    CURATED_UI_FONTS,
};
use kanso_settings_core::history::UndoStack;
use kanso_settings_core::paths::KansoPaths;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

struct FontHandles {
    ui_font_picker: FontPickerButton,
    ui_size_spin: SpinButton,
    mono_font_picker: FontPickerButton,
    mono_size_spin: SpinButton,
}

pub fn build_fonts_page(paths: KansoPaths) -> BuiltPage {
    let (container, scrolled, body, footer) = make_page_scaffold_with_undo(
        "Fonts",
        "Synced atomically across GTK3/4, Qt5/6, Fontconfig, Foot, Taskbar, Launcher, Switcher, SwayNC, Hyprlock, and Pixdecor titlebars.",
        "Selected fonts apply cleanly across all languages via automatic fallback.",
    );

    let state = Rc::new(RefCell::new(load_font_config(&paths)));
    let history = Rc::new(RefCell::new(UndoStack::new(state.borrow().clone())));
    let suppress = Rc::new(Cell::new(false));

    let refresh_undo_buttons: Rc<dyn Fn()> = {
        let history = history.clone();
        let footer = footer.clone();
        Rc::new(move || {
            let h = history.borrow();
            footer.update_sensitivity(h.can_undo(), h.can_redo());
        })
    };

    let initial = state.borrow().clone();
    // Seed immediately with curated families so the Fonts page renders in <2 ms;
    // full system font discovery runs off-thread in a single `fc-list` call.
    let initial_ui_fonts: Vec<String> = CURATED_UI_FONTS.iter().map(|s| (*s).to_string()).collect();
    let initial_mono_fonts: Vec<String> = CURATED_MONO_FONTS
        .iter()
        .map(|s| (*s).to_string())
        .collect();

    let font_card = make_card("Typography", None);

    let (ui_font_row, ui_font_ctrl) = make_setting_row("Interface Font", "");
    let ui_font_picker = FontPickerButton::new(&initial_ui_fonts, &initial.ui_family);
    let ui_size_spin = SpinButton::new(
        Some(&Adjustment::new(initial.ui_size, 8.0, 18.0, 1.0, 2.0, 0.0)),
        1.0,
        0,
    );
    disable_scroll_wheel(&ui_size_spin);
    ui_font_ctrl.pack_start(&ui_font_picker.button, false, false, 0);
    ui_font_ctrl.pack_start(&ui_size_spin, false, false, 0);
    font_card.pack_start(&ui_font_row, false, false, 0);

    let (mono_font_row, mono_font_ctrl) = make_setting_row("Monospace Font", "");
    let mono_font_picker = FontPickerButton::new(&initial_mono_fonts, &initial.mono_family);
    let mono_size_spin = SpinButton::new(
        Some(&Adjustment::new(
            initial.mono_size,
            8.0,
            18.0,
            0.5,
            1.0,
            0.0,
        )),
        0.5,
        1,
    );
    disable_scroll_wheel(&mono_size_spin);
    mono_font_ctrl.pack_start(&mono_font_picker.button, false, false, 0);
    mono_font_ctrl.pack_start(&mono_size_spin, false, false, 0);
    font_card.pack_start(&mono_font_row, false, false, 0);

    let btn_row = GtkBox::new(Orientation::Horizontal, 8);
    let reset_btn = Button::with_label("Reset Defaults");
    reset_btn.style_context().add_class("kanso-btn-secondary");
    let apply_btn = Button::with_label("Apply System Fonts");
    apply_btn.style_context().add_class("kanso-btn-primary");
    btn_row.pack_end(&apply_btn, false, false, 0);
    btn_row.pack_end(&reset_btn, false, false, 0);
    font_card.pack_start(&btn_row, false, false, 4);

    body.pack_start(&font_card, false, false, 0);

    let handles = Rc::new(FontHandles {
        ui_font_picker,
        ui_size_spin,
        mono_font_picker,
        mono_size_spin,
    });

    // Discover full installed font lists asynchronously (single `fc-list` pass)
    let refresh_font_lists: Rc<dyn Fn()> = {
        let handles = handles.clone();
        Rc::new(move || {
            let (tx, rx) = mpsc::channel::<(Vec<String>, Vec<String>)>();
            thread::spawn(move || {
                let _ = tx.send(discover_fonts());
            });
            let handles_ui = handles.clone();
            glib::timeout_add_local(Duration::from_millis(16), move || match rx.try_recv() {
                Ok((ui_fonts, mono_fonts)) => {
                    handles_ui.ui_font_picker.set_items(&ui_fonts);
                    handles_ui.mono_font_picker.set_items(&mono_fonts);
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
            });
        })
    };
    refresh_font_lists();

    type ApplyFontFn = Rc<dyn Fn(FontConfig, &str) -> bool>;
    let apply_and_sync: ApplyFontFn = {
        let paths = paths.clone();
        let state = state.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let footer = footer.clone();
        Rc::new(
            move |cfg: FontConfig, prefix: &str| match apply_font_config(&paths, &cfg, false) {
                Ok(_) => {
                    *state.borrow_mut() = cfg.clone();
                    sync_widgets(&handles, &cfg, &suppress);
                    schedule_refocus_own_window();
                    footer.set_status_ok(&format!(
                        "{prefix} '{}' ({:.0}pt) & '{}' ({:.1}pt).",
                        cfg.ui_family, cfg.ui_size, cfg.mono_family, cfg.mono_size
                    ));
                    true
                }
                Err(err) => {
                    footer.set_status_warn(&format!("Font update failed: {err}"));
                    false
                }
            },
        )
    };

    {
        let handles = handles.clone();
        let history = history.clone();
        let apply_and_sync = apply_and_sync.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        apply_btn.connect_clicked(move |_| {
            let ui_family = handles.ui_font_picker.selected();
            let mono_family = handles.mono_font_picker.selected();
            let next = FontConfig {
                ui_family: if ui_family.is_empty() {
                    "Google Sans".to_string()
                } else {
                    ui_family
                },
                ui_size: handles.ui_size_spin.value(),
                mono_family: if mono_family.is_empty() {
                    "JetBrainsMono Nerd Font".to_string()
                } else {
                    mono_family
                },
                mono_size: handles.mono_size_spin.value(),
            };
            if apply_and_sync(next.clone(), "Synced") {
                history.borrow_mut().record(next);
                refresh_undo_buttons();
            }
        });
    }

    {
        let history = history.clone();
        let apply_and_sync = apply_and_sync.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        reset_btn.connect_clicked(move |_| {
            let defaults = FontConfig::default();
            if apply_and_sync(defaults.clone(), "Reset to Kanso defaults:") {
                history.borrow_mut().record(defaults);
                refresh_undo_buttons();
            }
        });
    }

    let do_undo: Rc<dyn Fn() -> bool> = {
        let history = history.clone();
        let apply_and_sync = apply_and_sync.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            let target = history.borrow_mut().undo();
            if let Some(cfg) = target {
                apply_and_sync(cfg, "Undid font change:");
                refresh_undo_buttons();
                true
            } else {
                refresh_undo_buttons();
                false
            }
        })
    };

    let do_redo: Rc<dyn Fn() -> bool> = {
        let history = history.clone();
        let apply_and_sync = apply_and_sync.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            let target = history.borrow_mut().redo();
            if let Some(cfg) = target {
                apply_and_sync(cfg, "Redid font change:");
                refresh_undo_buttons();
                true
            } else {
                refresh_undo_buttons();
                false
            }
        })
    };

    let do_reset_history: Rc<dyn Fn()> = {
        let state = state.clone();
        let history = history.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            history.borrow_mut().reset(state.borrow().clone());
            refresh_undo_buttons();
        })
    };

    {
        let do_undo = do_undo.clone();
        footer.undo_btn.connect_clicked(move |_| {
            do_undo();
        });
    }
    {
        let do_redo = do_redo.clone();
        footer.redo_btn.connect_clicked(move |_| {
            do_redo();
        });
    }

    let do_reload: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let state = state.clone();
        let history = history.clone();
        let handles = handles.clone();
        let suppress = suppress.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        let refresh_font_lists = refresh_font_lists.clone();
        Rc::new(move || {
            let reloaded = load_font_config(&paths);
            *state.borrow_mut() = reloaded.clone();
            sync_widgets(&handles, &reloaded, &suppress);
            history.borrow_mut().reset(reloaded);
            refresh_undo_buttons();
            refresh_font_lists();
        })
    };

    let undo_handle = PageUndoHandle::new(
        move || do_undo(),
        move || do_redo(),
        move || do_reset_history(),
    );
    BuiltPage {
        root: container.upcast(),
        scroller: scrolled,
        undo: Some(undo_handle),
        reload: Some(do_reload),
        anchors: Default::default(),
    }
    .with_anchor("typography", &font_card)
}

fn sync_widgets(h: &FontHandles, cfg: &FontConfig, suppress: &Rc<Cell<bool>>) {
    suppress.set(true);
    h.ui_font_picker.set_selected_quiet(&cfg.ui_family);
    h.ui_size_spin.set_value(cfg.ui_size);
    h.mono_font_picker.set_selected_quiet(&cfg.mono_family);
    h.mono_size_spin.set_value(cfg.mono_size);
    suppress.set(false);
}
