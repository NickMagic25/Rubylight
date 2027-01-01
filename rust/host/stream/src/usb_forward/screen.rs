//! Whether this PC is locked. Asked on a thread of its own, since the desktop may take its time
//! to answer and the caller is a stream's control loop.

use super::Vhci;
use std::{
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// How long an answer holds.
const FRESH: Duration = Duration::from_millis(500);

#[derive(Default)]
struct Last {
    /// When it was asked, and whether the PC was locked.
    seen: Option<(Instant, bool)>,
    asking: bool,
}

#[derive(Default)]
pub(super) struct Screen {
    last: Mutex<Last>,
    answered: Condvar,
}
impl Screen {
    /// Whether the PC is locked, waiting up to `wait` for the answer. Until there is one, it
    /// counts as locked.
    pub(super) fn locked(self: &Arc<Self>, pc: Arc<dyn Vhci>, wait: Duration) -> bool {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, locked)) = last.seen.filter(|(at, _)| at.elapsed() < FRESH) {
            return locked;
        }
        if !last.asking {
            last.asking = true;
            last.seen = None;
            let screen = self.clone();
            let asked = std::thread::Builder::new()
                .name("usb-lock-state".into())
                .spawn(move || {
                    let locked = pc.locked();
                    let mut last = screen.last.lock().unwrap_or_else(PoisonError::into_inner);
                    last.seen = Some((Instant::now(), locked));
                    last.asking = false;
                    screen.answered.notify_all();
                });
            if let Err(error) = asked {
                tracing::warn!(%error, "cannot ask whether the PC is locked; USB devices wait");
                last.asking = false;
                return true;
            }
        }
        self.answered
            .wait_timeout_while(last, wait, |last| last.seen.is_none())
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .seen
            .is_none_or(|(_, locked)| locked)
    }
}
