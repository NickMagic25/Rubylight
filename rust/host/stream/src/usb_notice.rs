//! Tells whoever sits at the PC when a device brings a USB model for the first time.

use crate::{state::Shared, usb_forward::Attached};
use butterpollo_session::state::{Client, USB_MODELS_KEY, device_uuid};
use serde_json::Value;

/// Models remembered per device, the newest last.
const KEPT: usize = 64;

/// Notes `model` in `known`, the value stored with the device; whether it is new there.
fn is_new(known: &mut Value, model: &str) -> bool {
    if !known.is_array() {
        *known = Value::Array(Vec::new());
    }
    let models = known.as_array_mut().expect("made an array above");
    if models.iter().any(|known| known == model) {
        return false;
    }
    models.push(model.into());
    let over = models.len().saturating_sub(KEPT);
    models.drain(..over);
    true
}

/// `device` of `client` is on this PC now. Returns at once: saving and the notification may wait
/// for the disk and the desktop.
pub fn attached(h: &Shared, client: &Client, device: &Attached<'_>) {
    let h = h.clone();
    let (owner, uuid) = (client.name.clone(), device_uuid(&client.uuid).to_owned());
    let model = format!("{:04x}:{:04x}", device.vid, device.pid);
    let name: String = device.name.chars().filter(|c| !c.is_control()).collect();
    tokio::task::spawn_blocking(move || {
        if !remember(&h, &uuid, &model) {
            return;
        }
        tracing::info!(client = %owner, device = %name, %model, "first USB device of this model from this client");
        butterpollo_win_io::tray::notify(
            "New USB device",
            &format!(
                "{name} ({model}) from {owner} is on this PC now. You can take it off in the console under Devices."
            ),
        );
    });
}

/// Whether `model` is new from the paired device `uuid`; it is stored then.
fn remember(h: &Shared, uuid: &str, model: &str) -> bool {
    let snapshot = {
        let mut paired = h.paired.write().unwrap();
        let Some(client) = paired.clients.iter_mut().find(|c| c.uuid == uuid) else {
            return true;
        };
        let known = client.extra.entry(USB_MODELS_KEY.into()).or_default();
        if !is_new(known, model) {
            return false;
        }
        paired.snapshot()
    };
    if let Err(error) = snapshot.save(&h.paired_path) {
        tracing::warn!(%error, "the new USB model could not be remembered");
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::Fixture;

    #[test]
    fn a_model_is_new_once_per_device_and_the_oldest_ones_go() {
        let f = Fixture::new();
        for uuid in ["laptop", "tablet"] {
            let mut client = f.client(u32::MAX);
            client.uuid = uuid.into();
            f.host.paired.write().unwrap().clients.push(client);
        }
        assert!(remember(&f.host, "laptop", "046d:c24f"));
        assert!(!remember(&f.host, "laptop", "046d:c24f"));
        assert!(remember(&f.host, "tablet", "046d:c24f"));
        // It is still known after a restart.
        let saved = std::fs::read_to_string(&f.host.paired_path).unwrap();
        assert!(saved.contains("046d:c24f"), "{saved}");

        let mut known = Value::Null;
        for model in 0..=KEPT {
            assert!(is_new(&mut known, &model.to_string()));
        }
        assert_eq!(known.as_array().unwrap().len(), KEPT);
        assert!(!is_new(&mut known, "1"));
        assert!(is_new(&mut known, "0"), "the oldest was forgotten");
    }
}
