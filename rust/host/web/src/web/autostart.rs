//! Read and change the installed service's real startup policy, without stopping it.
use anyhow::{Context, Result, ensure};
use butterpollo_stream::state::Shared;
use serde_json::{Value, json};

pub(super) fn handle(host: &Shared, data: Option<&Value>) -> Result<Value> {
    let change = data
        .map(|body| body["enabled"].as_bool().context("expected enabled"))
        .transpose()?;
    let installed = butterpollo_win_io::service::is_installed_host(&host.directory);
    let enabled = if installed { platform(change)? } else { None };
    ensure!(
        change.is_none() || change == enabled,
        "Could not change automatic startup"
    );
    Ok(json!({"enabled": enabled}))
}

#[cfg(windows)]
use butterpollo_win_io::service::autostart as platform;

#[cfg(not(any(windows, target_os = "linux")))]
fn platform(_: Option<bool>) -> Result<Option<bool>> {
    Ok(None)
}

#[cfg(target_os = "linux")]
fn systemctl(scope: &str, action: &str, unit: &str) -> std::io::Result<std::process::Output> {
    std::process::Command::new("/usr/bin/systemctl")
        .args([scope, action, unit])
        .output()
}

/// Whether `unit` starts by itself for this user, or none where they cannot change that.
#[cfg(target_os = "linux")]
pub(super) fn enabled(unit: &str) -> Result<Option<bool>> {
    let own = systemctl("--user", "is-enabled", unit)?;
    let everyone = systemctl("--global", "is-enabled", unit)?;
    Ok(enabled_of(&own.stdout, &everyone.stdout))
}
/// What is on for every user, as NixOS and administrators do it, also shows as on for one whom
/// the unit then turns away. Turning it off as a user only stops it until the next start.
#[cfg(target_os = "linux")]
fn enabled_of(own: &[u8], everyone: &[u8]) -> Option<bool> {
    match (own.trim_ascii(), everyone.trim_ascii()) {
        (_, b"enabled" | b"enabled-runtime") => None,
        (b"enabled", _) => Some(true),
        (b"disabled", _) => Some(false),
        // Masked, or a package without the unit.
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn platform(change: Option<bool>) -> Result<Option<bool>> {
    let run = |action, unit| systemctl("--user", action, unit);
    let state = enabled;
    // A separate boot target can keep this service running before login.
    // Disabling only the desktop unit would then be misleading.
    if run("is-enabled", "rubylight-boot.target")?.status.success() {
        return Ok(None);
    }
    let unit = butterpollo_win_io::service::name();
    let current = state(unit)?;
    if let (Some(old), Some(new)) = (current, change)
        && old != new
    {
        let out = run(if new { "enable" } else { "disable" }, unit)?;
        ensure!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        return state(unit);
    }
    Ok(current)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    #[test]
    fn what_the_system_starts_for_everyone_is_no_switch() {
        assert_eq!(enabled_of(b"enabled\n", b"disabled\n"), Some(true));
        assert_eq!(enabled_of(b"disabled\n", b"disabled\n"), Some(false));
        assert_eq!(enabled_of(b"enabled\n", b"enabled\n"), None);
        assert_eq!(enabled_of(b"masked\n", b"disabled\n"), None);
        assert_eq!(enabled_of(b"", b""), None);
    }
    #[test]
    fn portable_profiles_never_change_the_installed_service() {
        let f = butterpollo_stream::state::test_support::Fixture::new();
        assert_eq!(handle(&f.host, None).unwrap(), json!({"enabled": null}));
        for data in [
            json!({"enabled": false}),
            json!({"enabled": true}),
            json!({}),
        ] {
            assert!(handle(&f.host, Some(&data)).is_err());
        }
    }
}
