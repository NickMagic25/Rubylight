//! Updates on Linux: a release package, installed by the distribution's package manager.
//!
//! The host downloads the package as its user and starts `rubylight-update` through polkit, which
//! lets the signed-in user do so without a password (packaging/linux/io.github.ramazankara.rubylight.policy).
//! That program therefore trusts nothing it is given: it asks GitHub itself which package belongs to
//! the release, and installs only that one and only a newer version. Where Rubylight's Gamescope
//! (packaging/gamescope) is installed, its package of the same release comes along by the same rule.
//!
//! SteamOS takes no packages. There the Arch package is unpacked into the home folder, and its
//! `rubylight-home` (packaging/linux/rubylight-home.sh) replaces the copy without root.
use super::{
    Installer, client, follow, installer,
    release::{named_installer, tagged_release},
    verify,
};
use crate::state::Shared;
use anyhow::{Context, Result, bail, ensure};
use butterpollo_session::version::newer;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const FOLDER: &str = "/usr/lib/rubylight";
/// The optional package of Rubylight's own Gamescope.
const GAMESCOPE: &str = "rubylight-gamescope";
/// Installs Rubylight, or the newest release over an older one.
const INSTALL_COMMAND: &str = "curl -fsSL https://rubylight.de/install.sh | sh";
/// Why this copy has no in-app updates.
pub(super) const UNSUPPORTED: &str =
    "Install Rubylight from a release package and start its service to use in-app updates";

/// The installed package. Release packages name their format and version in a file beside the
/// program; one built on this PC doesn't, and stays with whoever built it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Format {
    Deb,
    Rpm,
    Arch,
    /// The Arch package, unpacked into the home folder.
    Home,
}
impl Format {
    pub(super) fn installed() -> Option<Self> {
        Some(Self::with_version()?.0)
    }
    fn with_version() -> Option<(Self, String)> {
        let folder = std::env::current_exe().ok()?.parent()?.to_path_buf();
        let text = std::fs::read_to_string(folder.join("package")).ok()?;
        let (format, version) = text.trim().split_once(' ')?;
        let format = match format {
            "deb" => Self::Deb,
            "rpm" => Self::Rpm,
            "arch" => Self::Arch,
            "home" => Self::Home,
            _ => return None,
        };
        // A system package that somebody unpacked elsewhere is not the installed one.
        (format == Self::Home || folder == Path::new(FOLDER)).then(|| (format, version.to_owned()))
    }
    fn extension(self) -> &'static str {
        match self {
            Self::Deb => "deb",
            Self::Rpm => "rpm",
            Self::Arch | Self::Home => "pkg.tar.zst",
        }
    }
    pub(super) fn asset(self, version: &str) -> String {
        let extension = self.extension();
        format!("rubylight-{version}-linux-x86_64.{extension}")
    }
    /// The package manager's command, which answers its own questions.
    fn command(self, zypper: bool) -> &'static [&'static str] {
        match self {
            Self::Deb => &["apt-get", "install", "-y", "-o", "DPkg::Lock::Timeout=300"],
            Self::Rpm if zypper => &[
                "zypper",
                "--non-interactive",
                "install",
                "--allow-unsigned-rpm",
            ],
            Self::Rpm => &["dnf", "install", "-y"],
            Self::Arch | Self::Home => &["pacman", "-U", "--noconfirm"],
        }
    }
}

/// Whether the system is an image that takes packages only with a restart (Bazzite, Silverblue).
fn image_based() -> bool {
    Path::new("/run/ostree-booted").exists()
}

/// There the installer's command updates it.
pub(super) fn installed_by(_h: &Shared) -> Option<(&'static str, &'static str)> {
    (Format::installed().is_some() && image_based()).then_some(("rpm-ostree", INSTALL_COMMAND))
}

/// A release package that systemd runs, so that the new version starts by itself.
pub(super) fn supported(h: &Shared) -> bool {
    Format::installed().is_some()
        && !image_based()
        && std::env::args_os().any(|argument| argument == "--service-stop-source")
        && butterpollo_win_io::service::default_profile(&h.directory)
}

/// The package manager's folders belong to root, so downloads go to the profile.
pub(super) fn download_folder(h: &Shared) -> Result<PathBuf> {
    Ok(h.directory.clone())
}

