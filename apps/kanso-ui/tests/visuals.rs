//! Run with scripts/test-ui-visuals.sh. Inspect build/ui-visuals/*.png before
//! copying any intentionally changed references to tests/golden/.
use gtk::{
    cairo::{Context, Format, ImageSurface},
    gdk,
    gdk_pixbuf::{Colorspace, Pixbuf},
    prelude::*,
};
use kanso_ui::{self as ui, foundation, settings, Action};
use std::{env, fs, path::Path};

fn sample() -> gtk::Box {
    let page = settings::page();
    page.set_border_width(ui::SECTION as u32);
    let controls = ui::column(ui::GAP);
    let name = ui::entry();
    name.set_text("Studio speakers");
    controls.add(&settings::field("Name", &name));
    controls.add(&settings::line(
        "Notification sounds",
        Some("Play an alert when a message arrives"),
        &settings::toggle(true),
    ));
    controls.add(&settings::percentage(64., "Volume"));
    let options = ui::row();
    let stereo = ui::radio("Stereo", None);
    options.add(&stereo);
    options.add(&ui::radio("Mono", Some(&stereo)));
    let limit = ui::checkbox("Limit volume");
    limit.set_active(true);
    options.add(&limit);
    controls.add(&options);
    page.add(&settings::group("Sound", &controls));

    let list = ui::choice_list();
    for profile in ["Balanced", "Music", "Speech", "Night", "Studio"] {
        list.add(&ui::body(profile));
    }
    list.select_row(list.row_at_index(1).as_ref());
    let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    ui::style_scroll(&scroll);
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Always);
    scroll.set_min_content_height(132);
    scroll.add(&list);
    page.add(&settings::group("Profile", &scroll));

    let actions = ui::row();
    let reset = ui::button("Reset", Action::Quiet);
    reset.set_sensitive(false);
    actions.add(&reset);
    actions.pack_end(&ui::button("Apply", Action::Primary), false, false, 0);
    actions.pack_end(&ui::button("Cancel", Action::Secondary), false, false, 0);
    page.add(&actions);
    page
}

fn render(theme: &Path, mode: &str, points: i32) -> Pixbuf {
    let dark = mode == "dark";
    let config = gtk::Settings::default().unwrap();
    config.set_gtk_theme_name(Some(if dark { "adw-gtk3-dark" } else { "adw-gtk3" }));
    config.set_gtk_icon_theme_name(Some(if dark { "Kanso-Dark" } else { "Kanso-Light" }));
    config.set_gtk_font_name(Some(&format!("Google Sans {points}")));
    let screen = gdk::Screen::default().unwrap();
    // Load the checked-out defaults even when the host still runs an older release.
    let profile = gtk::glib::user_config_dir().join("kanso");
    let layers = foundation::Theme::from_dirs(theme, &profile, dark, "");
    let dir = gtk::gio::File::for_path(theme).uri();
    let css = format!(
        "@import url(\"{dir}/gtk-3.0.css\");\n{}",
        layers.stylesheet("", "")
    );
    let provider = gtk::CssProvider::new();
    provider.load_from_data(css.as_bytes()).unwrap();
    gtk::StyleContext::add_provider_for_screen(
        &screen,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_USER + 1,
    );

    let window = gtk::OffscreenWindow::new();
    foundation::bind_window(&window);
    assert!(
        window
            .pango_context()
            .list_families()
            .iter()
            .any(|f| f.name() == "Google Sans"),
        "Install ttf-google-sans to compare against the Kanso UI references"
    );
    window.set_decorated(false);
    window.set_default_size(520, -1);
    window.add(&sample());
    window.show_all();
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
    let (width, height) = (window.allocated_width(), window.allocated_height());
    assert_eq!(width, 520, "controls overflow at {points} pt");
    let surface = ImageSurface::create(Format::Rgb24, width, height).unwrap();
    let context = Context::new(&surface).unwrap();
    // Let translucent surfaces blend over a fixed opaque field in each mode.
    let bg = window
        .style_context()
        .lookup_color("window_bg_color")
        .unwrap();
    context.set_source_rgb(bg.red(), bg.green(), bg.blue());
    context.paint().unwrap();
    window.draw(&context);
    let image = gdk::pixbuf_get_from_surface(&surface, 0, 0, width, height).unwrap();
    window.hide();
    gtk::StyleContext::remove_provider_for_screen(&screen, &provider);
    image
}

