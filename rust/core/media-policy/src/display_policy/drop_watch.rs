//! What a stream does when something on the PC keeps switching its virtual display off.

use std::time::{Duration, Instant};

/// How to recover from one drop of the stream's display, once it is on again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropAction {
    /// Lay the displays out, as after any drop.
    LayOut,
    /// Leave every monitor on and the layout alone: another program may answer each change of the
    /// displays with one of its own, and every layout starts the next round.
    LeaveAlone,
}

/// Counts the drops of a stream's virtual display (issue #482). The first [`Self::FREE`] within
/// [`Self::WINDOW`] are recovered at once with the full layout. From the next one on the display
/// is only switched on again, each time after a longer wait ([`Self::DELAYS`]). Once it has
/// stayed on for [`Self::PLACE_AFTER`] the layout is put back, at most [`Self::PLACEMENTS`] times,
/// so an answer to that layout cannot start the rounds for good. After [`Self::CALM`] without a
/// drop or such a layout, all counts start again. What the user, the lock
/// screen, a resume or the host itself did to the displays is no such drop ([`Self::excuse`]).
#[derive(Debug, Default)]
pub struct DropWatch {
    /// The drops that count, for as long as they do.
    drops: Vec<Instant>,
    /// Drops since the display is only switched on again; 0 while all is as usual.
    held: usize,
    /// The last drop that counted, or the last time the layout was put back after one.
    last: Option<Instant>,
    excused_until: Option<Instant>,
    place_at: Option<Instant>,
    placements: usize,
    /// Layouts Windows refused since the counts last started.
    refusals: usize,
    /// The wait the display was last told to keep.
    told: Duration,
}

impl DropWatch {
    pub const FREE: usize = 2;
    pub const WINDOW: Duration = Duration::from_secs(60);
    /// The last one is the limit. Well under the time after which the capture shows the PC's main
    /// screen in place of a missing display.
    pub const DELAYS: [Duration; 3] = [
        Duration::from_secs(2),
        Duration::from_secs(3),
        Duration::from_secs(5),
    ];
    pub const PLACE_AFTER: Duration = Duration::from_secs(15);
    pub const PLACEMENTS: usize = 2;
    /// A layout Windows refused changed nothing the other program could answer: it is tried
    /// again this much later, and this often, before the display stays where it is.
    pub const RETRY: Duration = Duration::from_secs(2);
    pub const RETRIES: usize = 3;
    pub const CALM: Duration = Duration::from_secs(60);
    /// How long a change the host made to the displays itself explains a drop.
    pub const OWN_CHANGE: Duration = Duration::from_secs(5);

    /// A drop within `time` from now has a known reason and does not count.
    pub fn excuse(&mut self, now: Instant, time: Duration) {
        let until = now + time;
        self.excused_until = Some(self.excused_until.map_or(until, |last| last.max(until)));
    }

    /// The stream comes back, which switches displays on its own. Not for as long while the
    /// display is only switched on again: reconnecting must not bring the rounds back.
    pub fn excuse_return(&mut self, now: Instant) {
        self.settle(now);
        let time = if self.holding() {
            Self::OWN_CHANGE
        } else {
            super::LayoutWatch::EXCUSE
        };
        self.excuse(now, time);
    }

    fn excused(&self, now: Instant) -> bool {
        self.excused_until.is_some_and(|until| now < until)
    }

    /// The display was off and is on again. `arrived`: a monitor that was not connected before
    /// came with it, so somebody plugged one in.
    pub fn dropped(&mut self, now: Instant, arrived: bool) -> DropAction {
        self.settle(now);
        self.place_at = None;
        if arrived || self.excused(now) {
            return DropAction::LayOut;
        }
        self.drops
            .retain(|at| now.duration_since(*at) < Self::WINDOW);
        self.drops.push(now);
        self.last = Some(now);
        if self.held == 0 && self.drops.len() <= Self::FREE {
            return DropAction::LayOut;
        }
        self.held += 1;
        if self.placements < Self::PLACEMENTS {
            self.place_at = Some(now + Self::PLACE_AFTER);
        }
        DropAction::LeaveAlone
    }

    /// Back to normal once the display stayed on for long enough.
    fn settle(&mut self, now: Instant) {
        if self
            .last
            .is_some_and(|last| now.duration_since(last) >= Self::CALM)
        {
            self.drops.clear();
            self.held = 0;
            self.last = None;
            self.placements = 0;
            self.refusals = 0;
        }
    }

    /// Whether the display is only switched on again for now, with the monitors left on.
    pub fn holding(&self) -> bool {
        self.held != 0
    }

    /// How long the display has to stay off before the next drop is recovered, when that
    /// changed since the last call.
    pub fn new_delay(&mut self, now: Instant) -> Option<Duration> {
        self.settle(now);
        let recent = self
            .drops
            .iter()
            .filter(|at| now.duration_since(**at) < Self::WINDOW)
            .count();
        let delay = if self.excused(now) || (self.held == 0 && recent < Self::FREE) {
            Duration::ZERO
        } else {
            Self::DELAYS[self.held.min(Self::DELAYS.len() - 1)]
        };
        (std::mem::replace(&mut self.told, delay) != delay).then_some(delay)
    }

    /// Whether to put the stream's layout back now: true once after a drop, while the display
    /// is on (`shown`).
    pub fn place_due(&mut self, now: Instant, shown: bool) -> bool {
        if !shown || self.place_at.is_none_or(|at| now < at) {
            return false;
        }
        self.place_at = None;
        self.placements += 1;
        self.last = Some(now);
        true
    }

    /// Windows refused the layout [`Self::place_due`] asked for: the attempt does not count, and
    /// whether it is made again.
    pub fn refused(&mut self, now: Instant) -> bool {
        self.placements = self.placements.saturating_sub(1);
        self.refusals += 1;
        let again = self.refusals <= Self::RETRIES;
        if again {
            self.place_at = Some(now + Self::RETRY);
        }
        again
    }

    /// Whether the layout is still to be put back, so nothing else needs to do it meanwhile.
    pub fn placing(&self) -> bool {
        self.place_at.is_some()
    }
}
