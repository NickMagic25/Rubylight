//! USB devices in the console: what is on this PC now, Set up, and taking a device off.
use super::config::save_setting;
use anyhow::{Result, anyhow, bail};
use butterpollo_stream::{
    state::Shared,
    usb_setup::{self, Refusal, UsbHostState},
};
use serde_json::{Value, json};

/// `GET /api/usb`. `state` is what paired devices are told, null where a PC never takes any.
/// `restart_may_help`: it is ready, and restarting it is the first thing to try if a device does not
/// appear.
pub(super) fn list(h: &Shared) -> Value {
    let state = usb_setup::supported().then(|| usb_setup::state(h));
    json!({
        "status": true,
        "state": state,
        "restart_may_help": state == Some(UsbHostState::Ready) && h.usb.restart_may_help(),
        "error": h.usb_setup.error(),
        "devices": h.usb.list(),
    })
}

/// `POST /api/usb/setup`: starts Set up and answers as [`list`].
pub(super) fn set_up(h: &Shared) -> Result<Value> {
    if !usb_setup::supported() {
        bail!("This PC takes no USB devices from other devices.");
    }
    usb_setup::start(h, false, turn_usb_on).map_err(|refusal| match refusal {
        Refusal::Busy(busy) => anyhow!(
            "Installing the USB driver restarts USB hubs, so it needs an idle PC. {}",
            busy.message()
        ),
        Refusal::Administrator => {
            anyhow!("Install your system's USB/IP support as its administrator first.")
        }
        Refusal::Failed(error) => error,
        // Only for paired devices.
        Refusal::Off | Refusal::TooOften => anyhow!("Try again."),
    })?;
    Ok(list(h))
}

/// Saves `usb_forwarding` as Settings does, for Set up in the console and from a paired device.
pub(crate) fn turn_usb_on(h: &Shared) -> Result<()> {
    save_setting(h, "usb_forwarding", |_| Ok("enabled".into()))
}

/// `POST /api/usb/detach`.
pub(super) fn detach(h: &Shared, data: &Value) -> Result<Value> {
    let Some(id) = data.get("id").and_then(Value::as_u64) else {
        bail!("id is missing");
    };
    // A device the driver kept is detached again here; its error is the answer.
    if !h.usb.detach(id)? {
        bail!("no forwarded USB device {id}");
    }
    Ok(json!({"status":true}))
}
