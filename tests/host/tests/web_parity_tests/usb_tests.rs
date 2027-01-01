//! Console USB forwarding API parity test extracted from `web_parity_tests`.
use super::{Fixture, Instant, StatusCode, Value, json, request, value};

#[tokio::test]
async fn the_console_lists_forwarded_usb_devices_and_detaches_them() {
    use rubylight_protocol::usb::{UsbMessage, UsbReason, UsbState};
    let f = Fixture::new();
    f.host
        .usb
        .set_vhci(butterpollo_stream::usb_forward::test_support::installed());
    let client = butterpollo_stream::usb_forward::test_support::client(true);
    f.host.usb.on_message(
        "usb-session",
        &client,
        2,
        butterpollo_stream::usb_forward::test_support::rules(4),
        UsbMessage::AttachRequest {
            request_id: 3,
            vid: 0x045e,
            pid: 0x028e,
            class: 0xff,
            speed: 2,
            busid: "2-1".into(),
            name: "Gamepad".into(),
        },
    );
    drop(f.host.usb.take("usb-session", Instant::now()));
    let listed = value(
        request(&f, "GET", "/api/usb", Value::Null).await,
        StatusCode::OK,
    )
    .await;
    let device = &listed["devices"][0];
    assert_eq!(
        (
            &device["client"],
            &device["name"],
            &device["vid"],
            &device["busid"]
        ),
        (
            &json!("phone"),
            &json!("Gamepad"),
            &json!(0x045e),
            &json!("2-1")
        )
    );
    assert_eq!(device["state"], "waiting");
    let id = device["id"].clone();
    value(
        request(&f, "POST", "/api/usb/detach", json!({"id": 999})).await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    value(
        request(&f, "POST", "/api/usb/detach", json!({"id": id})).await,
        StatusCode::OK,
    )
    .await;
    assert!(matches!(
        f.host.usb.take("usb-session", Instant::now())[..],
        [
            UsbMessage::Detach { request_id: 3 },
            UsbMessage::Status {
                request_id: 3,
                state: UsbState::Detached,
                reason: UsbReason::None
            }
        ]
    ));
    let listed = value(
        request(&f, "GET", "/api/usb", Value::Null).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(listed["devices"], json!([]));
}

#[tokio::test]
async fn the_console_names_the_restart_only_while_the_pc_is_ready() {
    use butterpollo_stream::usb_forward::test_support::FakeVhci;
    use std::sync::atomic::Ordering;
    let f = Fixture::new();
    let (pc, _) = FakeVhci::new(true);
    pc.restart_may_help.store(true, Ordering::Relaxed);
    f.host.usb.set_vhci(pc);
    let list = async || {
        let listed = request(&f, "GET", "/api/usb", Value::Null).await;
        let listed = value(listed, StatusCode::OK).await;
        (listed["state"].clone(), listed["restart_may_help"].clone())
    };
    assert_eq!(list().await, (json!("needs_setup"), json!(false)));
    let started = request(&f, "POST", "/api/usb/setup", Value::Null).await;
    value(started, StatusCode::OK).await;
    assert_eq!(list().await, (json!("ready"), json!(true)));
}

#[tokio::test]
async fn restart_and_quit_wait_for_the_usb_driver() {
    use butterpollo_stream::usb_forward::test_support::{FakeVhci, working_driver};
    use std::sync::atomic::Ordering;
    let f = Fixture::new();
    let (pc, _) = FakeVhci::new(false);
    let (ends, installs) = std::sync::mpsc::channel();
    *pc.installs.lock().unwrap() = Some(installs);
    f.host.usb.set_vhci(pc);
    let started = request(&f, "POST", "/api/usb/setup", Value::Null).await;
    assert_eq!(value(started, StatusCode::OK).await["state"], "setting_up");
    for path in ["/api/restart", "/api/quit"] {
        let refused = request(&f, "POST", path, Value::Null).await;
        let said = value(refused, StatusCode::BAD_REQUEST).await;
        assert_eq!(said["error"], butterpollo_stream::usb_setup::RUNNING);
        assert!(!f.host.stop.load(Ordering::Acquire), "{path}");
    }
    ends.send((working_driver(), Ok(()))).unwrap();
    for _ in 0..500 {
        if !f.host.usb_setup.running() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    value(
        request(&f, "POST", "/api/restart", Value::Null).await,
        StatusCode::OK,
    )
    .await;
    assert!(f.host.stop.load(Ordering::Acquire));
}
