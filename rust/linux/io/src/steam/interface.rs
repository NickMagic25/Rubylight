//! Which of its two interfaces Steam shows: Big Picture or the desktop client.
//!
//! More than one Steam may run: on the desktop, in private Gamescope displays with a home of
//! their own, and in a sandbox (Flatpak) that sees other folders and display numbers than this
//! host. So its log and display are the ones its own process has. Where they, or which Steam it
//! is, aren't known for sure, a look says nothing, and the stream doesn't end by itself.
use crate::process::{creation_time, environment_of, session_processes};
use anyhow::Result;
use butterpollo_session::{
    steam::Process,
    steam_big_picture::entry::{Log, Look, Windows},
};
use rubylight_linux_desktop::windows::x11_owner;
use std::{
    ffi::OsStr,
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt},
    },
    path::{Path, PathBuf},
};
use x11rb::{
    connection::Connection,
    protocol::xproto::{AtomEnum, ConnectionExt, MapState},
    rust_connection::RustConnection,
};

const SOCKETS: &str = "tmp/.X11-unix";

/// The client's process with its creation time.
#[derive(Clone, Debug, PartialEq)]
struct Client {
    process: (u32, u64),
    /// Its folder for logs, by way of its process.
    logs: PathBuf,
    /// The X display it draws on, as this host reaches it.
    display: u32,
}

#[derive(Default)]
pub struct Interface {
    log: Log,
    /// Not yet told to the one who asks.
    cut: bool,
    windows: Windows,
    /// Steam is an X11 program on every desktop. It may run on a display of its own.
    display: Option<(u32, RustConnection)>,
}

/// The clients among `processes`, none for one that can't be looked at. Outside is none while a
/// process doesn't say what it is. `steam` is also the name of the script around the client, and
/// of what it forks.
fn clients(processes: &[Process]) -> Option<Vec<Option<Client>>> {
    let mut found = Vec::new();
    for process in processes.iter().filter(|process| process.name == "steam") {
        match std::fs::read_link(format!("/proc/{}/exe", process.pid)) {
            Ok(program) => {
                let program = installed(program);
                if program.ends_with("steam") {
                    found.push((process, program));
                }
            }
            Err(_) if creation_time(process.pid) != process.started => {}
            Err(_) => return None,
        }
    }
    let ids: Vec<u32> = found.iter().map(|(process, _)| process.pid).collect();
    found.retain(|(process, _)| !below(process, &ids, processes));
    Some(
        found
            .into_iter()
            .map(|(process, program)| known(process, &program, Path::new("/")))
            .collect(),
    )
}
/// Whether one of `ids` started `process`, also by way of others: the client starts itself once
/// more in a container it brings.
fn below(process: &Process, ids: &[u32], processes: &[Process]) -> bool {
    let parent = |process: &&Process| processes.iter().find(|p| p.pid == process.parent);
    std::iter::successors(Some(process), parent)
        // An id that was given out again could make this a ring.
        .take(processes.len())
        .any(|process| ids.contains(&process.parent))
}
fn known(process: &Process, program: &Path, host: &Path) -> Option<Client> {
    let root = PathBuf::from(format!("/proc/{}/root", process.pid));
    // <Steam>/ubuntu12_32/steam, as the process itself sees it.
    let steam = program.ancestors().nth(2)?.strip_prefix("/").ok()?;
    let logs = root.join(steam).join("logs");
    // A link would lead out of its sandbox.
    logs.symlink_metadata().ok()?.is_dir().then_some(())?;
    let display = environment_of(process.pid, "DISPLAY")?;
    Some(Client {
        process: (process.pid, process.started),
        logs,
        display: display_of(&root, &display, host)?,
    })
}

/// Where a program was installed that an update has replaced while it runs.
fn installed(program: PathBuf) -> PathBuf {
    match program.as_os_str().as_bytes().strip_suffix(b" (deleted)") {
        Some(path) => PathBuf::from(OsStr::from_bytes(path)),
        None => program,
    }
}

/// The number of a local display's name, such as `:0`.
fn number(display: &str) -> Option<u32> {
    let local = display.strip_prefix("unix").unwrap_or(display);
    local.strip_prefix(':')?.split('.').next()?.parse().ok()
}
/// The number under which `host` has the display that is called `display` in `root`. A sandbox
/// has the same socket, under a number of its own.
fn display_of(root: &Path, display: &str, host: &Path) -> Option<u32> {
    let socket = |path: PathBuf| {
        let meta = std::fs::metadata(path).ok()?;
        meta.file_type()
            .is_socket()
            .then_some((meta.dev(), meta.ino()))
    };
    let number = number(display)?;
    let theirs = socket(root.join(SOCKETS).join(format!("X{number}")))?;
    std::fs::read_dir(host.join(SOCKETS))
        .ok()?
        .flatten()
        .filter(|entry| socket(entry.path()) == Some(theirs))
        .find_map(|entry| entry.file_name().to_str()?.strip_prefix('X')?.parse().ok())
}

