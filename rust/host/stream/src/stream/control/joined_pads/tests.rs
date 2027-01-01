use super::*;

/// A device's first two controllers, as packets of its connection arrive.
#[derive(Default)]
struct Pc {
    pads: JoinedPads,
    at: Option<Instant>,
    plugged: u16,
}

impl Pc {
    fn arrival(&mut self, id: u8) {
        self.take(Input::Arrival {
            id,
            kind: 2,
            capabilities: 0,
            buttons: 0,
        });
        self.plugged |= 1 << id;
    }

    /// A controller packet, and who is still plugged in after it.
    fn state(&mut self, id: u16, active: u16) -> u16 {
        let event = self.take(Input::Controller {
            id,
            active,
            buttons: 0,
            left_trigger: 0,
            right_trigger: 0,
            sticks: [0; 4],
        });
        let Input::Controller { active, .. } = event else {
            unreachable!()
        };
        self.plugged = self.plugged & active | active & (1 << id);
        self.plugged
    }

    fn take(&mut self, mut event: Input) -> Input {
        let now = *self.at.get_or_insert_with(Instant::now);
        self.pads.observe(&mut event, now);
        event
    }

    fn wait(&mut self, time: Duration) {
        self.at = Some(self.at.unwrap() + time);
    }
}

#[test]
fn a_packet_from_before_a_controller_joined_does_not_unplug_it() {
    let mut pc = Pc::default();
    pc.arrival(0);
    assert_eq!(pc.state(0, 0b01), 0b01);
    pc.arrival(1);
    // Overtaken by the arrival, or repeated after a loss.
    assert_eq!(pc.state(0, 0b01), 0b11);
    assert_eq!(pc.state(1, 0b11), 0b11);
    assert_eq!(pc.state(0, 0b01), 0b11);
    assert_eq!(pc.state(0, 0b11), 0b11);
}

#[test]
fn a_client_without_arrivals_keeps_its_second_controller_too() {
    let mut pc = Pc::default();
    pc.state(0, 0b01);
    assert_eq!(pc.state(1, 0b11), 0b11);
    assert_eq!(pc.state(0, 0b01), 0b11);
}

#[test]
fn a_controller_that_left_goes_at_once_by_any_packet_that_can_know() {
    // By its own packet, while the other one says nothing.
    let mut pc = Pc::default();
    pc.arrival(0);
    pc.state(0, 0b01);
    pc.arrival(1);
    pc.state(1, 0b11);
    assert_eq!(pc.state(1, 0b01), 0b01);
    assert_eq!(pc.state(0, 0b01), 0b01);

    // By the other's next one, when its own is lost.
    pc.arrival(1);
    assert_eq!(pc.state(0, 0b11), 0b11);
    assert_eq!(pc.state(0, 0b01), 0b01);

    // Also if the other named it before its arrival came.
    let mut pc = Pc::default();
    pc.state(0, 0b11);
    pc.arrival(1);
    assert_eq!(pc.state(0, 0b01), 0b01);

    // And all of them together.
    pc.arrival(1);
    pc.state(1, 0b11);
    assert_eq!(pc.state(0, 0b00), 0b10);
    assert_eq!(pc.state(1, 0b00), 0b00);
}

#[test]
fn a_controller_plugged_in_again_survives_what_was_sent_before() {
    let mut pc = Pc::default();
    pc.arrival(0);
    pc.arrival(1);
    pc.state(0, 0b11);
    assert_eq!(pc.state(1, 0b01), 0b01);
    pc.arrival(1);
    // The first controller's channel was behind: with both, without, with both.
    for active in [0b11, 0b01, 0b11] {
        assert_eq!(pc.state(0, active), 0b11);
    }
    assert_eq!(pc.state(0, 0b01), 0b01);

    // Or it is behind by more, and names the earlier one after that left.
    let mut pc = Pc::default();
    pc.arrival(0);
    pc.state(0, 0b01);
    pc.arrival(1);
    pc.state(1, 0b01);
    pc.state(0, 0b11);
    pc.arrival(1);
    assert_eq!(pc.state(0, 0b01), 0b11);
}

#[test]
fn a_client_that_never_says_goodbye_loses_its_controller_after_a_moment() {
    let mut pc = Pc::default();
    pc.arrival(0);
    pc.state(0, 0b01);
    pc.arrival(1);
    assert_eq!(pc.state(0, 0b01), 0b11);
    pc.wait(LEFT_OUT / 2);
    assert_eq!(pc.state(0, 0b01), 0b11);
    pc.wait(LEFT_OUT / 2);
    assert_eq!(pc.state(0, 0b01), 0b01);

    // Not one that still speaks.
    pc.arrival(1);
    for _ in 0..8 {
        assert_eq!(pc.state(0, 0b01), 0b11);
        pc.wait(LEFT_OUT / 2);
        assert_eq!(pc.state(1, 0b11), 0b11);
    }
}

/// Both controllers left while the network was away, and nothing follows. A Nightjar from before
/// says only the last goodbye then, a newer one says each, and Moonlight's come late but all.
#[test]
fn both_controllers_unplugged_in_a_network_break_leave_none_behind() {
    let old_nightjar = [(0, 0b00)];
    let nightjar = [(0, 0b00), (1, 0b00)];
    let moonlight = [(1, 0b01), (0, 0b00)];
    for goodbyes in [&old_nightjar[..], &nightjar, &moonlight] {
        for named_since in [false, true] {
            let mut pc = Pc::default();
            pc.arrival(0);
            pc.arrival(1);
            pc.state(0, 0b11);
            // The second one leaves and joins again; the first one's packets never miss it.
            assert_eq!(pc.state(1, 0b01), 0b01);
            pc.arrival(1);
            assert_eq!(pc.state(1, 0b11), 0b11);
            if named_since {
                assert_eq!(pc.state(0, 0b11), 0b11);
            }
            pc.wait(LATEST);
            for (id, active) in goodbyes {
                pc.state(*id, *active);
            }
            assert_eq!(pc.plugged, 0, "{goodbyes:?}");
        }
    }
}

/// A late packet from before the second one joined is the last for ten minutes: both are still
/// there, and stay when somebody picks one up.
#[test]
fn a_controller_nobody_touches_stays() {
    for touched in [0, 1] {
        let mut pc = Pc::default();
        pc.arrival(0);
        pc.state(0, 0b01);
        pc.arrival(1);
        pc.state(1, 0b11);
        pc.wait(LATEST - Duration::from_millis(1));
        assert_eq!(pc.state(0, 0b01), 0b11);
        pc.wait(Duration::from_secs(600));
        assert_eq!(pc.state(touched, 0b11), 0b11);
        assert_eq!(pc.state(1 - touched, 0b11), 0b11);
    }
}
