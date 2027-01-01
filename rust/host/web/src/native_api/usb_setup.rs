//! `/usb/setup`: whether this PC takes USB devices from the calling device, and the one press
//! after which it does (`docs/native-api.md`, "USB forwarding"). Starting takes no parameters: there
//! is one installation, the driver Rubylight ships.
use super::{Failure, Reply, caller, guest, json, read_body};
use crate::web::turn_usb_on;
use axum::{
    Extension,
    extract::{Request, State},
    http::StatusCode,
};
use butterpollo_session::state::Client;
use butterpollo_stream::{
    state::Shared,
    tls::Connection,
    usb_setup::{self, Refusal},
};
use rubylight_native_api::{
    error::ErrorCode,
    usb::{USB_VERSION, UsbHost, UsbHostState, UsbSetup},
};

/// USB in the capabilities of `client`.
pub(super) fn offered(h: &Shared, client: &Client) -> Option<UsbHost> {
    usb_setup::supported().then(|| UsbHost {
        version: USB_VERSION,
        state: usb_setup::state_for(h, client, guest(h, client)),
    })
}

fn answer(h: &Shared, client: &Client) -> UsbSetup {
    let state = usb_setup::state_for(h, client, guest(h, client));
    UsbSetup {
        state,
        error: h
            .usb_setup
            .error()
            .filter(|_| state != UsbHostState::NotAllowed),
    }
}

/// `GET /usb/setup`.
pub(super) async fn read(State(h): State<Shared>, Extension(c): Extension<Connection>) -> Reply {
    let client = caller(&h, &c)?;
    blocking(move || Ok(json(StatusCode::OK, &answer(&h, &client)))).await
}

/// `POST /usb/setup`.
pub(super) async fn start(
    State(h): State<Shared>,
    Extension(c): Extension<Connection>,
    request: Request,
) -> Reply {
    let client = caller(&h, &c)?;
    let logged = client.name.clone();
    let body = read_body(request).await;
    blocking(move || {
        allowed(&h, &client)?;
        no_parameters(&body?)?;
        usb_setup::start(&h, true, turn_usb_on).map_err(refused)?;
        tracing::info!(client = %client.name, "USB setup started by a paired device");
        let answer = answer(&h, &client);
        let status = match answer.state {
            UsbHostState::SettingUp => StatusCode::ACCEPTED,
            _ => StatusCode::OK,
        };
        Ok(json(status, &answer))
    })
    .await
    .inspect_err(|failure| {
        tracing::warn!(client = %logged, ?failure, "USB setup refused");
    })
}

async fn blocking(work: impl FnOnce() -> Reply + Send + 'static) -> Reply {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Failure::internal("ask about USB devices", error))?
}

/// Only the owner's own devices change this PC, and only ones that may use USB on it.
fn allowed(h: &Shared, client: &Client) -> Result<(), Failure> {
    if !usb_setup::supported() {
        return Err(Failure::new(
            ErrorCode::NotFound,
            "This PC takes no USB devices from other devices.",
        ));
    }
    if guest(h, client) {
        return Err(Failure::new(
            ErrorCode::UsbDisabled,
            "Only the owner's own devices can set up USB devices on this PC.",
        ));
    }
    if !client.allows_usb() {
        return Err(Failure::new(
            ErrorCode::UsbDisabled,
            "This device may not use USB devices on this PC. Allow it in the Rubylight console, under Devices.",
        ));
    }
    Ok(())
}

fn no_parameters(body: &[u8]) -> Result<(), Failure> {
    let empty = body.iter().all(u8::is_ascii_whitespace)
        || serde_json::from_slice::<serde_json::Map<_, serde_json::Value>>(body)
            .is_ok_and(|object| object.is_empty());
    if empty {
        return Ok(());
    }
    Err(Failure::new(
        ErrorCode::InvalidRequest,
        "Setting up USB devices takes no parameters.",
    ))
}

fn refused(refusal: Refusal) -> Failure {
    match refusal {
        Refusal::Off => Failure::new(
            ErrorCode::UsbDisabled,
            "USB devices are turned off on this PC. Turn them on in the Rubylight console, under Devices.",
        )
        .for_setting("usb_forwarding"),
        Refusal::Administrator => Failure::new(
            ErrorCode::TemporarilyUnavailable,
            "This PC's administrator has to install the USB driver first. The Rubylight console shows how, under Devices.",
        ),
        Refusal::Busy(busy) => Failure::new(ErrorCode::HostInUse, busy.message()),
        Refusal::TooOften => Failure::new(
            ErrorCode::TemporarilyUnavailable,
            "USB devices were set up several times just now. Try again in ten minutes, or in the Rubylight console.",
        ),
        Refusal::Failed(error) => Failure::internal("set up USB devices", error),
    }
}
