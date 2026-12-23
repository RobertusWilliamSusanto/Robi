use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/robi.manifest");
    println!("cargo:rerun-if-changed=assets/robi.ico");
    println!("cargo:rerun-if-changed=assets/robi.rc");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let assets_dir = manifest_dir.join("assets");
    let manifest_path = assets_dir.join("robi.manifest");
    let rc_path = assets_dir.join("robi.rc");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_env == "msvc" {
        let res_path = out_dir.join("robi.res");
        let rc_ok = Command::new("rc.exe")
            .arg("/nologo")
            .arg("/I")
            .arg(&assets_dir)
            .arg("/fo")
            .arg(&res_path)
            .arg(&rc_path)
            .status()
            .is_ok_and(|s| s.success());
        if rc_ok {
            println!("cargo:rustc-link-arg-bins={}", res_path.display());
            return;
        }
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            manifest_path.display()
        );
        return;
    }

    let res_obj = out_dir.join("robi_res.o");
    let candidates = ["windres", "llvm-windres", "x86_64-w64-mingw32-windres"];
    for tool in candidates {
        let ok = Command::new(tool)
            .arg("-I")
            .arg(&assets_dir)
            .arg("-i")
            .arg(&rc_path)
            .arg("-o")
            .arg(&res_obj)
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            println!("cargo:rustc-link-arg-bins={}", res_obj.display());
            return;
        }
    }

    println!(
        "cargo:warning=Could not compile assets/robi.rc with windres; runtime SetProcessDpiAwarenessContext will still enforce PerMonitorV2."
    );
}
