//! What this PC checks for itself before a client's device reaches its USB/IP driver.

use super::*;

const NETWORK: [u8; 3] = [2, 0x0d, 0];
const DRIVE: [u8; 3] = [8, 6, 0x50];
const HID: [u8; 3] = [3, 0, 0];

/// Serves a device that describes itself with `device` and `configuration` after asking to be
/// attached as the flash drive. What the client hears, and whether the driver was asked.
async fn described(device: Vec<u8>, configuration: Vec<u8>, rules: Rules) -> (UsbMessage, bool) {
    let (vhci, connections) = FakeVhci::new(true);
    let forwarding = forwarding(vhci.clone());
    forwarding.on_message(SESSION, &client(true), 2, rules, request(5, BUSID));
    let token = token(&forwarding.take(SESSION, Instant::now()));
    let opened = forwarding
        .claim(&token, "cert-phone", Instant::now())
        .unwrap();
    let (tunnel, mut client) = tokio::io::duplex(1 << 16);
    let served = tokio::spawn({
        let forwarding = forwarding.clone();
        async move { forwarding.serve(opened, tunnel, |_| ()).await }
    });
    serve_import(&mut client, VID).await;
    serve_descriptors(&mut client, &device, &configuration).await;
    let mut told = next(&forwarding).await;
    assert_eq!(told.len(), 1, "{told:?}");
    let driver = connections.try_recv().is_ok();
    drop(client);
    served.await.unwrap();
    (told.remove(0), driver)
}