// Allow isolated antialiasing noise but catch a changed control or widespread
// color drift. Width is a multiple of four so RGB rows have no padding.
fn compare(actual: &Pixbuf, expected: &Pixbuf, diff: &Path) -> Result<(), String> {
    let (w, h) = (actual.width(), actual.height());
    if (w, h) != (expected.width(), expected.height()) {
        return Err(format!(
            "expected {}×{}, found {w}×{h}",
            expected.width(),
            expected.height()
        ));
    }
    for image in [actual, expected] {
        assert_eq!((image.n_channels(), image.rowstride()), (3, w * 3));
    }
    let current = actual.read_pixel_bytes();
    let reference = expected.read_pixel_bytes();
    let mut mask = Vec::with_capacity(current.len());
    let mut changed = 0;
    let mut total = 0;
    for (a, b) in current.chunks(3).zip(reference.chunks(3)) {
        let delta = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
        total += u64::from(delta);
        changed += usize::from(delta > 12);
        mask.extend_from_slice(&[delta.saturating_mul(8), 0, 0]);
    }
    let pixels = (w * h) as usize;
    let mean = total as f64 / pixels as f64;
    if changed > pixels / 2000 || mean > 0.5 {
        Pixbuf::from_mut_slice(mask, Colorspace::Rgb, false, 8, w, h, w * 3)
            .savev(diff, "png", &[])
            .unwrap();
        return Err(format!(
            "{changed}/{pixels} pixels changed, mean peak channel difference {mean:.3}"
        ));
    }
    Ok(())
}

#[test]
#[ignore = "scripts/test-ui-visuals.sh provides a private headless Wayland session"]
fn shared_controls() {
    let isolated = env::var("KANSO_ISOLATED_SESSION").expect("run scripts/test-ui-visuals.sh");
    assert_eq!(isolated, env::var("XDG_RUNTIME_DIR").unwrap());
    gtk::init().unwrap();
    let config = gtk::Settings::default().unwrap();
    config.set_gtk_enable_animations(false);
    config.set_gtk_cursor_blink(false);
    config.set_gtk_entry_select_on_focus(false);
    config.set_gtk_xft_dpi(96 * 1024);
    config.set_gtk_xft_antialias(1);
    config.set_gtk_xft_hinting(1);
    config.set_gtk_xft_hintstyle(Some("hintslight"));
    config.set_gtk_xft_rgba(Some("none"));

    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = crate_dir.parent().unwrap().parent().unwrap();
    let theme = root.join("configs/skel/.config/kanso");
    let output = root.join("build/ui-visuals");
    fs::create_dir_all(&output).unwrap();
    let mut errors = Vec::new();
    for mode in ["dark", "light"] {
        for points in [10, 15] {
            let id = format!("{mode}-{}pt", points);
            let image = render(&theme, mode, points);
            let name = format!("{id}.png");
            image.savev(output.join(&name), "png", &[]).unwrap();
            let diff = output.join(format!("{id}.diff.png"));
            if diff.exists() {
                fs::remove_file(&diff).unwrap();
            }
            let result = Pixbuf::from_file(crate_dir.join("tests/golden").join(&name))
                .map_err(|e| e.to_string())
                .and_then(|expected| compare(&image, &expected, &diff));
            if let Err(message) = result {
                errors.push(format!("{name}: {message}"));
            }
        }
    }
    assert!(
        errors.is_empty(),
        "{}\nInspect {}",
        errors.join("\n"),
        output.display()
    );
}
