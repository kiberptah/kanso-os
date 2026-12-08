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

fn find_xdg_activation_xml() -> PathBuf {
    if let Some(pkgdatadir) = pkg_config_stdout(&["--variable=pkgdatadir", "wayland-protocols"]) {
        let candidate =
            PathBuf::from(pkgdatadir).join("staging/xdg-activation/xdg-activation-v1.xml");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from("/usr/share/wayland-protocols/staging/xdg-activation/xdg-activation-v1.xml")
}

fn main() {
    println!("cargo:rerun-if-changed=src/activation_bridge.c");
    println!("cargo:rerun-if-changed=src/activation_bridge.h");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));

    let xml_path = find_xdg_activation_xml();
    assert!(
        xml_path.is_file(),
        "xdg-activation-v1.xml not found at {}",
        xml_path.display()
    );

    let proto_h = out_dir.join("xdg-activation-v1-client-protocol.h");
    let proto_c = out_dir.join("xdg-activation-v1-protocol.c");

    run_ok(
        Command::new("wayland-scanner")
            .arg("client-header")
            .arg(&xml_path)
            .arg(&proto_h),
        "wayland-scanner client-header xdg-activation-v1",
    );
    run_ok(
        Command::new("wayland-scanner")
            .arg("private-code")
            .arg(&xml_path)
            .arg(&proto_c),
        "wayland-scanner private-code xdg-activation-v1",
    );

    let cflags_raw = pkg_config_stdout(&["--cflags", "gdk-3.0", "wayland-client"])
        .expect("pkg-config --cflags failed for gdk-3.0 / wayland-client");
    let cflags: Vec<&str> = cflags_raw.split_whitespace().collect();

    let cc = env::var("CC").unwrap_or_else(|_| "cc".to_string());

    let compile_obj = |src: &Path, obj: &Path, label: &str| {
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
        cmd.arg("-c").arg(src).arg("-o").arg(obj);
        run_ok(&mut cmd, label);
    };

    let proto_obj = out_dir.join("xdg-activation-v1-protocol.o");
    let bridge_obj = out_dir.join("activation_bridge.o");
    compile_obj(&proto_c, &proto_obj, "compile xdg-activation-v1-protocol.c");
    compile_obj(
        &manifest_dir.join("src/activation_bridge.c"),
        &bridge_obj,
        "compile activation_bridge.c",
    );

    let archive = out_dir.join("libkanso_notifications_activation.a");
    if archive.exists() {
        let _ = std::fs::remove_file(&archive);
    }
    run_ok(
        Command::new("ar")
            .arg("rcs")
            .arg(&archive)
            .arg(&proto_obj)
            .arg(&bridge_obj),
        "archive libkanso_notifications_activation.a",
    );

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=kanso_notifications_activation");
    println!("cargo:rustc-link-lib=wayland-client");
    println!("cargo:rustc-link-lib=gdk-3");
    println!("cargo:rustc-link-lib=gtk-layer-shell");
}
