//! Host release update checks and startup support-bundle housekeeping.

use crate::state::Shared;

mod support_bundle;
use anyhow::{Context, Result, bail};
use butterpollo_session::version::newer;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
pub use support_bundle::{
    bundle, log_end, manifest as bundle_manifest, people_redactor, seek_log_start,
    sweep as sweep_support_bundles,
};

static SWEPT_SUPPORT_DIRS: LazyLock<Mutex<HashSet<PathBuf>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// Sweeps leftover support bundles in `<profile>/support/` once per profile directory on startup.
pub fn sweep_support_bundles_once(directory: &Path) {
    if SWEPT_SUPPORT_DIRS
        .lock()
        .unwrap()
        .insert(directory.to_path_buf())
    {
        support_bundle::sweep(directory);
    }
}

fn compatible_release(release: &Value, config: &butterpollo_config::config::Config) -> bool {
    release["draft"] != true
        && (release["prerelease"] != true || config.boolean("notify_pre_releases", false))
        && release["assets"].as_array().is_some_and(|assets| {
            assets
                .iter()
                .any(|asset| asset["name"].as_str().is_some_and(for_this_system))
        })
}
#[cfg(windows)]
fn for_this_system(name: &str) -> bool {
    (name.starts_with("butterpollo-rust-") && name.ends_with(".zip"))
        || (name.starts_with("butterpollo-setup-") && name.ends_with(".exe"))
        || (name.starts_with("rubylight-") && name.ends_with("-windows-x64.zip"))
        || (name.starts_with("rubylight-setup-") && name.ends_with(".exe"))
}
#[cfg(not(any(windows, target_os = "macos")))]
fn for_this_system(name: &str) -> bool {
    // Release candidates carry their packages under names no host installs.
    name.starts_with("rubylight-")
        && !name.starts_with("rubylight-rc-")
        && name.contains("-linux-x86_64.")
}

#[cfg(target_os = "macos")]
fn for_this_system(name: &str) -> bool {
    name.starts_with("rubylight-")
        && !name.starts_with("rubylight-rc-")
        && name.ends_with("-macos-arm64.dmg")
}

fn release_metadata(mut release: Value) -> Value {
    if let Some(fields) = release.as_object_mut() {
        fields.retain(|key, _| {
            matches!(
                key.as_str(),
                "tag_name"
                    | "name"
                    | "html_url"
                    | "prerelease"
                    | "published_at"
                    | "body"
                    | "assets"
            )
        });
    }
    if let Some(assets) = release["assets"].as_array_mut() {
        for asset in assets {
            if let Some(fields) = asset.as_object_mut() {
                fields.retain(|key, _| {
                    matches!(
                        key.as_str(),
                        "name" | "browser_download_url" | "size" | "digest"
                    )
                });
            }
        }
    }
    release
}

