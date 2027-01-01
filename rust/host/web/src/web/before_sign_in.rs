//! Private games before anybody signs in at a Linux PC: the boot target and lingering, which the
//! switch turns on, and what controllers still need there. Joining the group for them takes an
//! administrator, so the console shows the command and never runs it.
use anyhow::Result;
#[cfg(target_os = "linux")]
use anyhow::{Context, ensure};
use butterpollo_stream::state::Shared;
use serde_json::{Value, json};

pub(super) fn handle(host: &Shared, data: Option<&Value>) -> Result<Value> {
    #[cfg(target_os = "linux")]
    if butterpollo_win_io::service::is_installed_host(&host.directory) {
        return installed(data);
    }
    let _ = host;
    anyhow::ensure!(
        data.is_none(),
        "This installation cannot start before sign-in"
    );
    Ok(json!({"enabled": null}))
}

#[cfg(target_os = "linux")]
fn installed(data: Option<&Value>) -> Result<Value> {
    use butterpollo_win_io::process::boot;
    let change = data
        .map(|body| body["enabled"].as_bool().context("expected enabled"))
        .transpose()?;
    let before = enabled()?;
    ensure!(
        change.is_none() || before.is_some(),
        "This PC's system configuration decides what starts before sign-in"
    );
    if let Some(on) = change {
        // The service itself keeps running either way: a stream must not end with this switch.
        let action: &[&str] = if on {
            &["enable", boot::TARGET]
        } else {
            &["disable", "--now", boot::TARGET]
        };
        let out = run("/usr/bin/systemctl", &[&["--user"], action].concat())?;
        ensure!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
        // Other services may need lingering too, so turning this off leaves it alone. A refusal
        // shows as missing below, with the command.
        if on && let Err(error) = run("/usr/bin/loginctl", &["enable-linger"]) {
            tracing::warn!(%error, "could not let this user's services start with the PC");
        }
    }
    let enabled = if change.is_some() { enabled()? } else { before };
    ensure!(
        change.is_none() || change == enabled,
        "Could not change what starts before sign-in"
    );
    let user = boot::user_name()?;
    let linger = run(
        "/usr/bin/loginctl",
        &["show-user", &user, "--property=Linger", "--value"],
    )
    .is_ok_and(|out| out.stdout.trim_ascii() == b"yes");
    Ok(json!({
        "enabled": enabled,
        "linger": linger,
        "controllers": boot::controllers(&user),
        "join": boot::join_command(&user),
    }))
}

/// Whether this user turned it on, or none where they have no say.
#[cfg(target_os = "linux")]
fn enabled() -> Result<Option<bool>> {
    super::autostart::enabled(butterpollo_win_io::process::boot::TARGET)
}

#[cfg(target_os = "linux")]
fn run(program: &str, arguments: &[&str]) -> std::io::Result<std::process::Output> {
    std::process::Command::new(program).args(arguments).output()
}
