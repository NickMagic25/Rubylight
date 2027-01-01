//! Who may use USB devices on the PC, and what an update leaves as it was.
use super::*;

fn browser(perm: u32, extra: Value) -> Client {
    let mut client = Client::paired_over_webrtc("Browser".into(), &"a".repeat(32), &"b".repeat(64));
    client.perm = perm;
    client.extra.extend(client_with(perm, extra).extra);
    client
}
fn invited(perm: u32, mut extra: Value) -> Client {
    extra[crate::invites::MARKER] = json!({"until": 1, "permission": "controller-keyboard-mouse"});
    client_with(perm, extra)
}

#[test]
fn usb_follows_keyboard_and_mouse_for_own_devices_and_an_answer_wins() {
    let (none, yes, no) = (
        json!({}),
        json!({"allow_usb": true}),
        json!({"allow_usb": false}),
    );
    let keyboard = 1 << 12;
    let mouse = 1 << 11;
    type Make = fn(u32, Value) -> Client;
    let own: Make = client_with;
    let guest: Make = invited;
    let web: Make = browser;
    for (what, make, perm, extra, allowed) in [
        ("own, keyboard and mouse", own, KEYBOARD_MOUSE, &none, true),
        (
            "own, first device",
            own,
            FIRST_DEVICE_PERMISSION,
            &none,
            true,
        ),
        ("own, keyboard only", own, keyboard, &none, false),
        ("own, mouse only", own, mouse, &none, false),
        (
            "own, watch only",
            own,
            LATER_DEVICE_PERMISSION,
            &none,
            false,
        ),
        (
            "own, watch only, yes",
            own,
            LATER_DEVICE_PERMISSION,
            &yes,
            true,
        ),
        ("own, everything, no", own, u32::MAX, &no, false),
        ("invited", guest, u32::MAX, &none, false),
        ("invited, yes", guest, KEYBOARD_MOUSE, &yes, true),
        ("invited, yes, no mouse", guest, keyboard, &yes, false),
        ("invited, no", guest, u32::MAX, &no, false),
        ("browser", web, u32::MAX, &none, false),
        ("browser, yes", web, KEYBOARD_MOUSE, &yes, true),
        ("browser, yes, no keyboard", web, mouse, &yes, false),
    ] {
        let mut client = make(perm, extra.clone());
        assert_eq!(client.allows_usb(), allowed, "{what}");
        client.enabled = false;
        assert!(!client.allows_usb(), "{what}, switched off");
    }
}

#[test]
fn only_a_json_true_is_a_yes_and_null_is_no_answer() {
    assert_eq!(client_with(0, json!({})).usb_answer(), None);
    assert_eq!(
        client_with(0, json!({"allow_usb": null})).usb_answer(),
        None
    );
    assert_eq!(
        client_with(0, json!({"allow_usb": true})).usb_answer(),
        Some(true)
    );
    for value in [
        json!("true"),
        json!(1),
        json!("1"),
        json!(false),
        json!([true]),
    ] {
        let client = client_with(u32::MAX, json!({"allow_usb": value}));
        assert_eq!(client.usb_answer(), Some(false), "{value}");
        assert!(!client.allows_usb(), "{value}");
    }
}

/// The paired state of a PC with four pairings from before USB followed Keyboard and Mouse.
fn before(dir: &Path) -> std::path::PathBuf {
    let path = dir.join("state.json");
    let device = |index: usize, uuid: &str, extra: Value| {
        let mut device = json!({"name": uuid, "uuid": uuid, "cert": crate::test_cert(index),
            "perm": FIRST_DEVICE_PERMISSION});
        device
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        device
    };
    write_json(
        &path,
        &json!({"root":{"named_devices":[
            device(0, "never-asked", json!({})),
            device(1, "yes", json!({"allow_usb": true})),
            device(2, "odd", json!({"allow_usb": "true"})),
        ]}}),
    )
    .unwrap();
    path
}

#[test]
fn a_pc_that_used_usb_keeps_who_had_it_and_who_had_not() {
    let dir = tempfile::tempdir().unwrap();
    let path = before(dir.path());
    let mut state = PairedState::load(&path).unwrap();
    assert!(state.keep_usb_answers(true));
    state.save(&path).unwrap();
    let mut state = PairedState::load(&path).unwrap();
    let answers =
        |state: &PairedState| -> Vec<_> { state.clients.iter().map(Client::usb_answer).collect() };
    assert_eq!(answers(&state), [Some(false), Some(true), Some(false)]);
    // Once: a device paired since then follows Keyboard and Mouse.
    let mut later = client_with(FIRST_DEVICE_PERMISSION, json!({}));
    later.cert = crate::test_cert(3);
    state.add(&path, later).unwrap();
    assert!(!state.keep_usb_answers(true));
    assert_eq!(answers(&state)[3], None);
    assert!(state.clients[3].allows_usb());
}

#[test]
fn a_pc_that_never_used_usb_lets_its_own_devices_follow_keyboard_and_mouse() {
    let dir = tempfile::tempdir().unwrap();
    let path = before(dir.path());
    let mut state = PairedState::load(&path).unwrap();
    assert!(state.keep_usb_answers(false));
    assert_eq!(state.clients[0].usb_answer(), None);
    assert!(state.clients[0].allows_usb());
    state.save(&path).unwrap();
    // Setting USB up later is not "was on before the update".
    let mut state = PairedState::load(&path).unwrap();
    assert!(!state.keep_usb_answers(true));
    assert!(state.clients[0].allows_usb());
}