/// Hands the downloaded package to whoever installs it and restarts the host into the new version,
/// which ends its streams.
pub(super) fn start(h: &Shared, package: &Path, version: &str, _install_now: bool) -> Result<()> {
    let home = Format::installed() == Some(Format::Home);
    let mut command;
    if home {
        command = Command::new(std::env::current_exe()?.with_file_name("rubylight-home"));
        command.arg("update").arg(package).stdin(Stdio::null());
    } else {
        command = Command::new("pkexec");
        command
            .arg("--disable-internal-agent")
            .arg(Path::new(FOLDER).join("rubylight-update"))
            .arg(version)
            .stdin(File::open(package)?);
    }
    let child = command
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| {
            if home {
                return refusal(None, "").to_string();
            }
            format!("pkexec is missing. Install polkit, or update with: {INSTALL_COMMAND}")
        })?;
    // Longer than `rubylight-update` can take, with a second try without Gamescope.
    let limit = Duration::from_secs(75 * 60);
    follow(h, child, package, version, limit, refusal, || {
        // The new version may bring a new unit, which decides how systemd starts it.
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
    });
    Ok(())
}

/// What `rubylight-update` or pkexec said before it gave up. pkexec's own codes are 126 for a
/// request the user turned down and 127 for one nobody could answer.
fn refusal(code: Option<i32>, output: &str) -> anyhow::Error {
    if matches!(code, Some(126 | 127)) {
        return anyhow::anyhow!(
            "This PC did not allow the update. Sign in on the PC and try again, or update with: {INSTALL_COMMAND}"
        );
    }
    let said: Vec<_> = output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if said.is_empty() {
        return anyhow::anyhow!(
            "The installation stopped early. Try again, or update with: {INSTALL_COMMAND}"
        );
    }
    anyhow::anyhow!("{}", said[said.len().saturating_sub(4)..].join("\n"))
}

/// `rubylight-update <version>`, as root, with the package on stdin.
pub fn install_as_root(version: &str) -> Result<()> {
    ensure!(
        butterpollo_win_io::process::elevated()?,
        "rubylight-update runs through pkexec"
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    // What GitHub says belongs to the release, whatever the caller sends.
    let release = runtime
        .block_on(async { tagged_release(&client(Duration::from_secs(35))?, version).await })?;
    let candidate = installer(&release)?;
    // All of it before the lock, so that a caller who never sends it holds up nobody.
    let package = receive(std::io::stdin().lock(), &candidate)?;
    let gamescope = match Format::installed() {
        Some(format) if gamescope_older(format, version).is_some() => runtime
            .block_on(gamescope_package(format, &release))
            // Rubylight itself is updated all the same.
            .inspect_err(|error| eprintln!("Rubylight Gamescope stays as it is: {error:#}"))
            .ok(),
        _ => None,
    };
    // One at a time, from the look at the installed version to the end of the package manager, which
    // gets the lock as its input: whoever ends this program doesn't let another one in too early.
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open("/run/rubylight-update.lock")?;
    lock.try_lock()
        .ok()
        .context("Another update is already running")?;
    // The other package managers wait for each other by themselves. Before the look at the installed
    // version, which the one that holds this lock may be changing.
    let wait = Instant::now() + Duration::from_secs(300);
    while Format::installed() == Some(Format::Arch)
        && Path::new("/var/lib/pacman/db.lck").exists()
        && Instant::now() < wait
    {
        std::thread::sleep(Duration::from_secs(1));
    }
    let (format, installed) =
        Format::with_version().context("this copy is not from a release package")?;
    ensure!(
        format != Format::Home,
        "a copy in the home folder updates without root"
    );
    if !newer(version, &installed) {
        // Somebody installed it meanwhile. The host only has to start again.
        return Ok(());
    }
    let folder = Path::new("/var/cache/rubylight");
    // What an interrupted run left.
    let _ = std::fs::remove_dir_all(folder);
    // With modes of their own: the caller's umask would come along, and nobody may swap the package.
    std::fs::DirBuilder::new().mode(0o755).create(folder)?;
    let mut packages = vec![(format.asset(version.trim_start_matches('v')), package)];
    // Looked at again, as with Rubylight: somebody may have installed or removed it meanwhile.
    packages.extend(gamescope.filter(|_| gamescope_older(format, version).is_some()));
    let result = install(format, folder, &packages, &lock);
    let _ = std::fs::remove_dir_all(folder);
    result
}

/// Installs `packages` in one go, or the first alone, Rubylight, when they don't go in together.
fn install(
    format: Format,
    folder: &Path,
    packages: &[(String, Vec<u8>)],
    lock: &File,
) -> Result<()> {
    let mut paths = Vec::new();
    for (name, package) in packages {
        let path = folder.join(name);
        File::options()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&path)?
            .write_all(package)?;
        paths.push(path);
    }
    let done = run_package_manager(format, &paths, lock.try_clone()?);
    match done {
        Err(error) if paths.len() > 1 => {
            eprintln!("Rubylight Gamescope stays as it is: {error:#}");
            run_package_manager(format, &paths[..1], lock.try_clone()?)
        }
        done => done,
    }
}

