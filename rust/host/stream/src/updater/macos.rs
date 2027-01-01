//! The shared updater has checked the release origin, length and SHA-256.
//! The installed app verifies the candidate's code signature before an atomic swap.
use super::*;
use std::process::{Command, Stdio};

pub(super) const UNSUPPORTED: &str = "Install a signed copy of Rubylight.app in a writable Applications folder to use in-app updates";

pub(super) fn supported(_: &Shared) -> bool {
    std::env::var_os("RUBYLIGHT_SIGNED_APP").is_some()
}

pub(super) fn installed_by(_: &Shared) -> Option<(&'static str, &'static str)> {
    None
}

pub(super) fn download_folder(h: &Shared) -> Result<PathBuf> {
    Ok(h.directory.clone())
}

pub(super) fn start(h: &Shared, package: &Path, version: &str, _: bool) -> Result<()> {
    let launcher = std::env::current_exe()?.with_file_name("Rubylight");
    let child = Command::new(launcher)
        .arg("--install")
        .arg(package)
        .arg(version.trim_start_matches('v'))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    // The launcher gives each of its steps two minutes (`command` in Update.swift).
    let limit = Duration::from_secs(30 * 60);
    follow(h, child, package, version, limit, refusal, || {});
    Ok(())
}

fn refusal(_: Option<i32>, said: &str) -> anyhow::Error {
    let said = said.trim();
    let why = if said.is_empty() {
        "it stopped early"
    } else {
        said
    };
    anyhow::anyhow!("Could not install Rubylight: {why}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_mac_disk_image_at_the_release_origin_with_a_digest() {
        let name = "rubylight-9.0.0-macos-arm64.dmg";
        let mut release = json!({"tag_name":"v9.0.0","assets":[{
            "name":name,"size":42,"digest":format!("sha256:{}","ab".repeat(32)),
            "browser_download_url":format!("https://github.com/RamazanKara/Rubylight/releases/download/v9.0.0/{name}")
        }]});
        let file = installer(&release).unwrap();
        assert!(verify(42, &"ab".repeat(32), &file).is_ok());
        assert!(verify(42, &"cd".repeat(32), &file).is_err());
        release["assets"][0]["browser_download_url"] = json!("https://example.org/fake.dmg");
        assert!(installer(&release).is_err());
    }
}
