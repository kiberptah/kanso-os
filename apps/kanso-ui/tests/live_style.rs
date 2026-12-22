use gtk::{gdk::RGBA, prelude::*, StateFlags};
use kanso_ui::foundation::{self, LiveStyle, Theme};
use std::{
    cell::Cell,
    env, fs,
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

#[test]
fn installed_and_embedded_layers_agree_in_both_modes() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/skel/.config/kanso");
    let missing = base.join("absent-profile");
    for (dark, palette) in [(true, "tokens-dark.css"), (false, "tokens-light.css")] {
        let installed = Theme::from_dirs(&base, &missing, dark, "@import url(\"tokens.css\");");
        let embedded = Theme::from_dirs(&missing, &missing, dark, "");
        let css = installed.stylesheet("APP", "FRAME");
        assert_eq!(embedded.stylesheet("APP", "FRAME"), css);
        let tokens = fs::read_to_string(base.join(palette)).unwrap();
        assert_eq!(installed.tokens.trim(), tokens.trim());
        let mut tail = css.as_str();
        for layer in [
            tokens.as_str(),
            &installed.typography,
            &installed.extruded,
            kanso_ui::stylesheet(dark),
            "APP",
            &installed.geometry,
            "FRAME",
        ] {
            assert!(!layer.is_empty());
            tail = tail
                .split_once(layer)
                .expect("missing or misplaced UI layer")
                .1;
        }
        let legacy = Theme::from_dirs(&base, &missing, dark, "@define-color custom red;");
        assert!(legacy.tokens.starts_with(&tokens));
        assert!(legacy.tokens.ends_with("@define-color custom red;"));
    }
}

fn replace(path: &Path, contents: &str) {
    let temp = path.with_extension("tmp");
    fs::write(&temp, contents).unwrap();
    fs::rename(temp, path).unwrap();
}

fn wait_for(what: &str, ready: impl Fn() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "timed out waiting for {what}"
        );
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "scripts/test-ui-visuals.sh provides a private headless Wayland session"]
fn live_style_tracks_atomic_replacements_and_preserves_last_good_css() {
    foundation::assert_isolated_session();
    let isolated = env::var("KANSO_ISOLATED_SESSION").unwrap();
    gtk::init().unwrap();
    let config = gtk::Settings::default().unwrap();
    config.set_gtk_enable_animations(false);
    let root = Path::new(&isolated).join("test-style/profile");
    let dir = root.join("kanso");
    let ini = root.join("gtk-3.0/settings.ini");

    let light = dir.join("tokens-light.css");
    let state = dir.join("theme-state");
    let window = gtk::OffscreenWindow::new();
    window.set_default_size(240, 80);
    foundation::bind_window(&window);
    window.set_focus_visible(true);
    foundation::bind_window(&window);
    assert!(
        window.gets_focus_visible(),
        "binding twice reset the input method"
    );
    let label = kanso_ui::styled(kanso_ui::body("Sample"), "probe");
    window.add(&label);
    let seen_invalid = Rc::new(Cell::new(false));
    let seen = seen_invalid.clone();
    let style = LiveStyle::with_frame(
        dir.clone(),
        ".probe { color: @kanso_accent; padding-left: 3px; }",
        move |tokens| {
            seen.set(tokens.contains("broken-input"));
            String::new()
        },
    );
    window.show_all();
    let ctx = label.style_context();
    let color = || ctx.color(StateFlags::NORMAL);
    let fill = || ctx.lookup_color("ku_primary_fill").unwrap();
    let padding = || ctx.padding(StateFlags::NORMAL).left;
    let height = || label.layout().unwrap().pixel_size().1;
    let commands = kanso_ui::context_menu();
    let actions = kanso_ui::actions_menu();
    assert!(actions.style_context().has_class("ku-actions"));
    let check_menu_fill = |alpha: f64| {
        let expected = ctx.lookup_color("kanso_bg_menu").unwrap();
        assert!((expected.alpha() - alpha).abs() < 0.001);
        for menu in [&commands, &actions] {
            assert!(!menu.must_reserve_toggle_size());
            let fill = menu
                .style_context()
                .style_property_for_state("background-color", StateFlags::NORMAL)
                .get::<RGBA>()
                .unwrap();
            assert_eq!(fill, expected);
        }
    };
    assert!(!root.exists(), "loading defaults must not create a profile");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(ini.parent().unwrap()).unwrap();
    replace(&state, "dark");
    replace(
        &dir.join("tokens-dark.css"),
        "@define-color kanso_accent #2468ad;",
    );
    replace(&light, "@define-color kanso_accent #ba6421;");
    replace(&dir.join("geometry.css"), ".probe { padding-left: 7px; }");
    replace(
        &ini,
        "[Settings]\ngtk-font-name=Google Sans 10\ngtk-icon-theme-name=Kanso-Dark\n",
    );

    let dark_color = RGBA::parse("#2468ad").unwrap();
    wait_for("new profile", || color() == dark_color && padding() == 7);
    assert_eq!(color(), dark_color);
    assert_ne!(fill(), color());
    check_menu_fill(0.70);
    assert_eq!(padding(), 7);
    assert_eq!(config.gtk_icon_theme_name().as_deref(), Some("Kanso-Dark"));
    let initial_height = height();

    replace(&state, "light");
    let light_color = RGBA::parse("#ba6421").unwrap();
    wait_for("Light palette", || color() == light_color);
    assert_eq!(fill(), light_color);
    check_menu_fill(0.952);
    replace(
        &ini,
        "[Settings]\ngtk-font-name=Google Sans 15\ngtk-icon-theme-name=Kanso-Light\n",
    );
    wait_for("font change", || height() > initial_height);
    assert_eq!(config.gtk_font_name().as_deref(), Some("Google Sans 15"));
    assert_eq!(config.gtk_icon_theme_name().as_deref(), Some("Kanso-Light"));

    // Wait for this exact input to reach the provider before asserting retention.
    replace(&light, "@define-color kanso_accent broken-input;");
    wait_for("invalid CSS reload", || seen_invalid.get());
    assert_eq!(color(), light_color);
    let recovered = RGBA::parse("#287e65").unwrap();
    replace(&light, "@define-color kanso_accent #287e65;");
    wait_for("recovered CSS", || color() == recovered);
    // Replace a whole directory before the debounce timer fires, then
    // change a file in its replacement to prove the watch moved too.
    fs::rename(&dir, root.join("old-kanso")).unwrap();
    fs::create_dir(&dir).unwrap();
    replace(&state, "light");
    replace(&light, "@define-color kanso_accent #ba6421;");
    wait_for("replacement profile", || color() == light_color);
    replace(&light, "@define-color kanso_accent #287e65;");
    wait_for("edit in replacement profile", || color() == recovered);
    style.update_frame(|_| ".probe { padding-left: 12px; }".into());
    assert_eq!(padding(), 12);
    drop(style);
    assert!(ctx.lookup_color("ku_primary_fill").is_none());
    window.hide();
}