/// The version of Rubylight's Gamescope that the package manager has installed, when `version` is
/// newer than it.
fn gamescope_older(format: Format, version: &str) -> Option<String> {
    let query: &[&str] = match format {
        Format::Deb => &[
            "dpkg-query",
            "--show",
            "--showformat=${db:Status-Status} ${Version}",
        ],
        Format::Rpm => &["rpm", "-q", "--qf", "installed %{VERSION}"],
        Format::Arch => &["pacman", "-Q"],
        Format::Home => return None,
    };
    let said = Command::new(query[0])
        .args(&query[1..])
        .arg(GAMESCOPE)
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|said| said.status.success())?;
    installed_version(&String::from_utf8_lossy(&said.stdout)).filter(|old| newer(version, old))
}

/// The version in a package manager's answer, "installed 9.1.0" or pacman's "<name> 9.1.0-1". dpkg
/// also knows packages that were removed.
fn installed_version(said: &str) -> Option<String> {
    let (state, version) = said.trim().split_once(' ')?;
    // Without the package's own release number, and a beta as Rubylight writes it.
    let version = version.split('-').next()?.replace('~', "-");
    ["installed", GAMESCOPE].contains(&state).then_some(version)
}

/// Downloads the package of Rubylight's Gamescope that `release` has for this system.
async fn gamescope_package(
    format: Format,
    release: &serde_json::Value,
) -> Result<(String, Vec<u8>)> {
    let system = std::fs::read_to_string("/etc/os-release")?;
    let names = release["assets"].as_array().into_iter().flatten();
    let names = names.filter_map(|asset| asset["name"].as_str());
    let version = release["tag_name"].as_str().unwrap_or_default();
    let name = gamescope_asset(format, &system, version.trim_start_matches('v'), names)
        .context("the release has no package of it for this distribution")?;
    let candidate = named_installer(release, |_| vec![name.to_owned()])?;
    let mut response = client(Duration::from_secs(300))?
        .get(&candidate.url)
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() as u64 > candidate.size {
            break;
        }
    }
    Ok((name.to_owned(), receive(&bytes[..], &candidate)?))
}

/// The one of `names` that packaging/gamescope/package.sh built for the system that `os_release`
/// describes. install.sh chooses by the same rule.
fn gamescope_asset<'a>(
    format: Format,
    os_release: &str,
    version: &str,
    mut names: impl Iterator<Item = &'a str>,
) -> Option<&'a str> {
    let value = |key: &str| {
        os_release
            .lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
            .unwrap_or_default()
            .trim_matches(['"', '\''])
    };
    let id = value("ID");
    // These have no versions: the name says on which day's system it was built.
    let rolling = match id {
        _ if format == Format::Arch => Some("arch"),
        "opensuse-tumbleweed" => Some(id),
        _ => None,
    };
    // What builds on Ubuntu or Fedora mostly keeps their version numbers. Linux Mint doesn't.
    let mut systems: Vec<_> = std::iter::once(id)
        .chain(value("ID_LIKE").split(' '))
        .map(|id| format!("{id}{}", value("VERSION_ID")))
        .collect();
    if value("UBUNTU_CODENAME") == "noble" {
        systems.push("ubuntu24.04".into());
    }
    let (start, end) = (
        format!("{GAMESCOPE}-{version}-"),
        format!("-x86_64.{}", format.extension()),
    );
    names.find(|name| {
        let built = name
            .strip_prefix(&*start)
            .and_then(|rest| rest.strip_suffix(&*end));
        built.is_some_and(|built| match rolling {
            Some(id) => built.strip_prefix(id).is_some_and(|day| {
                day.bytes()
                    .all(|byte| byte.is_ascii_digit() || byte == b'.')
            }),
            None => systems.iter().any(|system| system == built),
        })
    })
}

