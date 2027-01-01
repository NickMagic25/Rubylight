//! Which of its two interfaces Steam shows: Big Picture or the desktop client.
use crate::process::{image_path, session_processes};
use butterpollo_session::{
    steam::Process,
    steam_big_picture::entry::{Games, Log, Look, Windows},
};
use std::path::PathBuf;
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindowVisible},
};

#[derive(Default)]
pub struct Interface {
    logs: PathBuf,
    client: Option<(u32, u64)>,
    log: Log,
    windows: Windows,
    game_log: Log,
    games: Games,
}

/// Whether `window` is one of Steam's that is there for the player, minimised or behind a game
/// too. Windows gives a handle to another window at some time after its own is gone.
fn shown(window: Option<u64>, processes: &[Process]) -> bool {
    let Some(window) = window.map(|handle| HWND(handle as usize as *mut _)) else {
        return false;
    };
    let mut pid = 0;
    // SAFETY: both calls take any value for a handle and fail for one that is no window.
    let visible = unsafe {
        GetWindowThreadProcessId(window, Some(&mut pid));
        IsWindowVisible(window).as_bool()
    };
    visible
        && processes
            .iter()
            .any(|p| p.pid == pid && p.name.eq_ignore_ascii_case("steamwebhelper.exe"))
}

impl Interface {
    /// What Steam shows now. None while Windows does not say, as during a UAC prompt or on the
    /// lock screen.
    pub fn look(&mut self) -> Option<Look> {
        if !crate::input::on_players_desktop() {
            return None;
        }
        let processes = session_processes().ok()?;
        let client = processes
            .iter()
            .filter(|process| process.name.eq_ignore_ascii_case("steam.exe"))
            .min_by_key(|process| process.started)
            .map(|process| (process.pid, process.started));
        if let Some(client) = client.filter(|_| client != self.client) {
            // Another Steam's logs show as cut.
            self.logs = PathBuf::from(image_path(client.0)?).parent()?.join("logs");
            self.client = Some(client);
        }
        let logs = &self.logs;
        // The folder belongs to the user, who must not lead the service to a file of its own.
        let open = |name: &str| {
            super::as_session_user_strict(|| super::open_local_plain_file(&logs.join(name)))?
                .map(|(file, _)| file)
        };
        let games = self.game_log.next("gameprocess_log", open)?;
        self.games.read(&games);
        let windows = self.log.next("webhelper", open)?;
        self.windows.read(&windows);
        Some(Look {
            client,
            big_picture: client.is_some() && shown(self.windows.big_picture, &processes),
            desktop: client.is_some() && shown(self.windows.desktop, &processes),
            cut: windows.cut,
            game: self.games.running(&processes)
                || client.is_some() && super::account::names_a_game(),
        })
    }
}
