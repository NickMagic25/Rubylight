//! Tells somebody at the PC from the streams' own input, where the system only says when the
//! last input of either came.

use std::{
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

/// How long after their last input somebody at the PC still counts as using it.
pub const RECENT: Duration = Duration::from_secs(3);
/// How far the system's time of an input may be off the time it was sent.
const SLACK: Duration = Duration::from_millis(100);

#[derive(Debug)]
struct LocalUse {
    /// The host's own last input: a stream's, or its wake of the display.
    sent: Option<Instant>,
    /// The last input that was not the host's.
    person: Option<Instant>,
}

static USE: Mutex<LocalUse> = Mutex::new(LocalUse::new());

impl LocalUse {
    const fn new() -> Self {
        Self {
            sent: None,
            person: None,
        }
    }

    /// Input in the same moment as the host's own passes for the host's. That is why a person
    /// who was seen counts for a while.
    fn recent(&mut self, last_input: Option<Instant>, now: Instant) -> bool {
        if let Some(at) = last_input
            && self.sent.is_none_or(|sent| at > sent + SLACK)
        {
            self.person = Some(at);
        }
        self.person
            .is_some_and(|at| now.saturating_duration_since(at) < RECENT)
    }
}

/// The host sent input just now.
pub fn sent() {
    USE.lock().unwrap_or_else(PoisonError::into_inner).sent = Some(Instant::now());
}

/// Whether somebody used the PC's own mouse or keyboard lately. `last_input`: when the system
/// had its last input, the host's included.
pub fn recent(last_input: Option<Instant>) -> bool {
    USE.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .recent(last_input, Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn somebody_at_the_pc_counts_for_a_few_seconds_and_the_streams_input_never() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut local = LocalUse::new();
        assert!(!local.recent(None, at(0)));

        // The connecting client's wake-up move, dated a little later than it was sent.
        local.sent = Some(at(10_000));
        assert!(!local.recent(Some(at(10_015)), at(10_500)));

        // Somebody moves the mouse; then the player does, which hides it from the system.
        assert!(local.recent(Some(at(12_000)), at(12_010)));
        local.sent = Some(at(12_020));
        assert!(local.recent(Some(at(12_020)), at(12_030)));
        assert!(local.recent(Some(at(12_020)), at(14_900)));
        assert!(!local.recent(Some(at(12_020)), at(15_000)));

        // Long ago, before any stream sent something.
        let mut local = LocalUse::new();
        assert!(!local.recent(Some(at(0)), at(5_000)));
        assert!(local.recent(Some(at(4_000)), at(5_000)));
    }
}
