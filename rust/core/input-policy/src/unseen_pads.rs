//! Virtual pads that no game can see, and what the stream says about them.
//!
//! The gamepad driver makes a HID device. For its Xbox One and Series pads, Windows' own
//! `xinputhid` has to load on it before XInput lists the pad, and most programs leave such a
//! device alone in raw HID as an XInput one. Windows Server comes without that driver, so
//! there the pad exists and nothing reads it (nightjar#535). The XInput pad needs none of
//! Windows' Xbox drivers.
use crate::{input_policy::XINPUT_X360, xinput_players::is_xbox};
use std::collections::{BTreeMap, BTreeSet};

/// Why games can't see a pad that was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unseen {
    /// This Windows has no driver for Xbox One and Series pads.
    NoXboxDriver,
    /// Windows doesn't run the pad's device: Device Manager's number.
    Problem(u32),
    /// Windows never listed the pad's device.
    NotListed,
    /// The device runs, but Windows' Xbox driver didn't load on it.
    NotXbox,
}
impl Unseen {
    /// Whether the pad lacks only Windows' Xbox driver, so that the XInput pad helps.
    pub fn wants_xbox_driver(self) -> bool {
        matches!(self, Self::NoXboxDriver | Self::NotXbox)
    }
}

/// The pad a controller gets in place of `profile`, which the policy chose. On a Windows without
/// the driver for Xbox pads (`no_driver`), Automatic takes the XInput pad by itself. A type that
/// was `chosen` by name stays until its player presses the button (`pressed`).
pub fn seen_instead(
    profile: u16,
    available: u32,
    no_driver: bool,
    chosen: bool,
    pressed: bool,
) -> Option<u16> {
    let offered = available & (1 << (XINPUT_X360 - 1)) != 0;
    (is_xbox(profile) && offered && (pressed || (no_driver && !chosen))).then_some(XINPUT_X360)
}

/// Controller numbers for people, who count from 1.
fn numbers<'a>(controllers: impl Iterator<Item = &'a u16>) -> String {
    let numbers: Vec<String> = controllers.map(|id| (id + 1).to_string()).collect();
    numbers.join(", ")
}

/// What the stream says about the controllers (numbered from 0, as on the wire) games can't see:
/// those that lack only Windows' Xbox driver (`xbox`), or the others. `offered`: the gamepad
/// driver has the XInput pad.
pub fn unseen_text(unseen: &BTreeMap<u16, Unseen>, xbox: bool, offered: bool) -> Option<String> {
    let those = || (unseen.iter()).filter(|(_, why)| why.wants_xbox_driver() == xbox);
    let why = those().map(|(_, why)| *why).min()?;
    let numbers = numbers(those().map(|(id, _)| id));
    Some(match why {
        Unseen::NoXboxDriver | Unseen::NotXbox if !offered => format!(
            "Games can't see controller {numbers}: Windows has no driver for Xbox One and Xbox Series controllers or didn't load it. The installed gamepad driver is too old for the type that needs none. Run Rubylight setup again, then reconnect."
        ),
        Unseen::NoXboxDriver => format!(
            "Games can't see controller {numbers}: this Windows has no driver for Xbox One and Xbox Series controllers. Windows Server comes without it. Xbox 360 (works without focus) needs no such driver: choose it as the Virtual controller type of this device or game, then reconnect."
        ),
        Unseen::NotXbox => format!(
            "Games can't see controller {numbers}: Windows didn't load its Xbox controller driver. Xbox 360 (works without focus) needs no such driver: choose it as the Virtual controller type of this device or game, then reconnect."
        ),
        Unseen::Problem(code) => format!(
            "Games can't see controller {numbers}: Windows couldn't start its device (code {code}). Reconnect. If that doesn't help, restart this PC."
        ),
        Unseen::NotListed => format!(
            "Games can't see controller {numbers}: Windows didn't list its device. Reconnect. If that doesn't help, restart this PC."
        ),
    })
}

/// What the stream says while Automatic gives `controllers` the XInput pad because this Windows
/// has no driver for the Xbox Series one.
pub fn instead_text(controllers: &BTreeSet<u16>) -> Option<String> {
    if controllers.is_empty() {
        return None;
    }
    let numbers = numbers(controllers.iter());
    Some(format!(
        "Controller {numbers} plays as Xbox 360 (works without focus): this Windows has no driver for Xbox One and Xbox Series controllers. Every open game that uses XInput receives its input, not only the one in front."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input_policy::{VHF_DS4, VHF_DUALSENSE, VHF_XBOX_ONE, VHF_XBOX_SERIES, VIGEM_X360};

    #[test]
    fn automatic_takes_the_pad_games_see_and_a_chosen_type_waits_for_the_press() {
        for xbox in [VHF_XBOX_ONE, VHF_XBOX_SERIES] {
            let get = |no_driver, chosen, pressed| {
                seen_instead(xbox, !0, no_driver, chosen, pressed) == Some(XINPUT_X360)
            };
            assert!(get(true, false, false), "Automatic on Windows Server");
            assert!(!get(true, true, false), "never in silence");
            assert!(get(true, true, true) && get(false, true, true));
            assert!(!get(false, false, false), "an ordinary Windows");
            // An older driver doesn't have the XInput pad.
            let older = !(1 << (XINPUT_X360 - 1));
            assert_eq!(seen_instead(xbox, older, true, false, true), None);
        }
        for other in [VHF_DS4, VHF_DUALSENSE, VIGEM_X360, XINPUT_X360] {
            assert_eq!(seen_instead(other, !0, true, false, true), None);
        }
    }

    #[test]
    fn each_unseen_controller_is_named_with_the_reason_and_the_way_out() {
        assert_eq!(unseen_text(&BTreeMap::new(), true, true), None);
        let unseen = BTreeMap::from([
            (0, Unseen::NotXbox),
            (1, Unseen::Problem(28)),
            (2, Unseen::NoXboxDriver),
        ]);
        let xbox = unseen_text(&unseen, true, true).unwrap();
        assert!(
            xbox.starts_with("Games can't see controller 1, 3: this Windows has no driver"),
            "{xbox}"
        );
        assert!(xbox.contains("choose it as"), "{xbox}");
        let older = unseen_text(&unseen, true, false).unwrap();
        assert!(
            older.contains("Run Rubylight setup again") && !older.contains("choose it as"),
            "an older driver would refuse that type: {older}"
        );
        let other = unseen_text(&unseen, false, true).unwrap();
        assert!(
            other.starts_with("Games can't see controller 2: ") && other.contains("(code 28)"),
            "{other}"
        );
        assert!(!other.contains("Xbox"), "{other}");
    }

    #[test]
    fn a_pad_automatic_replaced_is_said_too() {
        assert_eq!(instead_text(&BTreeSet::new()), None);
        let two = instead_text(&BTreeSet::from([0, 1])).unwrap();
        assert!(
            two.starts_with("Controller 1, 2 plays as Xbox 360"),
            "{two}"
        );
    }
}
