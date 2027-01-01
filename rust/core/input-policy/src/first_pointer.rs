//! Brings the PC's pointer onto the streamed display before a stream's first tap or mouse
//! move, which would otherwise land on a monitor the player does not see.

use crate::input::Input;

/// One stream's pointer. It is brought over at most once: the player may take it to another
/// monitor on purpose later, and a pointer already on the display stays where it is.
/// A move of one pixel is not the player's: Moonlight clients send one there and back as they
/// connect, to wake the display.
#[derive(Debug, Default)]
pub struct FirstPointer {
    settled: bool,
}

impl FirstPointer {
    /// Puts a move to the middle of the display before the first event in `events` that acts
    /// at the pointer. `elsewhere` says whether the pointer is off the streamed display, or
    /// None while nobody knows, which leaves the question to the next event.
    pub fn bring(&mut self, events: &mut Vec<Input>, elsewhere: impl FnOnce() -> Option<bool>) {
        if self.settled {
            return;
        }
        let Some(first) = events.iter().position(|event| match event {
            Input::Relative { x, y } => x.unsigned_abs().max(y.unsigned_abs()) > 1,
            Input::Absolute { .. }
            | Input::MouseButton { down: true, .. }
            | Input::Scroll { .. }
            | Input::Touchpad { .. } => true,
            _ => false,
        }) else {
            return;
        };
        // This one says itself where on the display the pointer goes.
        if matches!(events[first], Input::Absolute { .. }) {
            self.settled = true;
            return;
        }
        let Some(elsewhere) = elsewhere() else {
            return;
        };
        self.settled = true;
        if elsewhere {
            events.insert(
                first,
                Input::Absolute {
                    x: 1,
                    y: 1,
                    width: 2,
                    height: 2,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOVE: Input = Input::Relative { x: 3, y: 4 };
    const PRESS: Input = Input::MouseButton {
        button: 1,
        down: true,
    };
    const RELEASE: Input = Input::MouseButton {
        button: 1,
        down: false,
    };
    const MIDDLE: Input = Input::Absolute {
        x: 1,
        y: 1,
        width: 2,
        height: 2,
    };

    fn brought(
        pointer: &mut FirstPointer,
        events: &[Input],
        elsewhere: Option<bool>,
    ) -> Vec<Input> {
        let mut events = events.to_vec();
        pointer.bring(&mut events, || elsewhere);
        events
    }

    #[test]
    fn the_first_tap_lands_on_the_display_the_player_sees() {
        let mut pointer = FirstPointer::default();
        assert_eq!(
            brought(&mut pointer, &[RELEASE, PRESS, RELEASE], Some(true)),
            [RELEASE, MIDDLE, PRESS, RELEASE]
        );
        // Taken to another monitor later, it stays there.
        assert_eq!(brought(&mut pointer, &[PRESS], Some(true)), [PRESS]);
        let mut pointer = FirstPointer::default();
        assert_eq!(brought(&mut pointer, &[MOVE], Some(true)), [MIDDLE, MOVE]);
    }

    #[test]
    fn a_connecting_client_waking_the_display_leaves_the_pointer_alone() {
        let wake = [
            Input::Relative { x: 1, y: 1 },
            Input::Relative { x: -1, y: -1 },
        ];
        for elsewhere in [Some(true), Some(false)] {
            let mut pointer = FirstPointer::default();
            assert_eq!(brought(&mut pointer, &wake, elsewhere), wake);
            // The player's own first move is still to come.
            assert_eq!(brought(&mut pointer, &[MOVE], Some(true)), [MIDDLE, MOVE]);
        }
    }

    #[test]
    fn a_pointer_on_the_display_stays_where_it_is() {
        let mut pointer = FirstPointer::default();
        assert_eq!(brought(&mut pointer, &[MOVE], Some(false)), [MOVE]);
        assert_eq!(brought(&mut pointer, &[PRESS], Some(true)), [PRESS]);
        // A position of the player's own settles it as well.
        let at = Input::Absolute {
            x: 5,
            y: 6,
            width: 100,
            height: 100,
        };
        let mut pointer = FirstPointer::default();
        let tap = [at, PRESS];
        assert_eq!(brought(&mut pointer, &tap, Some(true)), tap);
        assert_eq!(brought(&mut pointer, &[PRESS], Some(true)), [PRESS]);
    }

    #[test]
    fn a_pointer_nobody_can_place_yet_is_asked_about_again() {
        let mut pointer = FirstPointer::default();
        assert_eq!(brought(&mut pointer, &[MOVE], None), [MOVE]);
        // Keys and a release say nothing about the pointer.
        assert_eq!(brought(&mut pointer, &[RELEASE], Some(true)), [RELEASE]);
        assert_eq!(brought(&mut pointer, &[PRESS], Some(true)), [MIDDLE, PRESS]);
    }
}
