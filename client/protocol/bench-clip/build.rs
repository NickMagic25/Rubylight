//! Build the benchmark's private static encoders for the Cargo target.
mod standin;
use std::{env, path::PathBuf, process::Command};
fn main() {
    for file in ["build.rs", "standin.rs", "encoders.sh", "encode.c"] {
        println!("cargo:rerun-if-changed={file}");
    }
    println!("cargo:rerun-if-env-changed=CMAKE");
    println!("cargo:rerun-if-env-changed=ANDROID_NDK_HOME");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut build = cc::Build::new();
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    if os == "ios" && env::var_os("IPHONEOS_DEPLOYMENT_TARGET").is_none() {
        build.flag("-mios-version-min=16.0");
    }
    if os == "tvos" && env::var_os("TVOS_DEPLOYMENT_TARGET").is_none() {
        build.flag("-mtvos-version-min=17.0");
    }
    build.opt_level(3);
    let compiler = build.get_compiler();
    // maccheck and wincheck type-check Rust without compiling or linking native code.
    if standin::check_only(
        &env::var("PROFILE").unwrap(),
        compiler.path(),
        env::var_os("RUSTC_LINKER").as_deref(),
    ) {
        return;
    }
    println!("cargo:rerun-if-env-changed=NIGHTJAR_BENCH_SOURCES");
    let mut command = Command::new("bash");
    if cfg!(windows) {
        // PATH often resolves bash to WSL or Git Bash. Use the packaging toolchain.
        println!("cargo:rerun-if-env-changed=MSYS_ROOT");
        let root = PathBuf::from(env::var_os("MSYS_ROOT").unwrap_or_else(|| r"C:\msys64".into()));
        command = Command::new(root.join("usr/bin/bash.exe"));
        let bin = if env::consts::ARCH == "aarch64" {
            "clangarm64/bin"
        } else {
            "ucrt64/bin"
        };
        let path = env::var_os("PATH").unwrap();
        // Git for Windows also ships Perl, needed by libaom when MSYS2 lacks it.
        let git = env::var_os("ProgramFiles").map(|dir| PathBuf::from(dir).join("Git/usr/bin"));
        command.env(
            "PATH",
            env::join_paths(
                [root.join(bin), root.join("usr/bin")]
                    .into_iter()
                    .chain(env::split_paths(&path))
                    .chain(git),
            )
            .unwrap(),
        );
    }
    if let Some(dir) = env::var_os("NIGHTJAR_BENCH_SOURCES") {
        let dir = std::path::absolute(dir).unwrap();
        println!("cargo:rerun-if-changed={}", dir.display());
        command.env("NIGHTJAR_BENCH_SOURCES", dir);
    }
    let ok = command
        .arg("encoders.sh")
        .env("CC", compiler.path())
        .env("CFLAGS", compiler.cflags_env())
        .env("AR", build.get_archiver().get_program())
        .status()
        .expect("run Bash (on Windows install MSYS2 and set MSYS_ROOT)");
    assert!(ok.success(), "building clip encoders");
    let out = out.join(std::fs::read_to_string(out.join("encoder-dir")).unwrap());
    build
        .file("encode.c")
        .include(out.join("avc"))
        .include(out.join("x265_4.1/source"))
        .include(out.join("main"))
        .include(out.join("libaom-3.12.1"))
        .compile("bench_clip");
    println!("cargo:rustc-link-search=native={}", out.display());
    for lib in ["x264", "x265", "x265_main10", "aom"] {
        println!("cargo:rustc-link-lib=static={lib}");
    }
    println!(
        "cargo:rustc-link-lib={}",
        match os.as_str() {
            "macos" | "ios" | "tvos" => "c++",
            "android" => "c++_static",
            "windows" if env::var("CARGO_CFG_TARGET_ARCH").unwrap() == "aarch64" => "c++",
            _ => "stdc++",
        }
    );
    if os == "android" {
        println!("cargo:rustc-link-lib=c++abi");
    }
}
