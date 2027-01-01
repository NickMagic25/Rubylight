//! Where the desktop answers that was started after this host. The host's own environment still
//! names the one before it, or none, and the programs it starts would look for that.
use super::{boot, inspect::stat};
use rubylight_linux_desktop::{display, open_socket, socket_entries};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

type Addresses = Vec<(&'static str, OsString)>;

/// The variables with which that desktop starts its own programs, as far as its sockets tell them.
/// Empty while the host's own are right.
pub(super) fn newer_desktop() -> Addresses {
    newer().unwrap_or_default()
}

fn newer() -> Option<Addresses> {
    // A host that runs without a login never takes one up.
    if boot::private_only() {
        return None;
    }
    let display = display()?;
    let owner = owner(&display)?;
    if stat(owner)?.started <= stat(std::process::id())?.started {
        return None;
    }
    let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    Some(addresses(
        &runtime,
        Path::new("/tmp/.X11-unix"),
        &display,
        owner,
    ))
}

/// The process that listens there.
fn owner(socket: &Path) -> Option<u32> {
    crate::ipc::credentials(&open_socket(socket).ok()?)
        .ok()
        .and_then(|peer| u32::try_from(peer.pid).ok())
        .filter(|pid| *pid != 0)
}

/// One compositor listens on all of its sockets itself, for X programs too. That tells them from
/// those of a private game, of Work and of a session that has ended.
fn addresses(runtime: &Path, x11: &Path, display: &Path, compositor: u32) -> Addresses {
    let own = |socket: &PathBuf| owner(socket) == Some(compositor);
    let ipc = |prefix: &str| {
        socket_entries(runtime)
            .filter(|path| {
                let name = path.file_name().and_then(|name| name.to_str());
                name.is_some_and(|name| name.starts_with(prefix) && name.ends_with(".sock"))
            })
            .find(own)
            .map(PathBuf::into_os_string)
    };
    let sway = ipc("sway-ipc.");
    let hyprland = socket_entries(&runtime.join("hypr"))
        .find(|instance| own(&instance.join(".socket.sock")))
        .and_then(|instance| instance.file_name().map(ToOwned::to_owned));
    let x = socket_entries(x11)
        .filter(own)
        .filter_map(|path| path.file_name()?.to_str()?.strip_prefix('X')?.parse().ok())
        .min()
        .map(|number: u32| format!(":{number}").into());
    let wayland = display
        .strip_prefix(runtime)
        .unwrap_or(display)
        .as_os_str()
        .to_owned();
    [
        ("WAYLAND_DISPLAY", Some(wayland)),
        ("DISPLAY", x),
        ("I3SOCK", sway.clone()),
        ("SWAYSOCK", sway),
        ("HYPRLAND_INSTANCE_SIGNATURE", hyprland),
        ("NIRI_SOCKET", ipc("niri.")),
    ]
    .into_iter()
    .filter_map(|(name, value)| Some((name, value?)))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::{Process, user_environment};
    use std::{
        collections::BTreeMap,
        os::unix::net::UnixListener,
        process::{Child, Command, Stdio},
        time::Duration,
    };

    #[test]
    fn only_the_compositors_own_sockets_are_its_addresses() {
        let folder = tempfile::tempdir().unwrap();
        let (runtime, x11) = (folder.path().join("run"), folder.path().join("x11"));
        let instance = runtime.join("hypr/new");
        for dir in [&x11, &instance] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let display = runtime.join("wayland-1");
        let sway = runtime.join("sway-ipc.1000.7.sock");
        let _live: Vec<_> = [
            display.clone(),
            sway.clone(),
            instance.join(".socket.sock"),
            runtime.join("niri.wayland-1.7.sock"),
            x11.join("X12"),
            x11.join("X3"),
        ]
        .iter()
        .map(|path| UnixListener::bind(path).unwrap())
        .collect();
        // Those of a session that has ended.
        drop(UnixListener::bind(x11.join("X0")).unwrap());
        drop(UnixListener::bind(runtime.join("sway-ipc.1000.1.sock")).unwrap());
        let found = addresses(&runtime, &x11, &display, std::process::id());
        let found: BTreeMap<_, _> = found.into_iter().collect();
        assert_eq!(found["WAYLAND_DISPLAY"], "wayland-1");
        assert_eq!(found["DISPLAY"], ":3");
        assert_eq!(found["SWAYSOCK"], sway);
        assert_eq!(found["I3SOCK"], sway);
        assert_eq!(found["HYPRLAND_INSTANCE_SIGNATURE"], "new");
        assert_eq!(found["NIRI_SOCKET"], runtime.join("niri.wayland-1.7.sock"));
        // Another process has the rest.
        assert_eq!(
            addresses(&runtime, &x11, &display, u32::MAX),
            [("WAYLAND_DISPLAY", "wayland-1".into())]
        );
    }

    const TEST: &str =
        "process::addresses::tests::a_game_gets_the_desktop_that_was_started_after_the_host";
    const ROLE: &str = "RUBYLIGHT_TEST_NEXT_DESKTOP";

    fn role(role: &str, runtime: &Path) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", TEST])
            .env(ROLE, role)
            .env("XDG_RUNTIME_DIR", runtime)
            .env("XDG_SESSION_TYPE", "wayland")
            .env("XDG_CURRENT_DESKTOP", "sway")
            .env("WAYLAND_DISPLAY", "wayland-0")
            .env("SWAYSOCK", "before");
        command
    }
    fn compositor(runtime: &Path) -> Child {
        // Process start times count in hundredths of a second.
        std::thread::sleep(Duration::from_millis(30));
        let mut child = role("compositor", runtime)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        for _ in 0..3_000 {
            if runtime.join("ready").exists() {
                return child;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        panic!("the compositor did not start: {:?}", child.wait());
    }
    /// What a game sees that the host starts with `extras`.
    fn game(runtime: &Path, extras: &BTreeMap<String, String>) -> String {
        let command = "printf '%s ' \"$WAYLAND_DISPLAY\" \"$SWAYSOCK\" > seen";
        let game = Process::shell(command, Some(runtime), false, extras).unwrap();
        assert_eq!(game.wait(Duration::from_secs(10)).unwrap(), 0);
        std::fs::read_to_string(runtime.join("seen")).unwrap()
    }

    #[test]
    fn a_game_gets_the_desktop_that_was_started_after_the_host() {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        match (std::env::var(ROLE).as_deref(), runtime) {
            (Ok("compositor"), Some(runtime)) => {
                let _live = ["wayland-0", "sway-ipc.1000.2.sock"]
                    .map(|name| UnixListener::bind(runtime.join(name)).unwrap());
                std::fs::write(runtime.join("ready"), "").unwrap();
                // Until the test closes the pipe.
                let _ = std::io::stdin().read_line(&mut String::new());
            }
            (Ok("host"), Some(runtime)) => {
                assert_eq!(game(&runtime, &BTreeMap::new()), "wayland-0 before ");
                // It even takes the name of the one before it.
                let mut next = compositor(&runtime);
                let socket = runtime.join("sway-ipc.1000.2.sock");
                let expected = format!("wayland-0 {} ", socket.display());
                assert_eq!(game(&runtime, &BTreeMap::new()), expected);
                assert_eq!(game(&runtime, &user_environment().unwrap()), expected);
                // What the player set for the game stays.
                let own = BTreeMap::from([("SWAYSOCK".to_owned(), "own".to_owned())]);
                assert_eq!(game(&runtime, &own), "wayland-0 own ");
                drop(next.stdin.take());
                assert!(next.wait().unwrap().success());
            }
            (Ok("later host"), Some(runtime)) => {
                assert_eq!(game(&runtime, &BTreeMap::new()), "wayland-0 before ");
            }
            _ => {
                let folder = tempfile::tempdir().unwrap();
                assert!(role("host", folder.path()).status().unwrap().success());
                // A host the desktop started itself keeps what it was given.
                let folder = tempfile::tempdir().unwrap();
                let mut desktop = compositor(folder.path());
                std::thread::sleep(Duration::from_millis(30));
                let kept = role("later host", folder.path()).status().unwrap();
                drop(desktop.stdin.take());
                assert!(desktop.wait().unwrap().success() && kept.success());
            }
        }
    }
}