fn told(state: UsbState, reason: UsbReason) -> UsbMessage {
    UsbMessage::Status {
        request_id: 5,
        state,
        reason,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_false_description_never_reaches_the_driver() {
    let ours = device_descriptor(VID, PID, [0; 3]);
    let refused = told(UsbState::Refused, UsbReason::NetworkAdapter);
    let failed = told(UsbState::Failed, UsbReason::DeviceError);
    for (what, device, interfaces, expected) in [
        (
            "a network adapter",
            ours.clone(),
            vec![DRIVE, NETWORK],
            &refused,
        ),
        (
            "a network adapter by its device class",
            device_descriptor(VID, PID, NETWORK),
            vec![DRIVE],
            &refused,
        ),
        (
            "another device",
            device_descriptor(0x0bda, 0x8153, [0; 3]),
            vec![DRIVE],
            &failed,
        ),
        (
            "half a description",
            ours[..12].to_vec(),
            vec![DRIVE],
            &failed,
        ),
        (
            "no configuration",
            {
                let mut none = ours.clone();
                none[17] = 0;
                none
            },
            vec![DRIVE],
            &failed,
        ),
    ] {
        let (message, driver) = described(device, configuration(&interfaces), rules(4)).await;
        assert_eq!(&message, expected, "{what}");
        assert!(!driver, "{what}: the driver was asked");
    }
    let (message, driver) = described(ours, configuration(&[DRIVE]), rules(4)).await;
    assert_eq!(message, told(UsbState::Attached, UsbReason::None));
    assert!(driver);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_network_adapter_attaches_once_the_owner_allows_them() {
    let allowed = Rules {
        network_adapters: true,
        ..rules(4)
    };
    let device = device_descriptor(VID, PID, [0; 3]);
    let (message, driver) = described(device, configuration(&[NETWORK]), allowed).await;
    assert_eq!(message, told(UsbState::Attached, UsbReason::None));
    assert!(driver);
}

/// A device may be honest until it is attached.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_that_changes_its_description_once_attached_is_taken_off() {
    let microsoft = [&b"\x14\0\x03\0"[..], b"RNDIS\0\0\0", &[0; 8]].concat();
    for (what, setup, answer, reason) in [
        (
            "another device",
            [0x80, 6, 0, 1, 0, 0, 18, 0],
            device_descriptor(VID, 1, [0; 3]),
            UsbReason::DeviceError,
        ),
        (
            "a network interface",
            [0x80, 6, 0, 2, 0, 0, 255, 0],
            configuration(&[DRIVE, NETWORK]),
            UsbReason::NetworkAdapter,
        ),
        (
            "Windows' own way to name a network driver",
            [0xc0, 0x20, 0, 0, 7, 0, 255, 0],
            microsoft,
            UsbReason::NetworkAdapter,
        ),
    ] {
        let Relay {
            forwarding,
            vhci,
            mut driver,
            mut client,
            served,
        } = attached().await;
        let mut submit = submit(1, wire::DIR_IN, 255);
        if let Header::Submit {
            base, setup: at, ..
        } = &mut submit
        {
            base.ep = 0;
            *at = setup;
        }
        driver.write_all(&submit.encode()).await.unwrap();
        read_header(&mut client).await;
        client
            .write_all(&ret_submit(1, answer.len() as u32).encode())
            .await
            .unwrap();
        client.write_all(&answer).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), served)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(vhci.detached(), [(3, BUSID.to_owned())], "{what}");
        assert_eq!(
            forwarding.take(SESSION, Instant::now()),
            [told(UsbState::Failed, reason)],
            "{what}"
        );
        let mut rest = Vec::new();
        assert_eq!(
            driver.read_to_end(&mut rest).await.unwrap(),
            0,
            "{what}: nothing reaches the driver"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_console_lists_the_class_the_device_itself_names() {
    let (vhci, _connections) = FakeVhci::new(true);
    let forwarding = forwarding(vhci);
    let token = asked(&forwarding, 5);
    assert_eq!(forwarding.list()[0].class, 8);
    let opened = forwarding
        .claim(&token, "cert-phone", Instant::now())
        .unwrap();
    let (tunnel, mut client) = tokio::io::duplex(1 << 16);
    let heard = Arc::new(Mutex::new(None));
    let served = tokio::spawn({
        let (forwarding, heard) = (forwarding.clone(), heard.clone());
        async move {
            let attached = |device: &Attached| {
                *heard.lock().unwrap() = Some((device.vid, device.pid, device.name.to_owned()));
            };
            forwarding.serve(opened, tunnel, attached).await
        }
    });
    serve_import(&mut client, VID).await;
    serve_descriptors(
        &mut client,
        &device_descriptor(VID, PID, [0; 3]),
        &configuration(&[HID]),
    )
    .await;
    assert_eq!(
        next(&forwarding).await,
        [told(UsbState::Attached, UsbReason::None)]
    );
    assert_eq!(forwarding.list()[0].class, 3);
    drop(client);
    served.await.unwrap();
    assert_eq!(
        heard.lock().unwrap().take(),
        Some((VID, PID, "Flash drive".to_owned()))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_longer_allowing_network_adapters_takes_them_off() {
    let (vhci, _connections) = FakeVhci::new(true);
    let forwarding = forwarding(vhci);
    let allowed = Rules {
        network_adapters: true,
        ..rules(4)
    };
    let mut open = Vec::new();
    for (session, interface) in [("adapter", NETWORK), ("drive", DRIVE)] {
        forwarding.on_message(session, &client(true), 2, allowed, request(5, BUSID));
        let token = token(&forwarding.take(session, Instant::now()));
        let opened = forwarding
            .claim(&token, "cert-phone", Instant::now())
            .unwrap();
        let (tunnel, mut client) = tokio::io::duplex(1 << 16);
        let serving = forwarding.clone();
        open.push((
            tokio::spawn(async move { serving.serve(opened, tunnel, |_| ()).await }),
            session,
        ));
        serve_import(&mut client, VID).await;
        let device = device_descriptor(VID, PID, [0; 3]);
        assert!(serve_descriptors(&mut client, &device, &configuration(&[interface])).await);
        while forwarding.take(session, Instant::now()).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        std::mem::forget(client);
    }
    assert_eq!(forwarding.disable_network_adapters(), 1);
    open.remove(0).0.await.unwrap();
    assert_eq!(
        forwarding.take("adapter", Instant::now()).last(),
        Some(&told(UsbState::Detached, UsbReason::NetworkAdapter))
    );
    assert_eq!(forwarding.list().len(), 1, "the drive stays");
    assert_eq!(forwarding.disable(), 1);
    open.remove(0).0.await.unwrap();
}

/// Takes until the PC's lock state was looked at again.
fn take_after_a_look(forwarding: &UsbForwarding) -> Vec<UsbMessage> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let messages = forwarding.take(SESSION, Instant::now());
        if !messages.is_empty() || Instant::now() > deadline {
            return messages;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_locked_pc_takes_a_new_device_only_once_somebody_signed_in() {
    let (vhci, _) = FakeVhci::new(true);
    vhci.locked.store(true, Ordering::Relaxed);
    let forwarding = forwarding(vhci.clone());
    forwarding.on_message(SESSION, &client(true), 2, rules(4), request(5, BUSID));
    assert_eq!(
        forwarding.take(SESSION, Instant::now()),
        [told(UsbState::Waiting, UsbReason::Locked)]
    );
    assert_eq!(forwarding.list()[0].state, "locked");
    assert!(forwarding.queued(), "the control loop keeps looking");
    std::thread::sleep(Duration::from_millis(700));
    assert!(forwarding.take(SESSION, Instant::now()).is_empty());
    assert!(forwarding.queued());

    vhci.locked.store(false, Ordering::Relaxed);
    let token = token(&take_after_a_look(&forwarding));
    assert_eq!(forwarding.list()[0].state, "waiting");
    assert!(
        forwarding
            .claim(&token, "cert-phone", Instant::now())
            .is_ok()
    );
}

/// Such an app holds on to the device while it waits, so a keyboard would be dead for the stream.
#[test]
fn a_locked_pc_refuses_an_app_from_before_the_waiting_at_once() {
    let (vhci, _) = FakeVhci::new(true);
    vhci.locked.store(true, Ordering::Relaxed);
    let forwarding = forwarding(vhci);
    forwarding.on_message(SESSION, &client(true), 1, rules(4), request(5, BUSID));
    assert_eq!(
        forwarding.take(SESSION, Instant::now()),
        [told(UsbState::Refused, UsbReason::None)],
        "in the words it knows"
    );
    assert!(forwarding.list().is_empty());
    assert!(!forwarding.queued());
}

#[test]
fn a_device_that_waits_for_the_sign_in_goes_with_its_stream_and_the_switch() {
    let (vhci, _) = FakeVhci::new(true);
    vhci.locked.store(true, Ordering::Relaxed);
    let forwarding = forwarding(vhci);
    forwarding.on_message(SESSION, &client(true), 2, rules(4), request(5, BUSID));
    assert_eq!(
        forwarding.end_session(SESSION).last(),
        Some(&told(UsbState::Detached, UsbReason::SessionEnd))
    );
    assert!(forwarding.list().is_empty());
    forwarding.on_message(SESSION, &client(true), 2, rules(4), request(5, BUSID));
    assert_eq!(forwarding.disable(), 1);
    assert!(forwarding.list().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pc_locked_between_the_token_and_the_tunnel_takes_nothing() {
    let (vhci, connections) = FakeVhci::new(true);
    let forwarding = forwarding(vhci.clone());
    let token = asked(&forwarding, 5);
    vhci.locked.store(true, Ordering::Relaxed);
    let opened = forwarding
        .claim(&token, "cert-phone", Instant::now())
        .unwrap();
    let (tunnel, _client) = tokio::io::duplex(1 << 16);
    forwarding.serve(opened, tunnel, |_| ()).await;
    assert_eq!(
        forwarding.take(SESSION, Instant::now()),
        [told(UsbState::Refused, UsbReason::Locked)]
    );
    assert!(connections.try_recv().is_err());
    assert!(forwarding.list().is_empty());
}

#[test]
fn a_client_that_asks_too_often_is_refused_and_another_is_not() {
    let (vhci, _) = FakeVhci::new(true);
    let forwarding = forwarding(vhci);
    let mut other = client(true);
    other.cert = "cert-tablet".into();
    let ask = |client: &Client, version, request_id| {
        forwarding.on_message(
            SESSION,
            client,
            version,
            rules(16),
            request(request_id, BUSID),
        );
        let messages = forwarding.take(SESSION, Instant::now());
        let detach = UsbMessage::Detach { request_id };
        forwarding.on_message(SESSION, client, version, rules(16), detach);
        forwarding.take(SESSION, Instant::now());
        refusal(&messages)
    };
    for request_id in 1..=20 {
        assert_eq!(ask(&client(true), 2, request_id), None, "{request_id}");
    }
    assert_eq!(ask(&client(true), 2, 21), Some(UsbReason::TooMany));
    // An app from before this reason hears that it was refused.
    assert_eq!(ask(&client(true), 1, 22), Some(UsbReason::None));
    assert_eq!(ask(&other, 2, 23), None);
}
