//! Ends a renderer recovery that a graphics driver never lets finish. The waits in
//! `recover_renderer` have limits, but a call into a driver that stopped answering cannot be
//! interrupted: without this the window stays frozen until the process is ended by hand.
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

/// Counts down until dropped. It counts ticks rather than reading a clock, so a PC that sleeps
/// during a recovery is not taken for a driver that hangs.
pub(super) struct RecoveryWatch(#[allow(dead_code)] Option<Sender<()>>);

impl RecoveryWatch {
    /// Calls `expired` on its own thread after `ticks` of `tick`, unless dropped before. It gets
    /// a check for whether the recovery finished after all.
    pub(super) fn start(
        ticks: u32,
        tick: Duration,
        expired: impl FnOnce(&dyn Fn() -> bool) + Send + 'static,
    ) -> Self {
        let (held, watched) = channel();
        let spawned = std::thread::Builder::new()
            .name("recovery watch".into())
            .spawn(move || {
                let finished = |watched: &Receiver<()>, wait| {
                    !matches!(watched.recv_timeout(wait), Err(RecvTimeoutError::Timeout))
                };
                for _ in 0..ticks {
                    if finished(&watched, tick) {
                        return;
                    }
                }
                expired(&|| finished(&watched, Duration::ZERO));
            });
        if let Err(error) = spawned {
            eprintln!("nightjar: the renderer recovery is not watched: {error}");
            return Self(None);
        }
        Self(Some(held))
    }

    /// For `recover_renderer`, whose own waits end within half of this.
    #[cfg(windows)]
    pub(super) fn for_recovery() -> Self {
        Self::start(60, Duration::from_secs(1), |finished| {
            use windows::Win32::UI::WindowsAndMessaging::{
                MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW,
            };
            use windows::core::w;
            Self::end_if_stuck(finished, Duration::from_secs(15), || {
                // Not SDL's box, which belongs to the main thread. SAFETY: static strings, no owner.
                unsafe {
                    MessageBoxW(
                        None,
                        w!(
                            "Graphics recovery is taking too long. If it is still stuck, Nightjar will close when you press OK or after 15 seconds. Start Nightjar again if it closes."
                        ),
                        w!("Nightjar"),
                        MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
                    );
                }
            });
        })
    }

    // Neither an unresponsive window system nor the log writer may block the watch.
    #[cfg(windows)]
    fn end_if_stuck(
        finished: &dyn Fn() -> bool,
        grace: Duration,
        notify: impl FnOnce() + Send + 'static,
    ) {
        use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        if finished() {
            return;
        }
        let (sent, acknowledged) = channel();
        let _ = std::thread::Builder::new()
            .name("recovery notice".into())
            .spawn(move || {
                notify();
                let _ = sent.send(());
            });
        let _ = acknowledged.recv_timeout(grace);
        if !finished() {
            // SAFETY: only this process. A normal exit can hang unloading the driver.
            unsafe {
                if TerminateProcess(GetCurrentProcess(), 1).is_err() {
                    std::process::abort();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_blocked_notice_cannot_prevent_exit() {
        const CHILD: &str = "NIGHTJAR_RECOVERY_WATCH_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let _watch = RecoveryWatch::start(2, Duration::from_millis(10), |finished| {
                RecoveryWatch::end_if_stuck(finished, Duration::from_millis(100), || {
                    std::thread::sleep(Duration::from_secs(20));
                });
            });
            std::thread::sleep(Duration::from_secs(10));
            panic!("the watch did not terminate this child");
        }
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("a_blocked_notice_cannot_prevent_exit")
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(1));
    }

    #[test]
    fn a_recovery_that_ends_is_left_alone() {
        let (tx, rx) = channel();
        let watch = RecoveryWatch::start(1000, Duration::from_millis(5), move |_| {
            let _ = tx.send(());
        });
        drop(watch);
        // The thread ends without calling back, which drops its sender.
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(4)),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn a_stuck_recovery_expires_and_sees_a_late_end() {
        let (tx, rx) = channel();
        let (go, wait) = channel::<()>();
        let watch = RecoveryWatch::start(2, Duration::from_millis(5), move |finished| {
            tx.send(finished()).unwrap();
            wait.recv().unwrap();
            tx.send(finished()).unwrap();
        });
        let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!next(), "still stuck");
        drop(watch);
        go.send(()).unwrap();
        assert!(next(), "it finished while the message was up");
    }
}
