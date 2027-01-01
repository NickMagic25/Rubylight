//! Recover session sockets after a compositor restart. Use the actual connection
//! so a probe never consumes a second slot in the compositor's listen queue.
use socket2::{Domain, SockAddr, Socket, Type};
use std::{
    io,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::{Path, PathBuf},
};

/// Connects without ever waiting for a stalled compositor.
pub fn open(path: &Path) -> io::Result<UnixStream> {
    let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
    // A stalled compositor can have a full backlog. Never wait for a slot.
    socket.set_nonblocking(true)?;
    socket.connect(&SockAddr::unix(path)?)?;
    socket.set_nonblocking(false)?;
    // Another user's desktop would see what the player types, and show them its own picture.
    // SAFETY: always succeeds.
    if peer(&socket)?.uid != unsafe { libc::geteuid() } {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(OwnedFd::from(socket).into())
}

/// The process at the other end.
pub(crate) fn peer(socket: &impl AsRawFd) -> io::Result<libc::ucred> {
    let mut peer = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: u32::MAX,
    };
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the socket is live and peer has exactly the size passed to getsockopt.
    let result = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &mut size,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(peer)
}

#[test]
fn a_socket_of_another_user_is_refused() {
    let dir = std::env::temp_dir().join(format!("rl-owner-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let own = std::os::unix::net::UnixListener::bind(dir.join("own")).unwrap();
    assert!(open(&dir.join("own")).is_ok());
    drop(own);
    std::fs::remove_dir_all(&dir).unwrap();
    // The one that nearly every system has, and that takes connections from everybody.
    let system = Path::new("/run/dbus/system_bus_socket");
    // SAFETY: always succeeds.
    if unsafe { libc::geteuid() } == 0 || UnixStream::connect(system).is_err() {
        eprintln!("not run: no other user's socket");
        return;
    }
    let refused = open(system).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
    // Named as the desktop's, it is not exchanged for another one either.
    assert!(resolve(Some(system), || panic!("looked for another")).is_none());
}

/// Never guess between two live sessions, or redirect when the chosen socket
/// is busy or inaccessible. A dead socket file survives an unclean shutdown.
pub(super) fn resolve(
    preferred: Option<&Path>,
    alternatives: impl FnOnce() -> Vec<PathBuf>,
) -> Option<UnixStream> {
    if let Some(path) = preferred {
        match open(path) {
            Ok(socket) => return Some(socket),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) => {}
            Err(_) => return None,
        }
    }
    let mut live = alternatives()
        .into_iter()
        .filter(|path| Some(path.as_path()) != preferred)
        .filter_map(|path| open(&path).ok());
    let first = live.next()?;
    live.next().is_none().then_some(first)
}

/// What is in a directory of sockets; nothing where there is none.
pub fn entries(dir: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
}

/// Window queries, virtual displays and focus changes must follow the same socket.
pub fn compositor_ipc(path: &Path, timeout: std::time::Duration) -> anyhow::Result<UnixStream> {
    use anyhow::Context;
    let socket = resolve(Some(path), || {
        let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) else {
            return vec![];
        };
        if path.file_name().is_some_and(|file| file == ".socket.sock") {
            entries(&runtime.join("hypr"))
                .map(|dir| dir.join(".socket.sock"))
                .collect()
        } else if std::env::var_os("SWAYSOCK").is_some() && !crate::x11::native() {
            entries(&runtime)
                .filter(|entry| {
                    entry
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("sway-ipc.") && n.ends_with(".sock"))
                })
                .collect()
        } else {
            vec![]
        }
    })
    .with_context(|| format!("no unique compositor socket for {}", path.display()))?;
    socket.set_read_timeout(Some(timeout))?;
    socket.set_write_timeout(Some(timeout))?;
    Ok(socket)
}
