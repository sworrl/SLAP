use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    println!("cargo:rerun-if-changed=assets/slap.rc");
    println!("cargo:rerun-if-changed=assets/slap.ico");
    println!("cargo:rerun-if-changed=assets/slap_tray.ico");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let out_obj = out_dir.join("slap_res.o");

    let status = Command::new("windres")
        .args(["-I", ".", "assets/slap.rc", "-O", "coff", "-o"])
        .arg(&out_obj)
        .status()
        .expect("Failed to execute windres.exe for Windows resources");

    assert!(status.success(), "windres.exe exited with non-zero status");
    println!("cargo:rustc-link-arg-bin=slap={}", out_obj.display());
}
