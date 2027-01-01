//! Host-level orchestration for the One-Click USB/IP Repair Doctor console endpoints.
//!
//! Serializes repairs behind `power_action::idle` so a driver restart or reinstall can
//! never disrupt an active stream, launch, teardown, or forwarded USB attachment.

use crate::state::Shared;
use anyhow::{Result, bail};
#[cfg(windows)]
use butterpollo_session::usbip_doctor::diagnose;
use butterpollo_session::usbip_doctor::{Diagnosis, Driver, HealthStatus, RepairOutcome};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use butterpollo_win_io::usbip_doctor::diagnose;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// How long Windows may take to start the driver's device once it is installed.
const DEVICE_STARTS_WITHIN: Duration = Duration::from_secs(15);

fn install_dir(h: &Shared) -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| h.assets.parent().unwrap_or(&h.assets).to_path_buf())
}

/// Whether this is the installed service's host, which alone may limit the driver.
fn installed(h: &Shared) -> bool {
    butterpollo_win_io::service::is_installed_host(&h.directory)
}

fn active_counts(h: &Shared) -> (usize, usize) {
    let streams = h.sessions.lock().unwrap().active.len();
    let usb = h.usb.list().len();
    (streams, usb)
}

/// Inspect the USB/IP controller health and return a plain-language [`Diagnosis`].
pub fn status(h: &Shared) -> Diagnosis {
    let enabled = h.config.read().unwrap().usb_forwarding();
    let (streams, usb) = active_counts(h);
    let probe = butterpollo_win_io::usbip_doctor::inspect(&install_dir(h), enabled, streams, usb);
    diagnose(&probe)
}

/// What the driver is good for now. Cheaper than [`status`]: it says nothing of a repair.
pub(crate) fn driver() -> Driver {
    let probe = butterpollo_win_io::usbip_doctor::inspect(Path::new(""), true, 0, 0);
    diagnose(&probe).driver()
}

/// Whether a restart of this PC is the first thing to try when the driver fails
/// (`usbip_doctor::restart_may_help`).
pub(crate) fn restart_may_help() -> bool {
    #[cfg(windows)]
    return butterpollo_win_io::usbip_doctor::restart_may_help();
    #[cfg(not(windows))]
    false
}

/// As the host starts, before any stream: the installed service's host limits a driver Rubylight
/// installed. The log says how that went and which devices the driver attaches by itself.
#[cfg(windows)]
pub fn check_driver(h: &Shared) {
    use butterpollo_win_io::usbip_doctor::{log_saved_devices, settle_access};
    settle_access(installed(h));
    log_saved_devices();
}

/// Format [`status`] as a console API JSON response (`GET /api/usb/doctor`).
pub fn status_json(h: &Shared) -> Result<Value> {
    let diag = status(h);
    Ok(json!({
        "status": true,
        "diagnosis": diag,
    }))
}

/// Installs or repairs the driver for Set up (`usb_setup`), under the same rules as [`repair`].
/// Only what the doctor finds afterwards says whether that worked.
pub(crate) fn install(h: &Shared) -> Result<()> {
    repair(h)?;
    let deadline = Instant::now() + DEVICE_STARTS_WITHIN;
    loop {
        let after = status(h);
        match verdict(&after) {
            Err(_) if after.status == HealthStatus::NeedsRepair && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(250));
            }
            verdict => return verdict,
        }
    }
}

/// Whether an installation that ended like this worked, if only once Windows restarted.
pub(crate) fn verdict(after: &Diagnosis) -> Result<()> {
    match after.driver() {
        Driver::Works | Driver::NeedsRestart => Ok(()),
        Driver::Missing => bail!(after.trouble()),
    }
}

/// Run the safe one-click USB/IP repair flow (`POST /api/usb/doctor/repair`).
pub fn repair(h: &Shared) -> Result<Value> {
    let Some(_idle_gate) = crate::power_action::idle(h) else {
        bail!("End active streams and quit the running app before repairing the USB/IP driver.");
    };
    if !h.usb.list().is_empty() {
        bail!("Detach forwarded USB devices before repairing the USB/IP driver.");
    }
    let _installing = h.usb_setup.installing();
    let dir = install_dir(h);
    let before = status(h);
    if let Some(reason) = before.repair_blocked_reason.as_deref() {
        bail!("{reason}");
    }
    let outcome: RepairOutcome =
        butterpollo_win_io::usbip_doctor::repair(&dir, &before, installed(h))?;
    h.usb.invalidate_driver_cache();
    let after = status(h);
    Ok(json!({
        "status": true,
        "outcome": outcome,
        "diagnosis": after,
    }))
}
