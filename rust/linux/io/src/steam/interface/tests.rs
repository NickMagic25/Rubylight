use super::*;
use std::os::unix::net::UnixListener;

/// `<root>/tmp/.X11-unix/X<number>`
fn socket(root: &Path, number: u32) -> PathBuf {
    std::fs::create_dir_all(root.join(SOCKETS)).unwrap();
    root.join(SOCKETS).join(format!("X{number}"))
}

#[test]
fn a_steam_that_was_replaced_while_it_runs_is_still_steam() {
    let program = installed("/home/me/.local/share/Steam/ubuntu12_32/steam (deleted)".into());
    assert!(program.ends_with("steam"));
    assert_eq!(installed(program.clone()), program);
}

#[test]
fn a_sandboxs_display_is_the_one_with_the_same_socket() {
    let folder = tempfile::tempdir().unwrap();
    let (host, sandbox) = (folder.path().join("host"), folder.path().join("sandbox"));
    let _sockets: Vec<_> = [0, 2, 99]
        .map(|number| UnixListener::bind(socket(&host, number)).unwrap())
        .into();
    // Flatpak calls every display 99. A second name for the file is what its mount shows.
    std::fs::hard_link(socket(&host, 2), socket(&sandbox, 99)).unwrap();
    assert_eq!(display_of(&sandbox, ":99.0", &host), Some(2));
    assert_eq!(display_of(&host, "unix:0", &host), Some(0));
    // Not there, elsewhere, or not a local one.
    assert_eq!(display_of(&sandbox, ":0", &host), None);
    assert_eq!(display_of(&host, ":2", &sandbox), Some(99));
    assert_eq!(display_of(&host, ":0", &sandbox), None);
    for name in ["", "0", "localhost:10.0", ":", ":x"] {
        assert_eq!(display_of(&host, name, &host), None, "{name}");
    }
}

#[test]
fn a_steam_in_the_container_it_brings_is_no_second_one() {
    let processes = [
        (10, 1),
        (11, 10),
        (12, 11),
        (13, 12),
        (20, 1),
        (30, 31),
        (31, 30),
    ]
    .map(|(pid, parent)| Process {
        pid,
        parent,
        started: 1,
        name: "steam".into(),
    });
    let below = |pid, ids: &[u32]| {
        let process = processes.iter().find(|process| process.pid == pid);
        super::below(process.unwrap(), ids, &processes)
    };
    // Steam, srt-bwrap, pv-adverb, Steam.
    assert!(below(13, &[10, 13, 20]));
    assert!(!below(10, &[10, 13, 20]));
    assert!(!below(20, &[10, 13, 20]));
    assert!(!below(30, &[10]));
}

#[test]
fn a_look_is_about_the_one_steam_the_stream_shows_or_none() {
    let on = |display| {
        Some(Client {
            process: (display, 1),
            logs: PathBuf::new(),
            display,
        })
    };
    let one = |clients: &[Option<Client>], private, desktop| {
        the_one(clients.to_vec(), private, || desktop)
    };
    // The desktop's, never the one in somebody's private display.
    assert_eq!(one(&[on(2), on(0)], false, Some(0)), Some(on(0)));
    assert_eq!(one(&[on(2)], false, Some(0)), Some(None));
    assert_eq!(one(&[on(2)], true, Some(0)), Some(on(2)));
    assert_eq!(one(&[], false, None), Some(None));
    // Not sure: one tells nothing, two are alike, or the desktop has no X display.
    assert_eq!(one(&[on(0), None], false, Some(0)), None);
    assert_eq!(one(&[None], true, Some(0)), None);
    assert_eq!(one(&[on(0), on(0)], false, Some(0)), None);
    assert_eq!(one(&[on(2), on(3)], true, None), None);
    assert_eq!(one(&[on(0)], false, None), None);
}

/// A program called `steam` in a sandbox that has another home at the desktop's path, as
/// `steam_profile.sh` and Flatpak make it.
#[test]
fn a_sandboxed_steam_is_read_by_its_own_log_and_display() {
    let folder = tempfile::tempdir().unwrap();
    let path = |name: &str| folder.path().canonicalize().unwrap().join(name);
    for home in ["home", "profile"] {
        std::fs::create_dir_all(path(home).join("Steam/ubuntu12_32")).unwrap();
        std::fs::create_dir_all(path(home).join("Steam/logs")).unwrap();
        std::fs::write(path(home).join("Steam/logs/webhelper.txt"), home).unwrap();
        std::fs::copy("/usr/bin/sleep", path(home).join("Steam/ubuntu12_32/steam")).unwrap();
    }
    let _sockets = [0, 2].map(|number| UnixListener::bind(socket(&path("host"), number)).unwrap());
    let mut command = std::process::Command::new("bwrap");
    command
        .args(["--unshare-user", "--unshare-pid", "--die-with-parent"])
        .args(["--dev-bind", "/", "/", "--tmpfs", "/tmp"])
        .args(["--proc", "/proc", "--bind"])
        .args([socket(&path("host"), 2), "/tmp/.X11-unix/X99".into()])
        .arg("--bind")
        .args([path("profile"), path("home")])
        .args(["--setenv", "DISPLAY", ":99"])
        .arg(path("home").join("Steam/ubuntu12_32/steam"))
        .arg("30");
    let Ok(mut sandbox) = command.spawn() else {
        eprintln!("no bwrap here");
        return;
    };
    let mut found = None;
    for _ in 0..100 {
        let mut processes = session_processes().unwrap();
        let program = path("home").join("Steam/ubuntu12_32/steam");
        processes.retain(|process| {
            std::fs::read_link(format!("/proc/{}/exe", process.pid)).ok() == Some(program.clone())
        });
        if let [process] = &processes[..] {
            found = Some((
                known(process, &program, &path("host")),
                clients(&processes).map(|clients| clients.len()),
            ));
            break;
        }
        if sandbox.try_wait().unwrap().is_some() {
            eprintln!("this system doesn't let bwrap make a sandbox");
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let log = found.as_ref().and_then(|(client, _)| {
        std::fs::read_to_string(client.as_ref()?.logs.join("webhelper.txt")).ok()
    });
    let _ = sandbox.kill();
    let _ = sandbox.wait();
    let (client, count) = found.expect("the sandbox started");
    assert_eq!(log.as_deref(), Some("profile"));
    assert_eq!(client.unwrap().display, 2);
    assert_eq!(count, Some(1));
}