/// Look for a newer release. The console's Updates and the tray's menu show the
/// result; no check puts up a notification.
pub fn trigger_update(h: &Shared) {
    let support_dir = h.directory.clone();
    tokio::task::spawn_blocking(move || sweep_support_bundles_once(&support_dir));
    let mut state = h.updates.lock().unwrap();
    if state["checking"] == true {
        return;
    }
    state["checking"] = json!(true);
    state["recheck"] = json!(false);
    drop(state);
    let h = h.clone();
    tokio::spawn(async move {
        let betas = h
            .config
            .read()
            .unwrap()
            .boolean("notify_pre_releases", false);
        let result = async {
            let client = crate::updater::client(Duration::from_secs(35))?;
            crate::updater::release_list(&client, betas).await
        }
        .await;
        let _ = tokio::task::spawn_blocking(move || {
            let mut state = h.updates.lock().unwrap();
            record_check(&mut state, &result);
            match result {
                Ok(releases) => {
                    let latest = offer(&mut state, releases, &h.config.read().unwrap());
                    drop(state);
                    crate::updater::remember_check(&h, betas);
                    tracing::info!(current = env!("CARGO_PKG_VERSION"), latest = ?latest, "release check succeeded");
                    name_update(&h, latest.as_deref());
                    install_update(&h, latest.as_deref());
                }
                Err(error) => {
                    tracing::warn!(error = %format!("{error:#}"), "release check failed");
                }
            }
        })
        .await;
    });
}
/// At start: what the last check found counts until the next one is due, so a restart doesn't ask
/// GitHub again. Without such a result, as after an update from a version that didn't keep it, the
/// host checks at once.
pub fn resume_check(h: &Shared) {
    let Some((checked_at, releases)) = crate::updater::remembered_result(h) else {
        return;
    };
    let mut state = h.updates.lock().unwrap();
    state["checked_at"] = json!(checked_at);
    let latest = offer(&mut state, releases, &h.config.read().unwrap());
    drop(state);
    tracing::info!(checked_at, latest = ?latest, "the last release check still counts");
    name_update(h, latest.as_deref());
    // With a time of day an automatic installation follows the check at that time: a PC switched on
    // in the evening doesn't install then.
    if h.config.read().unwrap().update_check_time().is_none() {
        install_update(h, latest.as_deref());
    }
}
/// Name the newer release in the tray's menu, or none.
fn name_update(h: &Shared, latest: Option<&str>) {
    butterpollo_win_io::tray::show_update(latest.map(|tag| tag.trim_start_matches('v')));
    if let Some(latest) = latest {
        announce(h, latest);
    }
}
/// Queue the newer release, when there is one and updates install themselves.
fn install_update(h: &Shared, latest: Option<&str>) {
    let automatic =
        h.config.read().unwrap().updates() == butterpollo_config::config::UpdatesMode::Install;
    if latest.is_some()
        && automatic
        && let Err(error) = crate::updater::queue(h, true, false, None)
    {
        tracing::warn!(error = %format!("{error:#}"), "automatic update could not be queued");
    }
}
/// Offer the newest of `releases` that this host may install by its settings of now: they may have
/// changed since the check began.
fn offer(
    state: &mut Value,
    mut releases: Vec<Value>,
    config: &butterpollo_config::config::Config,
) -> Option<String> {
    let current = env!("CARGO_PKG_VERSION");
    // This executable must never advertise an installer for the former C++ host.
    releases.retain(|release| compatible_release(release, config));
    let releases: Vec<_> = releases.into_iter().map(release_metadata).collect();
    let latest = releases
        .iter()
        .filter_map(|r| r["tag_name"].as_str())
        .filter(|tag| newer(tag, current))
        .max_by(|a, b| {
            if newer(a, b) {
                std::cmp::Ordering::Greater
            } else if newer(b, a) {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .map(str::to_owned);
    state["current_version"] = json!(current);
    state["update_available"] = json!(latest.is_some());
    state["latest_version"] = json!(latest);
    state["releases"] = json!(releases);
    latest
}
/// Beta releases was switched, when it differs from `before`: off, a beta found or queued before is
/// no longer offered anywhere. Either way a check is due now, or after the stream that runs.
pub fn settings_saved(h: &Shared, before: &butterpollo_config::config::Config) {
    let betas =
        |config: &butterpollo_config::config::Config| config.boolean("notify_pre_releases", false);
    let config = h.config.read().unwrap().clone();
    if betas(&config) == betas(before) {
        return;
    }
    let mut state = h.updates.lock().unwrap();
    state["recheck"] = json!(true);
    if !betas(&config) {
        crate::updater::give_up_beta(&mut state);
        let releases = state["releases"].as_array().cloned().unwrap_or_default();
        let latest = offer(&mut state, releases, &config);
        drop(state);
        butterpollo_win_io::tray::show_update(
            latest.as_deref().map(|tag| tag.trim_start_matches('v')),
        );
    } else {
        drop(state);
    }
    if crate::updater::check_due(h) {
        trigger_update(h);
    }
}
/// Note the outcome of a release check in the update state.
fn record_check(state: &mut Value, result: &Result<Vec<Value>>) {
    state["checking"] = json!(false);
    state["checked_at"] = json!(now());
    state["check_failed"] = json!(result.is_err());
    // Consecutive failures drive the retry back-off; a success resets them.
    let failures = if result.is_err() {
        state["check_failures"]
            .as_u64()
            .unwrap_or(0)
            .saturating_add(1)
    } else {
        0
    };
    state["check_failures"] = json!(failures);
    state["check_error"] = match result {
        Ok(_) => Value::Null,
        // The chain names the cause (DNS, timeout, TLS); the top message
        // alone is "error sending request".
        Err(error) => json!(format!("{error:#}")),
    };
}
/// Record a newly seen version once and log it.
fn announce(h: &Shared, version: &str) -> bool {
    let mut aliases = h.aliases.lock().unwrap();
    if aliases["root"]["last_notified_version"].as_str() == Some(version) {
        return false;
    }
    let mut next = aliases.clone();
    if !next["root"].is_object() {
        next["root"] = json!({});
    }
    next["root"]["last_notified_version"] = json!(version);
    if h.save_aliases(&next).is_ok() {
        *aliases = next;
    }
    drop(aliases);
    tracing::info!(version, "a newer Rubylight is available");
    true
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn iso(time: SystemTime) -> String {
    time::OffsetDateTime::from(time)
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}
/// How long a crash report is offered.
pub(crate) const REPORTED_FOR: Duration = Duration::from_secs(7 * 86400);

struct Dump {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
}
fn newest_dump(h: &Shared) -> Option<Dump> {
    let mut roots = vec![h.directory.join("crashes")];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.push(PathBuf::from(local).join("CrashDumps"));
    }
    roots
        .into_iter()
        .flat_map(|root| {
            std::fs::read_dir(root)
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
        })
        .take(4096)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            if !(name.starts_with("butterpollo.") || name.starts_with("sunshine."))
                || !name.ends_with(".dmp")
            {
                return None;
            }
            let metadata = e.metadata().ok()?;
            let modified = metadata.modified().ok()?;
            if !metadata.is_file()
                || metadata.len() > 512 * 1024 * 1024
                || SystemTime::now().duration_since(modified).ok()? > REPORTED_FOR
            {
                return None;
            }
            Some(Dump {
                path: e.path(),
                size: metadata.len(),
                modified,
            })
        })
        .max_by_key(|d| d.modified)
}
pub fn crash_status(h: &Shared) -> Result<Value> {
    let Some(dump) = newest_dump(h) else {
        return Ok(json!({"available":false,"dismissed":false}));
    };
    let filename = dump.path.file_name().unwrap().to_string_lossy();
    let captured = iso(dump.modified);
    let dismissed = butterpollo_session::state::load_json(
        &h.directory.join("crash-dismissal.json"),
        json!({}),
    )?;
    Ok(
        json!({"available":true,"filename":filename,"path":dump.path,"process":filename.split('.').next(),"size_bytes":dump.size,"captured_at":captured,"age_seconds":SystemTime::now().duration_since(dump.modified)?.as_secs(),"dismissed":dismissed["filename"].as_str()==Some(filename.as_ref()) && dismissed["captured_at"]==captured,"dismissed_at":dismissed["dismissed_at"],"helper":filename.starts_with("butterpollo.helper."),"place":butterpollo_win_io::crash::crash_place(&dump.path)}),
    )
}
pub fn dismiss_crash(h: &Shared, data: &Value) -> Result<Value> {
    let status = crash_status(h)?;
    if status["available"] != true
        || status["filename"] != data["filename"]
        || status["captured_at"] != data["captured_at"]
    {
        bail!("crash dump metadata changed");
    }
    let dismissed_at = iso(SystemTime::now());
    butterpollo_session::state::write_json(
        &h.directory.join("crash-dismissal.json"),
        &json!({"filename":status["filename"],"captured_at":status["captured_at"],"dismissed_at":dismissed_at}),
    )?;
    // Home's line about it goes too.
    crate::host_warnings::withdraw(&h.directory, &h.warnings, crate::host_warnings::CRASHED);
    Ok(json!({"status":true,"dismissed_at":dismissed_at}))
}
pub fn golden_status(h: &Shared, compare: bool) -> Result<Value> {
    let snapshot = baseline(h)?;
    let mismatch = if compare && let Some(old) = snapshot.as_ref() {
        let current = butterpollo_win_display::display::Snapshot::capture()?;
        serde_json::to_value(&current)? != serde_json::to_value(old)?
    } else {
        false
    };
    Ok(
        json!({"status":true,"exists":snapshot.is_some(),"snapshot_version":snapshot.as_ref().map(|s|s.version),"latest_snapshot_version":1,"has_layout":snapshot.is_some(),"needs_layout_upgrade":false,"out_of_date":false,"comparison_available":compare,"current_mismatch_reason":if mismatch {"display_configuration_changed"} else {""},"restore_failure_count":0,"restore_status_reason":""}),
    )
}
/// A stream's end can still be at work on the displays once its teardown is over: a saved
/// baseline read then can miss the monitor for good, and one restored then is undone.
const DISPLAYS_SETTLING: &str =
    "the last stream's display layout is still going back; try again in a few seconds";

fn ensure_display_idle<'a>(h: &'a Shared, verb: &str) -> Result<std::sync::MutexGuard<'a, ()>> {
    use butterpollo_session::power_action::Busy;
    match crate::power_action::idle_or_busy(h) {
        Ok(transition) => Ok(transition),
        Err(Busy::Transition) => {
            bail!("a stream is starting or stopping; wait before {verb} the display layout")
        }
        Err(Busy::Ending) if crate::display_session::displays_settling() => {
            bail!(DISPLAYS_SETTLING)
        }
        Err(Busy::Work) => {
            bail!("disconnect Work sessions before {verb} the display layout")
        }
        Err(Busy::App(name)) => {
            bail!("close {name} before {verb} the display layout")
        }
        Err(_) => {
            bail!("disconnect all streams and remote monitors before {verb} the display layout")
        }
    }
}

