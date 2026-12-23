use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn run_ok(cmd: &mut Command, context: &str) {
    let status = cmd
        .status()
        .unwrap_or_else(|e| panic!("failed to spawn {context}: {e}"));
    if !status.success() {
        panic!("{context} failed with exit status {status}");
    }
}

fn pkg_config_stdout(args: &[&str]) -> Option<String> {
    let out = Command::new("pkg-config").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn main() {
    println!("cargo:rerun-if-changed=src/wayland_bridge.c");
    println!("cargo:rerun-if-changed=src/wayland_bridge.h");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));

    let proto_root = pkg_config_stdout(&["--variable=pkgdatadir", "wayland-protocols"])
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/share/wayland-protocols"));
    let wlr_proto_root = pkg_config_stdout(&["--variable=pkgdatadir", "wlr-protocols"])
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/share/wlr-protocols"));

    let protocols = [
        (
            "ext-foreign-toplevel-list-v1",
            proto_root.join("staging/ext-foreign-toplevel-list/ext-foreign-toplevel-list-v1.xml"),
        ),
        (
            "ext-image-capture-source-v1",
            proto_root.join("staging/ext-image-capture-source/ext-image-capture-source-v1.xml"),
        ),
        (
            "ext-image-copy-capture-v1",
            proto_root.join("staging/ext-image-copy-capture/ext-image-copy-capture-v1.xml"),
        ),
        (
            "keyboard-shortcuts-inhibit-unstable-v1",
            proto_root.join(
                "unstable/keyboard-shortcuts-inhibit/keyboard-shortcuts-inhibit-unstable-v1.xml",
            ),
        ),
        (
            "single-pixel-buffer-v1",
            proto_root.join("staging/single-pixel-buffer/single-pixel-buffer-v1.xml"),
        ),
        (
            "viewporter",
            proto_root.join("stable/viewporter/viewporter.xml"),
        ),
        (
            "xdg-shell",
            proto_root.join("stable/xdg-shell/xdg-shell.xml"),
        ),
        (
            "tablet-v2",
            proto_root.join("unstable/tablet/tablet-unstable-v2.xml"),
        ),
        (
            "cursor-shape-v1",
            proto_root.join("staging/cursor-shape/cursor-shape-v1.xml"),
        ),
        (
            "wlr-layer-shell-unstable-v1",
            wlr_proto_root.join("unstable/wlr-layer-shell-unstable-v1.xml"),
        ),
    ];

    let mut c_sources: Vec<PathBuf> = Vec::new();
    for (name, xml_path) in protocols {
        assert!(
            xml_path.is_file(),
            "missing wayland protocol XML: {}",
            xml_path.display()
        );
        let header = out_dir.join(format!("{name}.h"));
        let code = out_dir.join(format!("{name}.c"));

        run_ok(
            Command::new("wayland-scanner")
                .arg("client-header")
                .arg(&xml_path)
                .arg(&header),
            &format!("wayland-scanner client-header {name}"),
        );
        run_ok(
            Command::new("wayland-scanner")
                .arg("private-code")
                .arg(&xml_path)
                .arg(&code),
            &format!("wayland-scanner private-code {name}"),
        );
        c_sources.push(code);
    }

    c_sources.push(manifest_dir.join("src/wayland_bridge.c"));

    let cflags_raw = pkg_config_stdout(&[
        "--cflags",
        "gtk+-3.0",
        "gdk-wayland-3.0",
        "cairo",
        "wayland-client",
        "xkbcommon",
    ])
    .expect(
        "pkg-config --cflags failed for gtk+-3.0 / gdk-wayland-3.0 / cairo / wayland-client / xkbcommon",
    );
    let cflags: Vec<&str> = cflags_raw.split_whitespace().collect();

    let cc = env::var("CC").unwrap_or_else(|_| "cc".to_string());
    let mut obj_files: Vec<PathBuf> = Vec::new();
    for src in &c_sources {
        let stem = src
            .file_stem()
            .and_then(|s| s.to_str())
            .expect("invalid C source name");
        let obj = out_dir.join(format!("{stem}.o"));

        let mut cmd = Command::new(&cc);
        cmd.arg("-O2")
            .arg("-fPIC")
            .arg("-std=c11")
            .arg("-Wall")
            .arg("-Wextra")
            .arg("-Wno-unused-parameter")
            .arg(format!("-I{}", out_dir.display()))
            .arg(format!("-I{}", manifest_dir.join("src").display()));
        for flag in &cflags {
            cmd.arg(flag);
        }
        cmd.arg("-c").arg(src).arg("-o").arg(&obj);
        run_ok(&mut cmd, &format!("compile {}", src.display()));
        obj_files.push(obj);
    }

    let archive = out_dir.join("libkanso_switcher_wl.a");
    if Path::new(&archive).exists() {
        let _ = std::fs::remove_file(&archive);
    }
    let mut ar_cmd = Command::new("ar");
    ar_cmd.arg("rcs").arg(&archive);
    for obj in &obj_files {
        ar_cmd.arg(obj);
    }
    run_ok(&mut ar_cmd, "archive libkanso_switcher_wl.a");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=kanso_switcher_wl");
    println!("cargo:rustc-link-lib=gtk-layer-shell");
    println!("cargo:rustc-link-lib=wayland-client");
    println!("cargo:rustc-link-lib=xkbcommon");
    println!("cargo:rustc-link-lib=cairo");
    println!("cargo:rustc-link-lib=gdk-3");
    println!("cargo:rustc-link-lib=glib-2.0");
}
