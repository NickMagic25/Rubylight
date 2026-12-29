//! Build the benchmark's private static encoders for the Cargo target.
use std::{env, path::PathBuf, process::Command};
fn main() {
    for file in ["build.rs", "encoders.sh", "encode.c"] {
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
    let ok = Command::new("bash")
        .arg("encoders.sh")
        .env("CC", compiler.path())
        .env("CFLAGS", compiler.cflags_env())
        .env("AR", build.get_archiver().get_program())
        .status()
        .unwrap();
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
