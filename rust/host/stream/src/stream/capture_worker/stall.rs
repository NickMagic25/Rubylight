//! Captures that fall silent after opening: the bounded reopen after a display change, and a physical
//! display's stall detector with its Desktop Duplication fallback.

use std::time::{Duration, Instant};

/// How long a physical display's Windows Graphics Capture may deliver at most
/// two frames after opening before recovery runs (first a clean WGC reopen,
/// then Desktop Duplication when automatic capture permits). Chosen >=
/// `FULLSCREEN_STALL` so an exclusive-fullscreen game takes its own reversible
/// fallback first.
pub(super) const PHYSICAL_WGC_STALL: Duration = Duration::from_secs(2);
/// How often a stalled physical monitor WGC logs empty-poll diagnostics while
/// waiting for frames after opening.
const PHYSICAL_WGC_DIAG_INTERVAL: Duration = Duration::from_millis(500);
pub(super) const PHYSICAL_WGC_DUPLICATION_WARNING: &str = "Windows Graphics Capture delivered no new frames after opening, so this display is captured with Desktop Duplication for this session. Desktop Duplication costs what it always costs: HDR and capture timing can differ, and a turned monitor or a display another GPU drives cannot be captured that way. The next stream starts on the Capture method setting again.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PhysicalWgcDiag {
    pub(super) frames: u64,
    pub(super) empty_polls: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PhysicalWgcRecovery {
    None,
    ReopenWgc,
    FallbackDdx,
}

#[derive(Debug)]
pub(super) struct PhysicalWgcStall {
    pub(super) frames_since_open: u64,
    pub(super) empty_polls: u64,
    next_diag_at: Duration,
    pub(super) reopen_tried: bool,
    pub(super) ddx_tried: bool,
    pub(super) switched_to_ddx: bool,
}

impl Default for PhysicalWgcStall {
    fn default() -> Self {
        Self {
            frames_since_open: 0,
            empty_polls: 0,
            next_diag_at: PHYSICAL_WGC_DIAG_INTERVAL,
            reopen_tried: false,
            ddx_tried: false,
            switched_to_ddx: false,
        }
    }
}

impl PhysicalWgcStall {
    pub(super) fn on_open(&mut self) {
        self.frames_since_open = 0;
        self.empty_polls = 0;
        self.next_diag_at = PHYSICAL_WGC_DIAG_INTERVAL;
    }

    pub(super) fn reset_all(&mut self) {
        *self = Self::default();
    }

    pub(super) fn on_frame(&mut self) {
        self.frames_since_open = self.frames_since_open.saturating_add(1);
        if self.frames_since_open > 2 {
            self.empty_polls = 0;
            self.reopen_tried = false;
            self.ddx_tried = false;
        }
    }

    pub(super) fn on_empty_poll(
        &mut self,
        idle: Duration,
        is_physical_display: bool,
        backend: &str,
        automatic: bool,
    ) -> (Option<PhysicalWgcDiag>, PhysicalWgcRecovery) {
        // A Linux compositor announces every change, so no news is a still desktop.
        if cfg!(all(target_os = "linux", not(test)))
            || !is_physical_display
            || backend != "wgc"
            || self.frames_since_open > 2
        {
            return (None, PhysicalWgcRecovery::None);
        }
        self.empty_polls = self.empty_polls.saturating_add(1);
        let recovery_pending = !self.reopen_tried || (automatic && !self.ddx_tried);
        let diag = if recovery_pending && idle >= self.next_diag_at {
            while self.next_diag_at <= idle {
                self.next_diag_at = self.next_diag_at.saturating_add(PHYSICAL_WGC_DIAG_INTERVAL);
            }
            Some(PhysicalWgcDiag {
                frames: self.frames_since_open,
                empty_polls: self.empty_polls,
            })
        } else {
            None
        };
        let recovery = if idle < PHYSICAL_WGC_STALL {
            PhysicalWgcRecovery::None
        } else if !self.reopen_tried {
            self.reopen_tried = true;
            PhysicalWgcRecovery::ReopenWgc
        } else if automatic && !self.ddx_tried {
            self.ddx_tried = true;
            PhysicalWgcRecovery::FallbackDdx
        } else {
            PhysicalWgcRecovery::None
        };
        (diag, recovery)
    }
}

/// Windows finishes a change of the displays about half a second after it shows it. A Windows
/// Graphics Capture that opened again in between delivers a few pictures and then stays silent
/// without an error (#482), so one that goes quiet soon after such a change opens once more. A
/// still desktop is quiet as well: nobody sees that one open again, and it does so only
/// [`Self::TRIES`] times.
#[derive(Debug, Default)]
pub(super) struct QuietAfterChange {
    until: Option<Instant>,
    tries: u8,
    /// The last look, and since when the looks have come one after another.
    looked: Option<(Instant, Instant)>,
}

impl QuietAfterChange {
    const WINDOW: Duration = Duration::from_secs(5);
    const QUIET: Duration = Duration::from_millis(500);
    const TRIES: u8 = 2;
    /// The worker itself was held up between two looks further apart than this. Windows does that
    /// for about a second after a monitor left, and the capture was not quiet: nobody asked it.
    const HELD_UP: Duration = Duration::from_millis(100);

    /// The capture opened again because of its display.
    pub(super) fn changed(&mut self, now: Instant) {
        self.until = Some(now + Self::WINDOW);
        self.tries = 0;
    }

    /// Whether to open the capture once more, `idle` after its last picture.
    pub(super) fn open_again(&mut self, idle: Duration, backend: &str, now: Instant) -> bool {
        let since = match self.looked {
            Some((last, since)) if now.saturating_duration_since(last) <= Self::HELD_UP => since,
            _ => now,
        };
        self.looked = Some((now, since));
        let idle = idle.min(now.saturating_duration_since(since));
        let due = !cfg!(all(target_os = "linux", not(test)))
            && backend == "wgc"
            && idle >= Self::QUIET
            && self.tries < Self::TRIES
            && self.until.is_some_and(|until| now < until);
        self.tries += u8::from(due);
        due
    }
}
