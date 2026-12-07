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
    println!("cargo:rerun-if-changed=src/pulse_bridge.c");
    println!("cargo:rerun-if-changed=src/pulse_bridge.h");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));

    let cflags_raw =
        pkg_config_stdout(&["--cflags", "libpulse", "libpulse-mainloop-glib", "glib-2.0"])
            .expect("pkg-config --cflags failed for libpulse / libpulse-mainloop-glib / glib-2.0");
    let cflags: Vec<&str> = cflags_raw.split_whitespace().collect();

    let cc = env::var("CC").unwrap_or_else(|_| "cc".to_string());
    let src = manifest_dir.join("src/pulse_bridge.c");
    let obj = out_dir.join("pulse_bridge.o");

    let mut cmd = Command::new(&cc);
    cmd.arg("-O2")
        .arg("-fPIC")
        .arg("-std=c11")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Wno-unused-parameter")
        .arg(format!("-I{}", manifest_dir.join("src").display()));
    for flag in &cflags {
        cmd.arg(flag);
    }
    cmd.arg("-c").arg(&src).arg("-o").arg(&obj);
    run_ok(&mut cmd, "compile pulse_bridge.c");

    let archive = out_dir.join("libkanso_volume_pa.a");
    if Path::new(&archive).exists() {
        let _ = std::fs::remove_file(&archive);
    }
    let mut ar_cmd = Command::new("ar");
    ar_cmd.arg("rcs").arg(&archive).arg(&obj);
    run_ok(&mut ar_cmd, "archive libkanso_volume_pa.a");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=kanso_volume_pa");
    println!("cargo:rustc-link-lib=pulse-mainloop-glib");
    println!("cargo:rustc-link-lib=pulse");
    println!("cargo:rustc-link-lib=glib-2.0");
    println!("cargo:rustc-link-lib=m");
    println!("cargo:rustc-link-lib=gtk-layer-shell");
}
