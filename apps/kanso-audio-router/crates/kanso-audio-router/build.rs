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

fn pkg_config_stdout(args: &[&str]) -> String {
    let out = Command::new("pkg-config")
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("failed to run pkg-config {args:?}: {e}"));
    if !out.status.success() {
        panic!(
            "pkg-config {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn main() {
    println!("cargo:rerun-if-changed=src/pw_router_bridge.c");
    println!("cargo:rerun-if-changed=src/pw_router_bridge.h");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));

    let cflags_raw = pkg_config_stdout(&["--cflags", "libpipewire-0.3"]);
    let libs_raw = pkg_config_stdout(&["--libs", "libpipewire-0.3"]);

    let src = manifest_dir.join("src/pw_router_bridge.c");
    let obj = out_dir.join("pw_router_bridge.o");
    let cc = env::var("CC").unwrap_or_else(|_| "cc".to_string());

    let mut cmd = Command::new(&cc);
    cmd.arg("-O2")
        .arg("-fPIC")
        .arg("-std=c11")
        .arg("-D_POSIX_C_SOURCE=200809L")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Wno-unused-parameter")
        .arg(format!("-I{}", manifest_dir.join("src").display()));
    for flag in cflags_raw.split_whitespace() {
        cmd.arg(flag);
    }
    cmd.arg("-c").arg(&src).arg("-o").arg(&obj);
    run_ok(&mut cmd, "compile pw_router_bridge.c");

    let archive = out_dir.join("libkanso_pw_router.a");
    if Path::new(&archive).exists() {
        let _ = std::fs::remove_file(&archive);
    }
    run_ok(
        Command::new("ar").arg("rcs").arg(&archive).arg(&obj),
        "archive libkanso_pw_router.a",
    );

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=kanso_pw_router");

    for token in libs_raw.split_whitespace() {
        if let Some(dir) = token.strip_prefix("-L") {
            println!("cargo:rustc-link-search=native={dir}");
        } else if let Some(lib) = token.strip_prefix("-l") {
            println!("cargo:rustc-link-lib={lib}");
        }
    }
    println!("cargo:rustc-link-lib=m");
}
