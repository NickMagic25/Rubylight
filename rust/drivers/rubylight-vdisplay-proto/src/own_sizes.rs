//! Sizes the player adds to the virtual display, for games that only know shapes no stream has,
//! such as 1280x1024. The driver puts them behind every size it lists by itself.

use crate::modes::{self, Mode};
use alloc::vec;
use alloc::vec::Vec;

/// How many sizes one monitor takes.
pub const MAX_OWN_SIZES: usize = 8;

/// One size and its refresh rate in millihertz.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct OwnSize {
    pub width: u32,
    pub height: u32,
    pub refresh_mhz: u32,
}

impl OwnSize {
    /// Even on both axes, as the encoders' chroma needs it.
    #[must_use]
    pub fn valid(&self) -> bool {
        modes::valid_mode(self.width, self.height, self.refresh_mhz)
            && self.width.is_multiple_of(2)
            && self.height.is_multiple_of(2)
    }
}

/// What Windows is told: `modes`, the sizes derived for games
/// ([`modes::with_game_sizes`]) and then the player's own.
///
/// A size that doesn't fit into the preferred one is left out. Many games start in the largest
/// size of the list, and that has to stay the stream's. A size that is listed already keeps its
/// one entry. A rate above both the display's and 60 Hz comes down to the faster of them.
///
/// As with the derived sizes, only the copy sent to Windows is expanded, so none of them ever
/// takes one of the history's places ([`modes::MODE_LIST_CAP`]).
#[must_use]
pub fn listed(modes: Vec<Mode>, own: &[OwnSize]) -> Vec<Mode> {
    let mut modes = modes::with_game_sizes(modes);
    let Some(first) = modes.first() else {
        return modes;
    };
    let (width, height) = (first.width, first.height);
    let fastest = first.refresh_mhz.iter().copied().max().unwrap_or(0);
    let fastest = fastest.max(60_000);
    for size in own.iter().take(MAX_OWN_SIZES) {
        if size.valid()
            && size.width <= width
            && size.height <= height
            && !modes
                .iter()
                .any(|m| (m.width, m.height) == (size.width, size.height))
        {
            modes.push(Mode {
                width: size.width,
                height: size.height,
                refresh_mhz: vec![size.refresh_mhz.min(fastest)],
            });
        }
    }
    modes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::{MODE_LIST_CAP, advertised_modes, flatten, with_game_sizes};

    fn size(width: u32, height: u32, refresh_mhz: u32) -> OwnSize {
        OwnSize {
            width,
            height,
            refresh_mhz,
        }
    }
    fn stream(width: u32, height: u32, refresh_mhz: u32) -> Vec<Mode> {
        let requested = Mode {
            width,
            height,
            refresh_mhz: vec![refresh_mhz],
        };
        advertised_modes(requested, &[])
    }

    #[test]
    fn own_sizes_follow_everything_the_driver_lists_by_itself() {
        let modes = stream(1920, 1080, 120_000);
        let before = with_game_sizes(modes.clone());
        assert_eq!(listed(modes.clone(), &[]), before);
        let own = [
            size(1280, 1024, 60_000),
            size(640, 480, 75_000),
            size(1720, 720, 60_000),
        ];
        let list = listed(modes, &own);
        assert!(list.starts_with(&before));
        let added: Vec<_> = flatten(&list[before.len()..])
            .map(|m| size(m.width, m.height, m.refresh_mhz))
            .collect();
        assert_eq!(added, own);
    }

    #[test]
    fn no_own_size_is_larger_or_faster_than_the_stream_or_listed_twice() {
        // The largest entry is what a game starts in by default, issue #119 what it did with
        // the fastest one.
        for (width, height, rate) in [
            (1920, 1080, 120_000),
            (1280, 720, 60_000),
            (3440, 1440, 480_000),
            (1080, 2400, 60_000),
            (1280, 1024, 30_000),
        ] {
            let modes = stream(width, height, rate);
            let without = with_game_sizes(modes.clone());
            let list = listed(
                modes,
                &[
                    size(3840, 2160, 60_000),
                    size(1280, 1024, 1_000_000),
                    size(1280, 1024, 60_000),
                    size(1024, 768, 85_000),
                    size(width, height, 60_000),
                    size(1024, 600, 1_000_000),
                ],
            );
            for mode in &list[without.len()..] {
                assert!(mode.width <= width && mode.height <= height, "{mode:?}");
                assert_eq!(mode.refresh_mhz, [rate.max(60_000)]);
            }
            for (at, mode) in list.iter().enumerate() {
                let same = |m: &&Mode| (m.width, m.height) == (mode.width, mode.height);
                assert_eq!(list.iter().position(|m| same(&m)), Some(at), "{mode:?}");
            }
        }
    }

    #[test]
    fn a_full_history_keeps_its_places() {
        let mut history = Vec::new();
        for i in 0..20 {
            let requested = Mode {
                width: 3024 - i * 32,
                height: 1964 - i * 24,
                refresh_mhz: vec![60_000],
            };
            history = advertised_modes(requested, &history);
            let own = size(1280, 1024, 60_000);
            let list = listed(history.clone(), &[own]);
            let added = flatten(&list).filter(|m| (m.width, m.height) == (1280, 1024));
            assert_eq!(added.count(), 1);
            assert!(!history.iter().any(|m| m.height == 1024));
        }
        assert_eq!(history.len(), MODE_LIST_CAP);
    }

    #[test]
    fn odd_sizes_and_impossible_rates_are_no_own_sizes() {
        assert!(size(1280, 1024, 60_000).valid());
        for bad in [
            size(1281, 1024, 60_000),
            size(1280, 1023, 60_000),
            size(0, 1024, 60_000),
            size(1280, 1024, 0),
        ] {
            assert!(!bad.valid(), "{bad:?}");
        }
        assert_eq!(listed(Vec::new(), &[size(1280, 1024, 60_000)]), []);
    }
}
