//! Whether a first installation of the USB driver works without a restart of Windows. Its installer
//! asks for one every time (`AlwaysRestart=yes` in usbip-win2's setup.iss), needed or not. What
//! counts here is what Windows says about the driver's devices; anything unknown counts as a restart.

use super::{RegKey, enumerate_devnodes, matches_vhci_devnode, query_service, wide_nul};
use anyhow::{Result, ensure};
use butterpollo_session::usbip_doctor::{DeviceNow, DriverNow, UsbipProbe};
use butterpollo_win_pnp::devnode_status;
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Devices::DeviceAndDriverInstallation::{
            CM_Get_Parent, CR_SUCCESS, DN_NEED_RESTART, DN_STARTED,
        },
        Foundation::ERROR_FILE_NOT_FOUND,
        System::Registry::{HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, RegOpenKeyExW},
    },
    core::{PCWSTR, w},
};

/// How long the devices may take to start once the installer ended.
const STARTS_WITHIN: Duration = Duration::from_secs(15);

/// Whether no version of the driver is on this PC or was since Windows started, also none that Windows
/// removes at its next start: that one leaves its services' keys behind, marked, until then.
pub(super) fn is_first(before: &UsbipProbe) -> bool {
    before.never_installed()
        && !crate::service::usb_restart_may_help()
        && ["usbip2_ude", "usbip2_filter"]
            .into_iter()
            .all(|service| is_missing(&format!("SYSTEM\\CurrentControlSet\\Services\\{service}")))
}

/// Whether the registry key `path` certainly does not exist.
fn is_missing(path: &str) -> bool {
    let path = wide_nul(path);
    let mut key = HKEY::default();
    // SAFETY: a NUL-terminated path and a live output; an opened key is closed once on drop.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(path.as_ptr()),
            None,
            KEY_QUERY_VALUE,
            &mut key,
        )
    };
    if opened.is_ok() {
        drop(RegKey(key));
    }
    opened == ERROR_FILE_NOT_FOUND
}

/// Waits for the driver's devices and answers whether all of it runs.
pub(super) fn works() -> bool {
    let deadline = Instant::now() + STARTS_WITHIN;
    loop {
        let now = look();
        if now.as_ref().is_ok_and(DriverNow::works) {
            return true;
        }
        if Instant::now() >= deadline {
            tracing::info!(
                ?now,
                "the USB driver needs a restart of Windows after its first installation"
            );
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn look() -> Result<DriverNow> {
    let is_hub = |ids: &[String], _: Option<&str>| {
        ids.iter()
            .any(|id| id.to_ascii_uppercase().starts_with("USB\\ROOT_HUB"))
    };
    let mut now = DriverNow {
        filter_running: query_service("usbip2_filter").running,
        ..Default::default()
    };
    let (_controllers, controllers) = enumerate_devnodes(w!("ROOT"), matches_vhci_devnode)?;
    for (device, _) in &controllers {
        now.controllers.push(state(device.DevInst)?);
    }
    let (_hubs, hubs) = enumerate_devnodes(w!("USB"), is_hub)?;
    for (hub, _) in &hubs {
        let mut parent = 0;
        // SAFETY: a live output and the instance of a device in the live set.
        let found = unsafe { CM_Get_Parent(&mut parent, hub.DevInst, 0) };
        ensure!(found == CR_SUCCESS, "a USB hub without a parent: {found:?}");
        let own = controllers
            .iter()
            .any(|(device, _)| device.DevInst == parent);
        let hubs = if own {
            &mut now.own_hubs
        } else {
            &mut now.other_hubs
        };
        hubs.push(state(hub.DevInst)?);
    }
    Ok(now)
}

fn state(device: u32) -> Result<DeviceNow> {
    let (status, problem) = devnode_status(device)
        .map_err(|error| anyhow::anyhow!("a device's state is unknown: {error:?}"))?;
    Ok(DeviceNow {
        started: status.0 & DN_STARTED.0 != 0,
        problem_code: problem.0,
        needs_restart: status.0 & DN_NEED_RESTART.0 != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_key_that_certainly_is_not_there_is_missing() {
        assert!(!is_missing("SYSTEM\\CurrentControlSet\\Services\\Tcpip"));
        assert!(is_missing(
            "SYSTEM\\CurrentControlSet\\Services\\rubylight-no-such-service"
        ));
    }

    #[test]
    fn this_pcs_own_hubs_are_read_beside_the_driver() {
        let now = look().unwrap();
        assert_eq!(
            now.controllers.is_empty(),
            now.own_hubs.is_empty(),
            "{now:?}"
        );
    }
}