/// At start: says when Rubylight's Gamescope stayed behind the version that runs now, as when its
/// package joined the release late. A beta's release has none, so there it waits for the next full
/// release.
pub fn tell_older_gamescope(h: &Shared) {
    let version = env!("CARGO_PKG_VERSION");
    let Some(format) = Format::installed().filter(|_| !version.contains('-')) else {
        return;
    };
    if let Some(old) = gamescope_older(format, version) {
        h.warnings.set(
            crate::host_warnings::GAMESCOPE_OLDER,
            older_gamescope(&old, version),
        );
    }
}
fn older_gamescope(old: &str, version: &str) -> String {
    format!(
        "Rubylight Gamescope on this PC is still {old}. To update it to {version}, run this in a terminal on the PC: {INSTALL_COMMAND}"
    )
}

/// Reads the package and checks it. From then on only this program can change it.
fn receive(package: impl Read, candidate: &Installer) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    package.take(candidate.size + 1).read_to_end(&mut bytes)?;
    verify(
        bytes.len() as u64,
        &hex::encode(Sha256::digest(&bytes)),
        candidate,
    )?;
    Ok(bytes)
}

/// In a unit of its own, so that nothing that happens to the host interrupts it half-way.
fn run_package_manager(format: Format, packages: &[PathBuf], lock: File) -> Result<()> {
    // openSUSE has dnf in its repositories too, but looks after its system with zypper.
    let zypper = std::fs::read_to_string("/etc/os-release")
        .unwrap_or_default()
        .lines()
        .any(|line| line.starts_with("ID") && line.contains("suse"));
    let done = Command::new("systemd-run")
        .args(["--quiet", "--collect", "--wait", "--pipe"])
        .args([
            "--property=RuntimeMaxSec=1800",
            "--setenv=DEBIAN_FRONTEND=noninteractive",
            "--setenv=ZYPP_LOCK_TIMEOUT=300",
        ])
        .args(format.command(zypper))
        .args(packages)
        .stdin(lock)
        .output()
        .context("starting the package manager")?;
    if done.status.success() {
        return Ok(());
    }
    // pacman and dnf explain themselves on either stream.
    bail!(
        "{}{}",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_release_offers_each_distribution_its_own_package() {
        assert_eq!(Format::Home.asset("9.1.0"), Format::Arch.asset("9.1.0"));
        let formats = [Format::Deb, Format::Rpm, Format::Arch];
        let asset = |format: Format| {
            let name = format.asset("9.1.0");
            json!({"name": name, "size": 32, "digest": format!("sha256:{}", "ab".repeat(32)),
                "browser_download_url": format!("https://github.com/RamazanKara/Rubylight/releases/download/v9.1.0/{name}")})
        };
        let release = json!({"tag_name": "v9.1.0", "assets": formats.map(asset)});
        for (format, extension) in formats.into_iter().zip([".deb", ".rpm", ".pkg.tar.zst"]) {
            let found = named_installer(&release, |version| vec![format.asset(version)]).unwrap();
            assert!(
                found
                    .url
                    .ends_with(&format!("/rubylight-9.1.0-linux-x86_64{extension}"))
            );
        }
    }

    #[test]
    fn root_installs_only_the_package_github_lists() {
        let candidate = Installer {
            version: "v9.1.0".into(),
            url: String::new(),
            digest: hex::encode(Sha256::digest(b"package")),
            size: 7,
        };
        assert_eq!(receive(&b"package"[..], &candidate).unwrap(), b"package");
        for other in [&b"Package"[..], b"package and more", b"pack"] {
            assert!(receive(other, &candidate).is_err());
        }
    }

    #[test]
    fn each_system_gets_the_gamescope_that_was_built_for_it() {
        let names = [
            "SHA256SUMS-gamescope",
            "rubylight-9.1.0-linux-x86_64.deb",
            "rubylight-gamescope-9.0.0-debian13-x86_64.deb",
            "rubylight-gamescope-9.1.0-arch20261227.0.654923-x86_64.pkg.tar.zst",
            "rubylight-gamescope-9.1.0-debian13-x86_64.deb",
            "rubylight-gamescope-9.1.0-fedora45-x86_64.rpm",
            "rubylight-gamescope-9.1.0-opensuse-tumbleweed20261229-x86_64.rpm",
            "rubylight-gamescope-9.1.0-ubuntu24.04-x86_64.deb",
        ];
        let (deb, rpm, arch) = (Format::Deb, Format::Rpm, Format::Arch);
        for (format, system, expected) in [
            (deb, "ID=debian\nVERSION_ID=\"13\"", Some("debian13")),
            (
                deb,
                "VERSION_ID=\"24.04\"\nID=ubuntu\nID_LIKE=debian",
                Some("ubuntu24.04"),
            ),
            (
                deb,
                "ID=pop\nID_LIKE=\"ubuntu debian\"\nVERSION_ID=\"24.04\"",
                Some("ubuntu24.04"),
            ),
            (
                deb,
                "ID=linuxmint\nID_LIKE=\"ubuntu debian\"\nVERSION_ID=\"22.1\"\nUBUNTU_CODENAME=noble",
                Some("ubuntu24.04"),
            ),
            (deb, "ID=ubuntu\nID_LIKE=debian\nVERSION_ID=\"26.04\"", None),
            (deb, "ID=debian\nVERSION_ID=\"1\"", None),
            (deb, "ID=debian", None),
            (rpm, "ID=fedora\nVERSION_ID=45", Some("fedora45")),
            (
                rpm,
                "ID=nobara\nID_LIKE=\"rhel centos fedora\"\nVERSION_ID=\"45\"",
                Some("fedora45"),
            ),
            (rpm, "ID=fedora\nVERSION_ID=44", None),
            (
                rpm,
                "ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\nVERSION_ID=\"20270102\"",
                Some("opensuse-tumbleweed20261229"),
            ),
            (
                arch,
                "ID=arch\nBUILD_ID=rolling",
                Some("arch20261227.0.654923"),
            ),
            (
                arch,
                "ID=cachyos\nID_LIKE=arch",
                Some("arch20261227.0.654923"),
            ),
        ] {
            let expected = expected.map(|built| {
                format!(
                    "rubylight-gamescope-9.1.0-{built}-x86_64.{}",
                    format.extension()
                )
            });
            let found = gamescope_asset(format, system, "9.1.0", names.into_iter());
            assert_eq!(found, expected.as_deref(), "{system}");
            // A release whose packages aren't there yet, or never will be.
            assert_eq!(
                gamescope_asset(format, system, "9.1.1", names.into_iter()),
                None
            );
        }
    }

    #[test]
    fn a_package_manager_says_which_gamescope_is_installed() {
        for (said, version) in [
            ("installed 9.1.0", Some("9.1.0")),
            ("installed 9.1.0~beta.2", Some("9.1.0-beta.2")),
            ("rubylight-gamescope 9.1.0-1\n", Some("9.1.0")),
            // Removed, with dpkg's memory of it.
            ("config-files 9.1.0", None),
            ("not-installed ", None),
            ("", None),
        ] {
            assert_eq!(installed_version(said).as_deref(), version, "{said}");
        }
    }

    #[test]
    fn a_refused_update_names_the_reason_or_the_way_out() {
        for code in [126, 127] {
            assert!(
                refusal(Some(code), "Error executing command")
                    .to_string()
                    .contains(INSTALL_COMMAND)
            );
        }
        let output = "Reading package lists...\n\nE: 1\nE: 2\nE: 3\nE: 4\n";
        assert_eq!(
            refusal(Some(1), output).to_string(),
            "E: 1\nE: 2\nE: 3\nE: 4"
        );
        assert!(refusal(None, "\n").to_string().contains(INSTALL_COMMAND));
    }
}
