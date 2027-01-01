//! Whether a captured display was moved on the desktop since its capture opened.
use std::time::{Duration, Instant};

/// Where a display was when its capture opened. A change of the main display keeps the monitor
/// handle and only moves the display, and Windows Graphics Capture can stay silent from then on
/// without an error, whoever moved it: a capture of a moved display opens again. A display that
/// never moved costs nobody a pause.
#[derive(Debug)]
pub struct DisplayPlace {
    last: Option<(i32, i32)>,
    moved: bool,
    next_look: Instant,
}

impl DisplayPlace {
    /// Reading the place is cheap, and the picture stands still until the move is seen.
    pub const INTERVAL: Duration = Duration::from_millis(100);

    /// `opened_at` is read before the capture opens, so a move while it opens is seen too.
    pub fn new(opened_at: Option<(i32, i32)>, now: Instant) -> Self {
        Self {
            last: opened_at,
            moved: false,
            next_look: now + Self::INTERVAL,
        }
    }

    /// True once the display was moved and two looks in a row find it at the same place: Windows
    /// can move it twice in one change. Also when it is back where it was, as the capture can
    /// have fallen silent in between. None from `place` is a display that is gone for now.
    pub fn moved(&mut self, now: Instant, place: impl FnOnce() -> Option<(i32, i32)>) -> bool {
        if now < self.next_look {
            return false;
        }
        self.next_look = now + Self::INTERVAL;
        let Some(place) = place() else {
            return false;
        };
        let steady = self.last.replace(place).is_none_or(|last| last == place);
        self.moved |= !steady;
        self.moved && steady
    }

    /// Whether a picture that arrives with the display at `place` comes after a move: Windows
    /// delivers a black or half-built one then, which would stand still on the player's screen
    /// until the capture is open again. The last picture before the move stays instead, and
    /// [`Self::moved`] opens the capture again in any case.
    pub fn after_move(&mut self, place: Option<(i32, i32)>) -> bool {
        self.moved |= place.is_some() && self.last.is_some() && place != self.last;
        self.moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What each look in turn answers, 100 ms apart.
    fn looks(opened_at: Option<(i32, i32)>, places: &[Option<(i32, i32)>]) -> Vec<bool> {
        let start = Instant::now();
        let mut place = DisplayPlace::new(opened_at, start);
        (1..)
            .zip(places)
            .map(|(look, at)| place.moved(start + DisplayPlace::INTERVAL * look, || *at))
            .collect()
    }

    const MAIN: Option<(i32, i32)> = Some((0, 0));
    const BESIDE: Option<(i32, i32)> = Some((5120, 0));

    #[test]
    fn a_display_that_stays_where_it_is_never_opens_its_capture_again() {
        assert_eq!(looks(MAIN, &[MAIN; 50]), [false; 50]);
        assert_eq!(looks(BESIDE, &[BESIDE, None, None, BESIDE]), [false; 4]);
        // Nothing was read as it opened: the first look is where it is.
        assert_eq!(looks(None, &[BESIDE, BESIDE]), [false; 2]);
    }

    #[test]
    fn a_moved_display_opens_its_capture_again_once_it_stands_still() {
        assert_eq!(looks(BESIDE, &[MAIN, MAIN]), [false, true]);
        assert_eq!(looks(MAIN, &[BESIDE, BESIDE]), [false, true]);
        let between = Some((2560, 0));
        assert_eq!(looks(BESIDE, &[between, MAIN, MAIN]), [false, false, true]);
        assert_eq!(looks(BESIDE, &[None, MAIN, MAIN]), [false, false, true]);
    }

    #[test]
    fn a_display_moved_away_and_back_opens_its_capture_again_too() {
        assert_eq!(looks(MAIN, &[BESIDE, MAIN, MAIN]), [false, false, true]);
    }

    #[test]
    fn a_picture_from_after_a_move_is_not_shown_and_the_capture_opens_again() {
        let start = Instant::now();
        let mut place = DisplayPlace::new(BESIDE, start);
        assert!(!place.after_move(BESIDE));
        // A display that is gone for now has not moved.
        assert!(!place.after_move(None));
        assert!(place.after_move(MAIN));
        // Back before anybody looked: what was left out must still come from a new capture.
        assert!(place.after_move(BESIDE));
        assert!(place.moved(start + DisplayPlace::INTERVAL, || BESIDE));
        // Nothing was read as it opened, so nothing says that it moved.
        assert!(!DisplayPlace::new(None, start).after_move(MAIN));
    }

    #[test]
    fn the_place_is_not_read_more_often_than_the_interval() {
        let start = Instant::now();
        let mut place = DisplayPlace::new(MAIN, start);
        let early = start + DisplayPlace::INTERVAL / 2;
        assert!(!place.moved(early, || panic!("read too early")));
        assert!(!place.moved(start + DisplayPlace::INTERVAL, || BESIDE));
        assert!(!place.moved(
            start + DisplayPlace::INTERVAL + DisplayPlace::INTERVAL / 2,
            || { panic!("read too early") }
        ));
    }
}
