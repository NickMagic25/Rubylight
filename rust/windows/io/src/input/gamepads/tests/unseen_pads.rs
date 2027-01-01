//! Xbox pads on a Windows without the driver that shows them to games: what Automatic gives
//! instead, what a type chosen by hand keeps, and what the stream says.

use super::*;
use butterpollo_input_policy::input_policy::{
    VHF_DS4, VHF_DUALSENSE, VHF_XBOX_ONE, VHF_XBOX_SERIES, VIGEM_X360, XINPUT_X360,
};

/// Pads of a driver with every profile, on a Windows without its Xbox driver.
fn server(configured: u16) -> Gamepads {
    let mut pads = scripted_pads();
    pads.profile = configured;
    pads.available = !0;
    (pads.sight.no_xbox_driver, pads.sight.has_xinput) = (true, true);
    pads.set_warnings(Default::default());
    pads
}

fn arrive(pads: &mut Gamepads, id: u8, kind: u8) {
    pads.apply(&Event::Arrival {
        id,
        kind,
        capabilities: 0,
        buttons: 0,
    })
    .unwrap();
}

fn told(pads: &Gamepads) -> Vec<String> {
    let warnings = pads.warnings.snapshot();
    warnings.into_iter().map(|warning| warning.code).collect()
}

#[test]
fn automatic_gives_the_pad_games_see_and_says_so() {
    let mut pads = server(0);
    arrive(&mut pads, 0, 1);
    arrive(&mut pads, 1, 2);
    assert_eq!(pads.profiles[&0], XINPUT_X360);
    assert_eq!(pads.profiles[&1], VHF_DUALSENSE, "Windows shows this one");
    assert_eq!(told(&pads), ["input_xbox_stand_in"]);
    // Every state asks for the pad again: it may not be plugged a second time.
    let calls = script(&mut pads).calls.len();
    pads.apply(&state(0, 0b11)).unwrap();
    assert_eq!(script(&mut pads).calls[calls..], ["submit 0"]);
    pads.apply(&state(1, 0b10)).unwrap();
    assert!(told(&pads).is_empty(), "it left");
}

#[test]
fn a_fifth_xbox_controller_is_a_dualshock_4_here_too() {
    let mut pads = server(0);
    for id in 0..5 {
        arrive(&mut pads, id, 1);
    }
    assert_eq!(pads.profiles[&3], XINPUT_X360);
    assert_eq!(pads.profiles[&4], VHF_DS4);
}

#[test]
fn a_chosen_type_stays_until_its_player_asks_and_comes_back() {
    for chosen in [VHF_XBOX_ONE, VHF_XBOX_SERIES] {
        let mut pads = server(chosen);
        arrive(&mut pads, 0, 1);
        assert_eq!(pads.profiles[&0], chosen);
        assert_eq!(told(&pads), ["input_xbox_unseen"]);
        let mut policy = pads.policy.clone();
        policy.xinput_instead = true;
        pads.set_policy(policy.clone()).unwrap();
        assert_eq!(pads.profiles[&0], XINPUT_X360);
        assert!(told(&pads).is_empty());
        policy.xinput_instead = false;
        pads.set_policy(policy).unwrap();
        assert_eq!(pads.profiles[&0], chosen);
        assert_eq!(told(&pads), ["input_xbox_unseen"]);
    }
}

/// A co-op session starts only once each player's pad has reached XInput.
#[test]
fn every_co_op_player_gets_the_pad_games_see() {
    use crate::nucleus::pads::session_profile;
    let mut pads = server(session_profile(VHF_XBOX_SERIES, true));
    pads.policy.stand_in_past_xinput = false;
    for id in 0..4 {
        arrive(&mut pads, id, 1);
        assert_eq!(pads.profiles[&u16::from(id)], XINPUT_X360);
    }
    assert_eq!(told(&pads), ["input_xbox_stand_in"]);
    // Where Windows shows the session's pad, or it needs no Xbox driver, it stays.
    assert_eq!(session_profile(VHF_XBOX_SERIES, false), VHF_XBOX_SERIES);
    for other in [XINPUT_X360, VIGEM_X360] {
        assert_eq!(session_profile(other, true), other);
    }
}

/// XInput's four places are also for background games' pads, which the streams don't count.
#[test]
fn no_pad_goes_before_its_replacement_has_a_place() {
    use crate::input::gamepad_backend::Hold;
    // Chosen by hand and pressed: the pad stays, and what is wrong stays told.
    let mut pads = server(VHF_XBOX_SERIES);
    arrive(&mut pads, 0, 1);
    for hold in [Hold::Full, Hold::Resting] {
        script(&mut pads).hold = Some(hold);
        let calls = script(&mut pads).calls.len();
        let mut policy = pads.policy.clone();
        policy.xinput_instead = true;
        pads.set_policy(policy).unwrap();
        pads.apply(&state(0, 1)).unwrap();
        assert_eq!(pads.profiles[&0], VHF_XBOX_SERIES);
        assert_eq!(script(&mut pads).calls[calls..], ["submit 0"], "{hold:?}");
        assert_eq!(told(&pads), ["input_xbox_unseen"]);
    }
    // A place is free again: the next input takes it.
    script(&mut pads).hold = None;
    pads.apply(&state(0, 1)).unwrap();
    assert_eq!(pads.profiles[&0], XINPUT_X360);
    assert!(told(&pads).is_empty());

    // Automatic gives what a fifth Xbox controller gets, and keeps it.
    let mut pads = server(0);
    script(&mut pads).hold = Some(Hold::Full);
    arrive(&mut pads, 0, 1);
    assert_eq!(pads.profiles[&0], VHF_DS4);
    assert_eq!(told(&pads), ["input_xinput_full"]);
    script(&mut pads).hold = None;
    pads.apply(&state(0, 1)).unwrap();
    assert_eq!(pads.profiles[&0], VHF_DS4, "none changes in a game");
}