/// The one Steam a stream shows: the only one of a private display, or the one on the desktop's
/// display. Outside is none, inside is none that runs.
fn the_one(
    clients: Vec<Option<Client>>,
    private: bool,
    desktop: impl FnOnce() -> Option<u32>,
) -> Option<Option<Client>> {
    if clients.is_empty() {
        return Some(None);
    }
    let mut clients: Vec<Client> = clients.into_iter().collect::<Option<_>>()?;
    if !private {
        let desktop = desktop()?;
        clients.retain(|client| client.display == desktop);
    }
    let one = clients.pop();
    clients.is_empty().then_some(one)
}

/// Steam starts every game, its own or not, below a `reaper` that ends with the game's last
/// process. Unlike the ids in Steam's log it is also right for the Flatpak one.
fn plays(processes: &[Process]) -> bool {
    processes.iter().any(|process| {
        process.name == "reaper"
            && std::fs::read(format!("/proc/{}/cmdline", process.pid))
                .is_ok_and(|line| line.split(|b| *b == 0).any(|arg| arg == b"SteamLaunch"))
    })
}

/// Whether `window` is one of Steam's that is there for the player: shown, or minimised. A
/// closed one is destroyed or withdrawn. X gives its id to another program's window at some time.
fn shown(x: &RustConnection, window: Option<u64>, processes: &[Process]) -> Result<bool> {
    let Some(window) = window.and_then(|id| u32::try_from(id).ok()) else {
        return Ok(false);
    };
    let state = x.intern_atom(false, b"WM_STATE")?.reply()?.atom;
    let attributes = x.get_window_attributes(window)?;
    let state = x.get_property(false, window, state, AtomEnum::ANY, 0, 1)?;
    x.flush()?;
    let attributes = match attributes.reply() {
        Ok(attributes) => attributes,
        Err(x11rb::errors::ReplyError::X11Error(_)) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let managed = state
        .reply()
        .ok()
        .and_then(|state| state.value32()?.next())
        .is_some_and(|state| state != 0);
    if attributes.map_state != MapState::VIEWABLE && !managed {
        return Ok(false);
    }
    let owner = x11_owner(x, window);
    // An answer to this one tells a window that just went from a display that did.
    x.get_input_focus()?.reply()?;
    Ok(owner.is_ok_and(|owner| {
        processes
            .iter()
            .any(|process| process.pid == owner && process.name == "steamwebhelper")
    }))
}

impl Interface {
    /// What Steam shows now, looked for among `ours` in a private display, and else on the
    /// desktop. None while that isn't known for sure.
    pub fn look(&mut self, ours: Option<&crate::process::Group>) -> Option<Look> {
        let mut processes = session_processes().ok()?;
        if let Some(group) = ours {
            let members = group.members_in(&processes);
            processes.retain(|process| members.contains(&process.pid));
        }
        let desktop = || {
            let display = std::env::var("DISPLAY").ok()?;
            display_of(Path::new("/"), &display, Path::new("/"))
        };
        let Some(client) = the_one(clients(&processes)?, ours.is_some(), desktop)? else {
            return Some(Look {
                game: plays(&processes),
                ..Look::default()
            });
        };
        // Another Steam's log shows as cut.
        let news = self.log.next("webhelper", |name| {
            std::fs::File::open(client.logs.join(name)).ok()
        })?;
        self.cut |= news.cut;
        self.windows.read(&news);
        if self.display.as_ref().map(|(number, _)| *number) != Some(client.display) {
            self.display = None;
            let (x, _) = x11rb::connect(Some(&format!(":{}", client.display))).ok()?;
            self.display = Some((client.display, x));
        }
        let (_, x) = self.display.as_ref()?;
        let shown = |window| shown(x, window, &processes);
        let look = shown(self.windows.big_picture)
            .and_then(|big_picture| Ok((big_picture, shown(self.windows.desktop)?)));
        let Ok((big_picture, desktop)) = look else {
            self.display = None;
            return None;
        };
        Some(Look {
            client: Some(client.process),
            big_picture,
            desktop,
            game: plays(&processes),
            cut: std::mem::take(&mut self.cut),
        })
    }
}

#[cfg(test)]
mod tests;
