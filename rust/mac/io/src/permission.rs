//! What macOS lets the host do, and asking for it.
//!
//! The checks never show a prompt. The requests do, at most once per program and only because
//! somebody is starting a stream; after that macOS leaves the choice to System Settings.
use objc2_core_graphics::{
    CGPreflightPostEventAccess, CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess,
};
use std::{
    sync::{Mutex, Once, PoisonError},
    time::{Duration, Instant},
};

/// macOS answers a running program with what held when it started, hence the restart.
pub const SCREEN_RECORDING: &str = "Rubylight may not record this Mac's screen. Allow it in System Settings, Privacy & Security, Screen & System Audio Recording, then restart Rubylight";
pub const ACCESSIBILITY: &str = "Rubylight may not control this Mac. Allow it in System Settings, Privacy & Security, Accessibility";

pub fn screen_recording() -> bool {
    CGPreflightScreenCaptureAccess()
}
pub fn post_events() -> bool {
    CGPreflightPostEventAccess()
}

/// What this program may do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Allowed {
    pub screen: bool,
    pub input: bool,
}
impl Allowed {
    /// macOS answers a running program with what held when it started, so a new one is asked too:
    /// what was taken away is gone at once, and what was given needs a restart. Nothing is started
    /// while a device `streams`; a stream notices by itself.
    pub fn now(streams: bool) -> Self {
        static LAST: Mutex<Option<Answer>> = Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
        Self::started_with().looked(&mut last, streams, Instant::now(), ask_afresh)
    }
    fn looked(
        self,
        last: &mut Option<Answer>,
        streams: bool,
        now: Instant,
        ask: impl FnOnce() -> Option<i32>,
    ) -> Self {
        if !self.screen && !self.input {
            return self; // Nothing left to take away.
        }
        let known = last.filter(|(at, _)| streams || now.duration_since(*at) < FRESH);
        if known.is_none() && !streams {
            *last = Some((now, ask()));
        }
        self.and(last.and_then(|(_, answer)| answer))
    }
    fn started_with() -> Self {
        Self {
            screen: screen_recording(),
            input: post_events(),
        }
    }
    fn and(self, afresh: Option<i32>) -> Self {
        let Some(code @ ANSWER..) = afresh.filter(|code| *code <= ANSWER | 3) else {
            return self; // No answer.
        };
        Self {
            screen: self.screen && code & 1 != 0,
            input: self.input && code & 2 != 0,
        }
    }
    /// Screen access blocks capture. Input is optional even if the player leaves it enabled.
    pub fn missing(self) -> Option<&'static str> {
        (!self.screen).then_some(SCREEN_RECORDING)
    }
}

/// When a new program was asked, and its exit code.
type Answer = (Instant, Option<i32>);
/// How long an answer counts. The console asks for it with every look at Home.
const FRESH: Duration = Duration::from_secs(10);

/// Tells the exit code of an answer from those of a program that failed.
const ANSWER: i32 = 0x40;

/// The new program's side (`--allowed`): its exit code is the answer.
pub fn answer() -> i32 {
    let Allowed { screen, input } = Allowed::started_with();
    ANSWER | i32::from(screen) | i32::from(input) << 1
}

fn ask_afresh() -> Option<i32> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(std::env::current_exe().ok()?)
        .arg("--allowed")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.code(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

pub fn needs_input(config: &butterpollo_config::config::Config) -> bool {
    config.boolean("keyboard", true) || config.boolean("mouse", true)
}

/// Only command-line builds ask at stream start. The menu app asks from a local button.
pub fn request_screen_recording() {
    static ASKED: Once = Once::new();
    if crate::tray::bundled() {
        crate::tray::notify("Rubylight", SCREEN_RECORDING);
        return;
    }
    ASKED.call_once(|| {
        if let Err(error) = std::thread::Builder::new()
            .name("rubylight-ask-screen".into())
            .spawn(|| CGRequestScreenCaptureAccess())
        {
            tracing::warn!(%error, "macOS could not be asked for a permission");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_config::config::Config;
    #[test]
    fn a_permission_taken_away_counts_at_once_and_one_given_after_a_restart() {
        let started = |screen, input| Allowed { screen, input };
        let both = started(true, true);
        assert_eq!(both.and(Some(ANSWER | 3)), both);
        assert_eq!(both.and(Some(ANSWER | 2)), started(false, true));
        assert_eq!(both.and(Some(ANSWER | 1)), started(true, false));
        assert!(both.and(Some(ANSWER)).missing().is_some());
        let neither = started(false, false);
        assert_eq!(neither.and(Some(ANSWER | 3)), neither);
        // A program that did not answer says nothing.
        for no_answer in [None, Some(0), Some(1), Some(101)] {
            assert_eq!(both.and(no_answer), both);
        }
    }
    #[test]
    fn a_new_program_is_asked_seldom_and_never_beside_a_stream() {
        let start = Instant::now();
        let (both, neither) = (
            Allowed {
                screen: true,
                input: true,
            },
            Allowed {
                screen: false,
                input: false,
            },
        );
        let mut last = None;
        let mut look = |allowed: Allowed, streams, seconds, answer| {
            let mut asked = false;
            let now = start + Duration::from_secs(seconds);
            let shown = allowed.looked(&mut last, streams, now, || {
                asked = true;
                Some(ANSWER | answer)
            });
            (shown.screen, asked)
        };
        assert_eq!(look(neither, false, 0, 3), (false, false));
        assert_eq!(look(both, true, 0, 0), (true, false));
        assert_eq!(look(both, false, 0, 3), (true, true));
        assert_eq!(look(both, false, 9, 0), (true, false));
        assert_eq!(look(both, true, 60, 0), (true, false));
        assert_eq!(look(both, false, 60, 0), (false, true));
        assert_eq!(look(both, true, 120, 3), (false, false));
    }
    #[test]
    fn controllers_alone_do_not_require_accessibility() {
        let config = Config::parse("keyboard=false\nmouse=false\ncontroller=true").unwrap();
        assert!(!needs_input(&config));
        assert!(needs_input(&Config::default()));
    }
}