/// XInput refuses a pad in every slot alike, so one refusal is enough.
#[test]
fn a_refused_xinput_pad_is_asked_for_once() {
    let mut pads = server(0);
    let refusal = Err(anyhow::anyhow!("no place"));
    script(&mut pads).plugs.push_back(refusal);
    // For the VHF driver's pads the next slot may help.
    script(&mut pads).every_slot = true;
    let arrival = Event::Arrival {
        id: 0,
        kind: 1,
        capabilities: 0,
        buttons: 0,
    };
    pads.apply(&arrival).unwrap_err();
    assert_eq!(script(&mut pads).calls, ["plug 0"]);
}

#[test]
fn an_ordinary_windows_gets_its_xbox_pad() {
    let mut pads = server(0);
    pads.sight.no_xbox_driver = false;
    arrive(&mut pads, 0, 1);
    assert_eq!(pads.profiles[&0], VHF_XBOX_SERIES);
    assert!(told(&pads).is_empty());
}

/// Whether XInput, as a game asks it, has a player holding A.
fn a_game_sees_a_held() -> bool {
    type GetState = unsafe extern "system" fn(u32, *mut [u32; 4]) -> u32;
    let library = crate::os_helpers::system_library("xinput1_4.dll").unwrap();
    // SAFETY: XInputGetState's signature; [u32; 4] has XINPUT_STATE's size and alignment.
    let get = unsafe { library.get::<GetState>(b"XInputGetState\0") }.unwrap();
    (0..4).any(|player| {
        let mut state = [0; 4];
        // SAFETY: the player is in range and `state` is writable for the call.
        // A is XINPUT_GAMEPAD_A in the buttons, the low half of the second word.
        unsafe { get(player, &mut state) == 0 && state[1] & 0x1000 != 0 }
    })
}

/// Holds A for `time`, with the thread's own refresh; whether a game saw it at the end.
fn hold_a(pads: &mut Gamepads, time: Duration) -> bool {
    let end = Instant::now() + time;
    let mut held = state(0, 1);
    if let Event::Controller { buttons, .. } = &mut held {
        *buttons = 0x1000;
    }
    while Instant::now() < end {
        // A pad that just started may refuse its first reports.
        let _ = pads.apply(&held);
        let _ = pads.refresh();
        pads.look_at_pads();
        std::thread::sleep(Duration::from_millis(8));
    }
    a_game_sees_a_held()
}

#[test]
#[ignore = "plugs a pad on the installed gamepad driver; for a throw-away PC without controllers"]
fn a_game_sees_automatic_and_the_pressed_type_on_any_windows() {
    use crate::input::unseen_pads::xbox_driver_missing;
    let missing = xbox_driver_missing();
    println!("Windows' Xbox driver is missing: {missing}");
    let open = |profile| {
        let mut pads = Gamepads::open(profile).unwrap();
        pads.sight.no_xbox_driver = missing;
        arrive(&mut pads, 0, 1);
        pads
    };
    let mut automatic = open(0);
    // Longer than a pad is given before the stream says that nobody sees it.
    assert!(hold_a(&mut automatic, Duration::from_secs(13)), "Automatic");
    println!("Automatic: {:?} {:?}", automatic.profiles, told(&automatic));
    let expected: &[&str] = if missing {
        &["input_xbox_stand_in"]
    } else {
        &[]
    };
    assert_eq!(told(&automatic), expected);
    drop(automatic);
    std::thread::sleep(Duration::from_secs(2));

    let mut chosen = open(VHF_XBOX_SERIES);
    let seen = hold_a(&mut chosen, Duration::from_secs(13));
    println!("Xbox Series: seen {seen} {:?}", told(&chosen));
    assert_eq!(seen, !missing);
    let expected: &[&str] = if missing { &["input_xbox_unseen"] } else { &[] };
    assert_eq!(told(&chosen), expected);
    // The driver was there all along: what the look alone finds.
    let slot = chosen.active[&0];
    let look = crate::input::unseen_pads::look(slot, true);
    println!("looked at: {look:?}");
    assert_eq!(look.is_some(), missing);
    assert_eq!(crate::input::unseen_pads::look(slot, false), None);

    let mut policy = chosen.policy.clone();
    policy.xinput_instead = true;
    chosen.set_policy(policy).unwrap();
    assert!(
        hold_a(&mut chosen, Duration::from_secs(5)),
        "after the press"
    );
    println!("after the press: {:?} {:?}", chosen.profiles, told(&chosen));
}
