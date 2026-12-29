//! Only the Clippy stand-ins may bypass native compilation.
#[path = "../standin.rs"]
mod standin;
use std::path::Path;

#[test]
fn only_paired_debug_standins_skip_encoders() {
    for name in [
        "pool/maccheck-tools/standin",
        "repo/tools/wincheck_standin.py",
    ] {
        let compiler = Path::new(name);
        let linker = Some(compiler.as_os_str());
        assert!(standin::check_only("debug", compiler, linker));
        assert!(!standin::check_only("release", compiler, linker));
        assert!(!standin::check_only("debug", compiler, None));
        assert!(!standin::check_only("debug", compiler, Some("ld".as_ref())));
    }
    for name in ["clang", "gcc", "other/standin"] {
        let compiler = Path::new(name);
        assert!(!standin::check_only(
            "debug",
            compiler,
            Some(compiler.as_os_str())
        ));
    }
}
