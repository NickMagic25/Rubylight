//! Ends the Steam Big Picture entry with Big Picture, while Steam itself stays open.
use super::{RunningApp, app_bool};
use butterpollo_session::{
    state::App,
    steam_big_picture::{
        OPEN_URI, command,
        entry::{Look, Watch, only_opens},
    },
};
use butterpollo_win_io::steam::interface::Interface;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(1);

/// Taken out of the app for a look, which reads Steam's log and asks for its windows.
pub(crate) struct BigPicture {
    /// Steam runs in the app's own Gamescope display, and only that one counts.
    #[cfg(target_os = "linux")]
    private: bool,
    steam: Interface,
    watch: Watch,
    next: Instant,
    closed: bool,
}

impl BigPicture {
    /// For an app that only opens Big Picture. In a private Gamescope display Steam is the
    /// app's own process, and closes with that display.
    pub(super) fn of(app: &App) -> Option<Self> {
        let private = app_bool(app, "gamescope", false) && app.cmd == OPEN_URI;
        (only_opens(app) || private).then(|| Self {
            #[cfg(target_os = "linux")]
            private,
            steam: Interface::default(),
            watch: Watch::default(),
            next: Instant::now(),
            closed: false,
        })
    }
}

/// What a look needs, so that it runs without the app held.
pub(crate) struct BigPictureLook {
    generation: String,
    state: BigPicture,
    games: Vec<(u32, u64)>,
    #[cfg(target_os = "linux")]
    group: Option<butterpollo_win_io::process::Group>,
}

impl BigPictureLook {
    pub(crate) fn look(self, now: Instant) -> Self {
        #[cfg(target_os = "linux")]
        let group = self.group.clone();
        self.look_with(now, |steam| {
            #[cfg(target_os = "linux")]
            return steam.look(group.as_ref());
            #[cfg(not(target_os = "linux"))]
            steam.look()
        })
    }
    pub(super) fn look_with(
        mut self,
        now: Instant,
        look: impl FnOnce(&mut Interface) -> Option<Look>,
    ) -> Self {
        if let Some(mut look) = look(&mut self.state.steam) {
            // Also a game Steam lost sight of.
            look.game |= self.games.iter().any(|&(pid, started)| {
                started != 0 && butterpollo_win_io::process::creation_time(pid) == started
            });
            self.state.closed = self.state.watch.closed(now, look);
        } else {
            self.state.watch.unsure();
        }
        self.state.next = now + EVERY;
        self
    }
}

impl RunningApp {
    pub(crate) fn big_picture_due(&mut self, now: Instant) -> Option<BigPictureLook> {
        #[cfg(target_os = "linux")]
        let group = self
            .child
            .as_ref()
            .filter(|child| child.is_gamescope())
            .map(super::Process::group);
        let state = self.big_picture.take_if(|state| {
            #[cfg(target_os = "linux")]
            if state.private && group.is_none() {
                return false;
            }
            now >= state.next
        })?;
        Some(BigPictureLook {
            generation: self.generation.clone(),
            state,
            games: self
                .foreign
                .iter()
                .map(|(&pid, &started)| (pid, started))
                .collect(),
            #[cfg(target_os = "linux")]
            group,
        })
    }
    pub(crate) fn big_picture_looked(&mut self, look: BigPictureLook) {
        if look.generation == self.generation {
            self.big_picture = Some(look.state);
        }
    }
    pub(super) fn big_picture_closed(&mut self) -> bool {
        if !self.big_picture.as_ref().is_some_and(|state| state.closed) {
            return false;
        }
        tracing::info!(app = %self.name, "Steam Big Picture was closed");
        // Its own undo would start Steam again after the player quit it.
        for prep in &mut self.undo {
            if command::closes(&prep.undo) {
                prep.undo.clear();
            }
        }
        true
    }
}
