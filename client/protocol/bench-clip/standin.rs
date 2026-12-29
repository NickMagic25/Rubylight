//! Recognize the compiler and linker pair used by the repository's cross-platform Clippy checks.
use std::{ffi::OsStr, path::Path};

pub fn check_only(profile: &str, compiler: &Path, linker: Option<&OsStr>) -> bool {
    profile == "debug"
        && linker == Some(compiler.as_os_str())
        && (compiler.ends_with("maccheck-tools/standin")
            || compiler.ends_with("tools/wincheck_standin.py"))
}
