//! Contact tracking, button edges and queue order, without a remote.

use super::*;

fn wake() {}

fn armed(held: bool) -> (Mailbox, u64) {
    let mut mailbox = Mailbox::new();
    let generation = mailbox.open(wake).expect("free slot");
    mailbox.hold_at_arm(
        generation,
        Held {
            button: held,
            finger: false,
        },
    );
    (mailbox, generation)
}

fn drain(mailbox: &mut Mailbox, generation: u64) -> Vec<RemoteEvent> {
    let mut out = Vec::new();
    mailbox.drain(generation, &mut out);
    out
}

fn travel(dx: f32, dy: f32) -> RemoteEvent {
    RemoteEvent::Move {
        dx: dx * COUNTS_PER_UNIT,
        dy: dy * COUNTS_PER_UNIT,
    }
}

fn samples(points: &[(f32, f32)]) -> Vec<RemoteEvent> {
    let (mut mailbox, generation) = armed(false);
    for &(x, y) in points {
        mailbox.motion(generation, x, y);
    }
    drain(&mut mailbox, generation)
}

#[test]
fn first_sample_only_anchors_and_up_moves_up() {
    assert_eq!(samples(&[(0.5, 0.5)]), []);
    assert_eq!(samples(&[(0.5, 0.5), (0.75, 0.75)]), [travel(0.25, -0.25)]);
}

#[test]
fn a_full_swipe_is_the_documented_counts() {
    assert_eq!(
        samples(&[(-1.0, 0.5), (1.0, 0.5)]),
        [RemoteEvent::Move {
            dx: COUNTS_PER_PAD_WIDTH,
            dy: 0.0
        }]
    );
}

#[test]
fn split_landing_anchors_both_axes_before_moving() {
    for first in [(0.75, 0.0), (0.0, 0.5)] {
        assert_eq!(
            samples(&[(0.0, 0.0), first, (0.75, 0.5), (0.5, 0.75)]),
            [travel(-0.25, -0.25)]
        );
    }
    assert_eq!(samples(&[(0.0, 0.5), (0.0, 0.75)]), [travel(0.0, -0.25)]);
}

#[test]
fn split_lift_in_either_order_never_moves() {
    assert_eq!(samples(&[(0.5, 0.5), (0.0, 0.5), (0.0, 0.0)]), []);
    assert_eq!(samples(&[(0.5, 0.5), (0.5, 0.0), (0.0, 0.0)]), []);
}

#[test]
fn crossing_an_axis_keeps_the_travel() {
    assert_eq!(
        samples(&[(0.5, 0.5), (0.0, 0.5), (-0.5, 0.5)]),
        [travel(-1.0, 0.0)]
    );
    assert_eq!(
        samples(&[(0.5, 0.5), (0.5, 0.0), (0.5, -0.5)]),
        [travel(0.0, 1.0)]
    );
    // Staying on the axis is real motion after the one held sample.
    assert_eq!(
        samples(&[(0.5, 0.5), (0.0, 0.5), (0.0, 0.25)]),
        [travel(-0.5, 0.25)]
    );
}

#[test]
fn a_new_touch_after_a_lift_does_not_jump() {
    assert_eq!(
        samples(&[
            (0.5, 0.5),
            (0.75, 0.5),
            (0.0, 0.0),
            (-0.75, -0.5),
            (-0.5, -0.5)
        ]),
        [travel(0.25, 0.0), travel(0.25, 0.0)]
    );
}

#[test]
fn non_finite_samples_are_ignored() {
    assert_eq!(
        samples(&[
            (0.5, 0.5),
            (f32::NAN, 0.5),
            (0.5, f32::INFINITY),
            (0.75, 0.5)
        ]),
        [travel(0.25, 0.0)]
    );
}

#[test]
fn a_finger_down_at_arm_is_silent_until_it_lifts() {
    let (mut mailbox, generation) = armed(false);
    mailbox.hold_at_arm(
        generation,
        Held {
            button: false,
            finger: true,
        },
    );
    for (x, y) in [
        (0.25, 0.5),
        (0.75, 0.5),
        (0.0, 0.5),
        (-0.5, 0.5),
        (0.0, 0.0),
    ] {
        assert!(mailbox.motion(generation, x, y).is_none());
    }
    mailbox.motion(generation, 0.25, 0.5);
    mailbox.motion(generation, 0.5, 0.5);
    assert_eq!(drain(&mut mailbox, generation), [travel(0.25, 0.0)]);
}