pub fn capture_golden(h: &Shared) -> Result<Value> {
    let _transition = ensure_display_idle(h, "saving")?;
    // What waits for a monitor that is off is none of the layout shown now.
    if crate::display_session::displays_going_back() {
        bail!(DISPLAYS_SETTLING);
    }
    butterpollo_session::state::write_json(
        &h.directory.join("display-baseline-rust.json"),
        &butterpollo_win_display::display::Snapshot::capture()?,
    )?;
    let tombstone = h.directory.join("display-baseline-disabled");
    if tombstone.exists() {
        std::fs::remove_file(tombstone)?;
    }
    Ok(json!({"status":true}))
}
pub fn restore_golden(h: &Shared) -> Result<Value> {
    let _transition = ensure_display_idle(h, "restoring")?;
    let snapshot = baseline(h)?.context("there is no saved display layout; save one first")?;
    snapshot.restore_excluding(&display_exclusions(&h.config.read().unwrap())?)?;
    Ok(json!({"status":true}))
}
/// Displays a baseline restore leaves alone. Vibepollo also accepts
/// `{"devices": [...]}` and entries naming `device_id` or `id`.
pub fn display_exclusions(config: &butterpollo_config::config::Config) -> Result<Vec<String>> {
    let value = config.get("dd_snapshot_exclude_devices", "");
    let parsed = serde_json::from_str::<serde_json::Value>(value).ok();
    let entries = parsed.as_ref().and_then(|v| {
        v.as_array().or_else(|| {
            v.get("exclude_devices")
                .or_else(|| v.get("devices"))
                .and_then(serde_json::Value::as_array)
        })
    });
    let Some(entries) = entries else {
        return Ok(config.list("dd_snapshot_exclude_devices"));
    };
    Ok(entries
        .iter()
        .filter_map(|entry| {
            entry
                .as_str()
                .or_else(|| entry.get("device_id").and_then(serde_json::Value::as_str))
                .or_else(|| entry.get("id").and_then(serde_json::Value::as_str))
        })
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty())
        .collect())
}
/// Read previous snapshots without modifying the old installation's files.
pub fn baseline(h: &Shared) -> Result<Option<butterpollo_win_display::display::Snapshot>> {
    let own = h.directory.join("display-baseline-rust.json");
    if own.exists() {
        return Ok(Some(butterpollo_win_display::display::Snapshot::read(
            &own,
        )?));
    }
    if h.directory.join("display-baseline-disabled").exists() {
        return Ok(None);
    }
    let mut candidates = vec![h.directory.join("display_golden_restore.json")];
    // Before sign-in there is no user whose folders could hold an old
    // snapshot; only the machine-wide folder is searched then (issue #6).
    let environment = butterpollo_win_io::process::user_environment().unwrap_or_else(|error| {
        tracing::debug!(%error, "no signed-in user; searching only machine-wide display snapshots");
        std::env::var("PROGRAMDATA")
            .map(|root| [("PROGRAMDATA".to_owned(), root)].into())
            .unwrap_or_default()
    });
    for key in ["APPDATA", "LOCALAPPDATA", "PROGRAMDATA"] {
        if let Some(root) = environment.get(key) {
            candidates.push(PathBuf::from(root).join("Sunshine/display_golden_restore.json"));
        }
    }
    for path in candidates {
        if path.is_file() {
            return Ok(Some(butterpollo_win_display::display::Snapshot::read(
                &path,
            )?));
        }
    }
    Ok(None)
}
/// The host log, honouring `log_path`; the default file when the host could
/// not use it and logs there instead.
pub fn log_path(h: &Shared) -> PathBuf {
    let configured =
        h.config
            .read()
            .unwrap()
            .path("log_path", &h.directory, "logs/butterpollo.log");
    if configured.is_file() {
        configured
    } else {
        h.directory.join("logs/butterpollo.log")
    }
}
pub fn integration_status(h: &Shared) -> Value {
    butterpollo_win_io::limiter::status(&h.config.read().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(target_os = "macos"))]
    use butterpollo_config::config::Config;

    #[test]
    fn a_baseline_is_not_read_or_restored_while_a_streams_end_is_at_work_on_the_displays() {
        use crate::display_session::DISPLAYS_SETTLING;
        let f = crate::state::test_support::Fixture::new();
        DISPLAYS_SETTLING.with(|settling| settling.set(true));
        let captured = capture_golden(&f.host);
        let restored = restore_golden(&f.host);
        DISPLAYS_SETTLING.with(|settling| settling.set(false));
        // Read now it could miss the monitor, and it would stay that way.
        assert!(format!("{:#}", captured.unwrap_err()).contains("still going back"));
        assert!(!f.host.directory.join("display-baseline-rust.json").exists());
        assert!(format!("{:#}", restored.unwrap_err()).contains("still going back"));

        let _transition = f.host.launch_transition.lock().unwrap();
        assert!(
            format!("{:#}", capture_golden(&f.host).unwrap_err()).contains("starting or stopping")
        );
        assert!(
            format!("{:#}", restore_golden(&f.host).unwrap_err()).contains("starting or stopping")
        );
    }

    #[test]
    fn consecutive_failed_checks_are_counted_and_a_success_resets_them() {
        let mut state = json!({"checking":true,"check_failed":false,"releases":[]});
        let failed: Result<Vec<Value>> =
            Err(anyhow::anyhow!("connection refused")).context("error sending request");
        record_check(&mut state, &failed);
        assert_eq!(state["check_failures"], 1);
        record_check(&mut state, &failed);
        assert_eq!(state["check_failures"], 2);
        assert_eq!(state["check_failed"], true);
        assert_eq!(state["checking"], false);
        assert!(state["checked_at"].as_u64().unwrap() > 0);
        // The cause is kept, not just the top message.
        assert_eq!(
            state["check_error"],
            "error sending request: connection refused"
        );
        record_check(&mut state, &Ok(Vec::new()));
        assert_eq!(state["check_failures"], 0);
        assert_eq!(state["check_failed"], false);
        assert!(state["check_error"].is_null());
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn release_metadata_keeps_notes_and_verified_installer_fields() {
        let release = json!({
            "tag_name":"2.2.6", "name":"Release", "html_url":"https://github.com/RamazanKara/Rubylight/releases/tag/2.2.6",
            "prerelease":false, "draft":false, "published_at":"2026-10-11T00:00:00Z", "body":"Release notes",
            "author":{"login":"unused"}, "url":"unused", "assets":[{
                "name":"rubylight-setup-2.2.6.exe",
                "browser_download_url":"https://github.com/RamazanKara/Rubylight/releases/download/2.2.6/rubylight-setup-2.2.6.exe",
                "size":32, "digest":format!("sha256:{}", "ab".repeat(32)), "uploader":{"login":"unused"}, "download_count":42
            }]
        });
        let metadata = release_metadata(release.clone());
        let installer = crate::updater::installer(&metadata).unwrap();
        assert_eq!(installer.version, "2.2.6");
        assert_eq!(installer.size, 32);
        for key in [
            "tag_name",
            "name",
            "html_url",
            "prerelease",
            "published_at",
            "body",
        ] {
            assert_eq!(metadata[key], release[key]);
        }
        assert!(metadata.get("author").is_none());
        assert!(metadata.get("url").is_none());
        assert!(metadata.get("draft").is_none());
        assert!(metadata["assets"][0].get("uploader").is_none());
        assert!(metadata["assets"][0].get("download_count").is_none());
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn release_notifications_require_a_rust_package_and_prereleases_require_opt_in() {
        #[cfg(windows)]
        let (ours, theirs) = (
            [
                "butterpollo-rust-2.0.0.zip",
                "butterpollo-setup-2.0.0.exe",
                "rubylight-2.0.0-windows-x64.zip",
                "rubylight-setup-2.0.0.exe",
            ],
            "rubylight-2.0.0-linux-x86_64.deb",
        );
        #[cfg(not(windows))]
        let (ours, theirs) = (
            [
                "rubylight-2.0.0-linux-x86_64.deb",
                "rubylight-2.0.0-linux-x86_64.pkg.tar.zst",
            ],
            "rubylight-setup-2.0.0.exe",
        );
        for asset in ours {
            let mut release = json!({"draft":false,"prerelease":false,"assets":[{"name":asset}]});
            assert!(compatible_release(&release, &Config::default()));
            release["prerelease"] = true.into();
            assert!(!compatible_release(&release, &Config::default()));
            let opted_in = Config::parse("notify_pre_releases=true").unwrap();
            assert!(compatible_release(&release, &opted_in));
            release["draft"] = true.into();
            assert!(!compatible_release(&release, &opted_in));
        }
        for assets in [
            json!([]),
            json!([{"name":"Vibepollo.exe"}]),
            json!([{"name":"source.zip"}]),
            json!([{"name":theirs}]),
            json!([{"name":"rubylight-rc-2.0.0-linux-x86_64.deb"}]),
        ] {
            assert!(!compatible_release(
                &json!({"assets":assets}),
                &Config::default()
            ));
        }
        assert_eq!(
            Config::default().updates(),
            butterpollo_config::config::UpdatesMode::TellMe
        );
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn a_check_offers_what_the_settings_of_its_end_allow() {
        let release = |tag: &str| {
            let version = tag.trim_start_matches('v');
            json!({"tag_name":tag,"draft":false,"prerelease":tag.contains('-'),"assets":[
                {"name":format!("rubylight-setup-{version}.exe")},
                {"name":format!("rubylight-{version}-linux-x86_64.deb")}]})
        };
        let betas = Config::parse("notify_pre_releases=true").unwrap();
        let found = |tags: &[&str], config: &Config| {
            let mut state = json!({});
            let latest = offer(
                &mut state,
                tags.iter().map(|t| release(t)).collect(),
                config,
            );
            assert_eq!(state["update_available"], latest.is_some());
            latest
        };
        let out = ["v900.0.1-beta.10", "v900.0.1-beta.9", "v900.0.0"];
        assert_eq!(found(&out, &betas).unwrap(), "v900.0.1-beta.10");
        // Switched off while GitHub was asked.
        assert_eq!(found(&out, &Config::default()).unwrap(), "v900.0.0");
        let current = format!("v{}", env!("CARGO_PKG_VERSION"));
        assert_eq!(found(&[&current], &betas), None);
    }

    #[test]
    fn a_newer_release_is_recorded_once() {
        let f = crate::state::test_support::Fixture::new();
        assert!(announce(&f.host, "v8.0.1"));
        assert!(!announce(&f.host, "v8.0.1"));
        assert_eq!(
            f.host.aliases.lock().unwrap()["root"]["last_notified_version"],
            "v8.0.1"
        );
    }
}
