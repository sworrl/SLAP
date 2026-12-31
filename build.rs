use std::env;
use std::path::PathBuf;
use std::process::Command;

fn compile_rc_msvc(rc_path: &str, out_res: &PathBuf) -> bool {
    for tool in ["rc.exe", "llvm-rc"] {
        if let Ok(status) = Command::new(tool)
            .args(["/nologo", "/fo"])
            .arg(out_res)
            .arg(rc_path)
            .status()
        {
            if status.success() {
                return true;
            }
        }
    }
    false
}

fn compile_rc_gnu(rc_path: &str, out_obj: &PathBuf) -> bool {
    Command::new("windres")
        .args(["-I", ".", rc_path, "-O", "coff", "-o"])
        .arg(out_obj)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    println!("cargo:rerun-if-changed=assets/slap.rc");
    println!("cargo:rerun-if-changed=assets/slap_launcher.rc");
    println!("cargo:rerun-if-changed=assets/slap.ico");
    println!("cargo:rerun-if-changed=assets/slap_tray.ico");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let has_launcher = env::var_os("CARGO_FEATURE_LAUNCHER").is_some();

    if target_env == "msvc" {
        let slap_res = out_dir.join("slap.res");
        if compile_rc_msvc("assets/slap.rc", &slap_res) {
            println!("cargo:rustc-link-arg-bin=slap={}", slap_res.display());
        } else {
            println!("cargo:warning=Neither rc.exe nor llvm-rc succeeded; slap.exe will build without embedded icon/version resources.");
        }
        if has_launcher {
            let launcher_res = out_dir.join("slap_launcher.res");
            if compile_rc_msvc("assets/slap_launcher.rc", &launcher_res) {
                println!(
                    "cargo:rustc-link-arg-bin=slap-launcher={}",
                    launcher_res.display()
                );
            }
        }
    } else {
        let slap_obj = out_dir.join("slap_res.o");
        if compile_rc_gnu("assets/slap.rc", &slap_obj) {
            println!("cargo:rustc-link-arg-bin=slap={}", slap_obj.display());
        }
        if has_launcher {
            let launcher_obj = out_dir.join("slap_launcher_res.o");
            if compile_rc_gnu("assets/slap_launcher.rc", &launcher_obj) {
                println!(
                    "cargo:rustc-link-arg-bin=slap-launcher={}",
                    launcher_obj.display()
                );
            }
        }
    }
}
