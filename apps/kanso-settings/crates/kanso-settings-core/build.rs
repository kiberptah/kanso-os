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
    println!("cargo:rerun-if-changed=protocols/wlr-output-management-unstable-v1.xml");
    println!("cargo:rerun-if-changed=src/wlr_output_bridge.c");
    println!("cargo:rerun-if-changed=src/wlr_output_bridge.h");
    println!("cargo:rerun-if-changed=src/pulse_bridge.c");
    println!("cargo:rerun-if-changed=src/pulse_bridge.h");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));

    let xml_path = manifest_dir.join("protocols/wlr-output-management-unstable-v1.xml");
    assert!(
        xml_path.is_file(),
        "missing vendored protocol XML: {}",
        xml_path.display()
    );

    let proto_header = out_dir.join("wlr-output-management-unstable-v1.h");
    let proto_code = out_dir.join("wlr-output-management-unstable-v1.c");

    run_ok(
        Command::new("wayland-scanner")
            .arg("client-header")
            .arg(&xml_path)
            .arg(&proto_header),
        "wayland-scanner client-header wlr-output-management-unstable-v1",
    );
    run_ok(
        Command::new("wayland-scanner")
            .arg("private-code")
            .arg(&xml_path)
            .arg(&proto_code),
        "wayland-scanner private-code wlr-output-management-unstable-v1",
    );

    let c_sources = [
        proto_code,
        manifest_dir.join("src/wlr_output_bridge.c"),
        manifest_dir.join("src/pulse_bridge.c"),
    ];

    let cflags_raw = pkg_config_stdout(&["--cflags", "wayland-client", "libdrm", "libpulse"])
        .unwrap_or_default();
    let cflags: Vec<&str> = cflags_raw.split_whitespace().collect();

    let cc = env::var("CC").unwrap_or_else(|_| "cc".to_string());
    let mut obj_files: Vec<PathBuf> = Vec::new();

    for src in &c_sources {
        let stem = src
            .file_stem()
            .and_then(|s| s.to_str())
            .expect("invalid C source filename");
        let obj = out_dir.join(format!("{stem}.o"));

        let mut cmd = Command::new(&cc);
        cmd.arg("-O2")
            .arg("-fPIC")
            .arg("-std=c11")
            .arg("-D_POSIX_C_SOURCE=200809L")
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

    let archive = out_dir.join("libkanso_settings_wlr.a");
    if Path::new(&archive).exists() {
        let _ = std::fs::remove_file(&archive);
    }
    let mut ar_cmd = Command::new("ar");
    ar_cmd.arg("rcs").arg(&archive);
    for obj in &obj_files {
        ar_cmd.arg(obj);
    }
    run_ok(&mut ar_cmd, "archive libkanso_settings_wlr.a");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=kanso_settings_wlr");
    println!("cargo:rustc-link-lib=wayland-client");
    println!("cargo:rustc-link-lib=drm");
    println!("cargo:rustc-link-lib=pulse");
    println!("cargo:rustc-link-lib=m");
}
