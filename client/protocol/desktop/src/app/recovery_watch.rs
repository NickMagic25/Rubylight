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
            use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
            use windows::Win32::UI::WindowsAndMessaging::{
                MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW,
            };
            use windows::core::w;
            eprintln!("nightjar: the graphics driver did not answer the renderer recovery");
            // Not SDL's box, which belongs to the main thread. SAFETY: static strings, no owner.
            unsafe {
                MessageBoxW(
                    None,
                    w!(
                        "The graphics driver stopped responding, so Nightjar has to close. Start Nightjar again. If this keeps happening, restart the PC."
                    ),
                    w!("Nightjar"),
                    MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
                );
            }
            if finished() {
                eprintln!("nightjar: the graphics driver answered after all");
                return;
            }
            crate::logpipe::shutdown();
            // A normal exit unloads the driver, which can wait for the same stuck call.
            // SAFETY: ends this process.
            unsafe {
                let _ = TerminateProcess(GetCurrentProcess(), 1);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