#[test]
fn a_button_held_at_arm_is_silent_until_pressed_again() {
    let (mut mailbox, generation) = armed(true);
    mailbox.button(generation, true);
    mailbox.button(generation, false);
    assert_eq!(drain(&mut mailbox, generation), []);
    mailbox.button(generation, true);
    mailbox.button(generation, true);
    mailbox.button(generation, false);
    assert_eq!(
        drain(&mut mailbox, generation),
        [
            RemoteEvent::Button { down: true },
            RemoteEvent::Button { down: false }
        ]
    );
}

#[test]
fn press_move_release_keep_their_order() {
    let (mut mailbox, generation) = armed(false);
    mailbox.motion(generation, 0.25, 0.5);
    mailbox.button(generation, true);
    mailbox.motion(generation, 0.5, 0.5);
    mailbox.button(generation, false);
    assert_eq!(
        drain(&mut mailbox, generation),
        [
            RemoteEvent::Button { down: true },
            travel(0.25, 0.0),
            RemoteEvent::Button { down: false },
        ]
    );
}

#[test]
fn wake_is_returned_only_when_the_queue_was_empty() {
    let (mut mailbox, generation) = armed(false);
    assert!(
        mailbox.motion(generation, 0.25, 0.5).is_none(),
        "anchor queues nothing"
    );
    assert!(mailbox.button(generation, true).is_some());
    assert!(mailbox.button(generation, false).is_none());
    drain(&mut mailbox, generation);
    assert!(mailbox.motion(generation, 0.5, 0.5).is_some());
}

#[test]
fn overflow_merges_motion_and_keeps_edges() {
    let (mut mailbox, generation) = armed(false);
    mailbox.motion(generation, -1.0, 0.5);
    for step in 1..=200u16 {
        mailbox.motion(generation, -1.0 + f32::from(step) / 128.0, 0.5);
        if step == 100 {
            mailbox.button(generation, true);
        }
    }
    mailbox.button(generation, false);
    let events = drain(&mut mailbox, generation);
    assert!(events.len() <= QUEUE_CAPACITY + 4, "{}", events.len());
    let total: f32 = events
        .iter()
        .filter_map(|e| match e {
            RemoteEvent::Move { dx, .. } => Some(*dx),
            _ => None,
        })
        .sum();
    assert_eq!(total, 200.0 / 128.0 * COUNTS_PER_UNIT);
    let edges: Vec<_> = events
        .iter()
        .filter(|e| matches!(e, RemoteEvent::Button { .. }))
        .collect();
    assert_eq!(
        edges,
        [
            &RemoteEvent::Button { down: true },
            &RemoteEvent::Button { down: false }
        ]
    );
    assert_eq!(events.last(), Some(&RemoteEvent::Button { down: false }));
}

#[test]
fn only_one_capture_and_old_callbacks_do_nothing() {
    let (mut mailbox, first) = armed(false);
    assert!(mailbox.open(wake).is_none());
    mailbox.button(first, true);
    mailbox.close(first);
    let second = mailbox.open(wake).expect("free again");
    assert_ne!(first, second);
    assert!(mailbox.button(first, false).is_none());
    assert!(mailbox.motion(first, 0.5, 0.5).is_none());
    assert!(mailbox.lost(first).is_none());
    mailbox.close(first);
    assert!(
        mailbox.live(second).is_some(),
        "a stale close leaves the new capture"
    );
    assert_eq!(drain(&mut mailbox, second), []);
}

#[test]
fn disconnect_discards_pending_press_and_reports_loss_once() {
    let (mut mailbox, generation) = armed(false);
    mailbox.button(generation, true);
    mailbox.lost(generation);
    mailbox.lost(generation);
    mailbox.button(generation, false);
    mailbox.motion(generation, 0.5, 0.5);
    mailbox.motion(generation, 0.75, 0.5);
    assert_eq!(drain(&mut mailbox, generation), [RemoteEvent::Lost]);
}

#[test]
fn a_fake_capture_yields_its_events_once() {
    let mut capture = RemoteCapture::fake([RemoteEvent::Lost]);
    let mut out = Vec::new();
    capture.poll(&mut out);
    capture.poll(&mut out);
    assert_eq!(out, [RemoteEvent::Lost]);
}

#[cfg(not(target_os = "tvos"))]
#[test]
fn other_systems_offer_no_remote() {
    assert!(!available());
    assert!(RemoteCapture::arm(wake).is_none());
    assert!(RemoteCapture::arm(wake).is_none());
}
