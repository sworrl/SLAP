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
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_env == "msvc" {
        let out_res = out_dir.join("slap.res");
        let tools = ["rc.exe", "llvm-rc"];
        for tool in tools {
            if let Ok(status) = Command::new(tool)
                .args(["/nologo", "/fo"])
                .arg(&out_res)
                .arg("assets/slap.rc")
                .status()
            {
                if status.success() {
                    println!("cargo:rustc-link-arg-bin=slap={}", out_res.display());
                    return;
                }
            }
        }
        println!("cargo:warning=Neither rc.exe nor llvm-rc succeeded; slap.exe will build without embedded icon/version resources.");
    } else {
        let out_obj = out_dir.join("slap_res.o");
        match Command::new("windres")
            .args(["-I", ".", "assets/slap.rc", "-O", "coff", "-o"])
            .arg(&out_obj)
            .status()
        {
            Ok(status) if status.success() => {
                println!("cargo:rustc-link-arg-bin=slap={}", out_obj.display());
            }
            Ok(status) => {
                println!("cargo:warning=windres exited with {}; slap.exe will build without embedded icon/version resources.", status);
            }
            Err(e) => {
                println!("cargo:warning=windres not found ({}); slap.exe will build without embedded icon/version resources.", e);
            }
        }
    }
}
