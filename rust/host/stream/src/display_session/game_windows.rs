//! Keep a one-shot window snapshot with the game across virtual monitor removal.
use super::{Prepared, Ready};
use crate::state::{Launch, Shared};
use butterpollo_session::background::Rect;
use butterpollo_win_display::display;
use butterpollo_win_io::{
    input::{on_default_desktop, on_input_desktop},
    window_placement::{Displaced, Returned},
};
use std::{collections::BTreeSet, sync::Arc, time::Duration};

/// How often, and how many times, returned windows are looked at again: Windows
/// moves windows for about a quarter of a second after the displays changed.
const LOOK_EVERY: Duration = Duration::from_millis(100);
const LOOKS: u32 = 20;

fn target(output: &str) -> Option<Rect> {
    let monitor = display::monitors()
        .ok()?
        .into_iter()
        .find(|m| m.is_rubylight() && m.matches(output))?;
    let g = display::geometry(&monitor)?;
    Some(Rect {
        x: g.x,
        y: g.y,
        width: g.width.try_into().ok()?,
        height: g.height.try_into().ok()?,
    })
}

pub(super) fn remember(prepared: &Prepared) -> Option<()> {
    if !prepared.virtual_mode || prepared.joined {
        return None;
    }
    let identity = prepared.identity.as_ref()?;
    let h = prepared.host.upgrade()?;
    // A final lease can drop while another operation holds current_app.
    // Never block teardown on it or do desktop I/O under it.
    let generation = {
        let guard = h.current_app.try_lock().ok()?;
        let app = guard.as_ref()?;
        if app.background || !app.has_game_process() || app.display.as_ref() != Some(identity) {
            return None;
        }
        app.generation.clone()
    };
    let processes = crate::process::session_processes().ok()?;
    let pids = h
        .current_app
        .try_lock()
        .ok()?
        .as_ref()
        .filter(|a| a.generation == generation)?
        .window_processes_in(&processes)
        .ok()?;
    let source = target(&prepared.output)?;
    let windows = on_default_desktop(|| Displaced::capture(&pids, source))??;
    let mut guard = h.current_app.try_lock().ok()?;
    let app = guard
        .as_mut()
        .filter(|a| a.generation == generation && a.display.as_ref() == Some(identity))?;
    // Still there: this display goes before they were back on it.
    let windows = match app.displaced.take() {
        Some(earlier) => windows.with_earlier(earlier),
        None => windows,
    };
    app.displaced = Some(windows);
    Some(())
}

/// The windows of a game that Pause and play took out of `current_app`, where
/// [`remember`] looks, while its display is still there.
pub(crate) fn of_parked(pids: &BTreeSet<u32>, output: &str) -> Option<Displaced> {
    #[cfg(test)]
    if let Some(capture) = CAPTURE.take() {
        return capture(pids, output);
    }
    let source = on_input_desktop(|| target(output))?;
    on_default_desktop(|| Displaced::capture(pids, source))?
}

#[cfg(test)]
type Capture = Box<dyn FnOnce(&BTreeSet<u32>, &str) -> Option<Displaced>>;
#[cfg(test)]
thread_local! {
    /// Stands in for the desktop in the next [`of_parked`] on this thread.
    pub(crate) static CAPTURE: std::cell::Cell<Option<Capture>> = const { std::cell::Cell::new(None) };
}

/// The windows a running game's stream takes back, and the game's generation: only onto the
/// own virtual display of whoever plays it now, also of a device that took the game over.
pub(super) fn to_return(
    h: &Shared,
    launch: &Launch,
    display: &Ready,
) -> Option<(String, Displaced)> {
    if display.joined || display.identity.is_none() {
        return None;
    }
    let guard = h.current_app.lock().unwrap();
    let app = guard
        .as_ref()
        .filter(|a| a.id == launch.app_id && a.owner == launch.client.uuid && !a.background)?;
    let saved = app.displaced.as_ref()?;
    (saved.returning.strong_count() == 0).then(|| (app.generation.clone(), saved.clone()))
}

/// The display of a running game's stream stands: its windows come back to it. Any other display
/// leaves the list as it is.
pub(super) fn resume(h: &Shared, launch: &Launch, display: &Ready) -> Option<()> {
    let (generation, saved) = to_return(h, launch, display)?;
    let processes = crate::process::session_processes().ok()?;
    let pids = h
        .current_app
        .lock()
        .unwrap()
        .as_ref()
        .filter(|a| a.generation == generation)?
        .window_processes_in(&processes)
        .ok()?;
    let output = display.output();
    let target = on_input_desktop(|| target(&output))?;
    let returned = on_default_desktop(|| saved.restore(&pids, target))?;
    let looking = Arc::new(());
    {
        let mut guard = h.current_app.lock().unwrap();
        let app = guard.as_mut().filter(|a| a.generation == generation)?;
        if returned.is_empty() {
            app.displaced = None;
        } else if let Some(windows) = &mut app.displaced {
            windows.returning = Arc::downgrade(&looking);
        }
    }
    keep(h, launch, display, generation, returned, looking);
    Some(())
}

/// What the game and its stream are at one look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Now {
    Same,
    /// Something else holds the game just now; ask again at the next look.
    Busy,
    /// Another game, another player, or the stream's display is gone.
    Changed,
}

/// Look at the returned windows again for two seconds, beside the stream's
/// start: Windows can put them back on the PC's monitor while the displays settle.
/// Only then is their list done with: a display that goes earlier leaves it.
fn keep(
    h: &Shared,
    launch: &Launch,
    display: &Ready,
    generation: String,
    mut returned: Returned,
    looking: Arc<()>,
) {
    if returned.is_empty() {
        return;
    }
    let host = Arc::downgrade(h);
    // Without keeping the stream's display: it ends with its stream.
    let lease = Arc::downgrade(&display._state);
    let (owner, identity) = (launch.client.uuid.clone(), display.identity.clone());
    let output = display.output();
    let looks = std::thread::Builder::new()
        .name("returned-windows".into())
        .spawn(move || {
            let _looking = looking;
            let same = |app: &crate::process::RunningApp| {
                lease.strong_count() > 0
                    && app.generation == generation
                    && app.owner == owner
                    && !app.background
                    && app.display == identity
            };
            let stayed = look_again(
                || std::thread::sleep(LOOK_EVERY),
                || {
                    let Some(h) = host.upgrade() else {
                        return Now::Changed;
                    };
                    match h.try_current_app().as_deref() {
                        None => Now::Busy,
                        Some(Some(app)) if same(app) => Now::Same,
                        Some(_) => Now::Changed,
                    }
                },
                || {
                    // The display can be missing for a moment while they settle.
                    let Some(target) = on_input_desktop(|| target(&output)) else {
                        return true;
                    };
                    on_default_desktop(|| {
                        returned.look(target);
                        !returned.is_empty()
                    })
                    .unwrap_or(true)
                },
            );
            if stayed
                && let Some(h) = host.upgrade()
                && let Some(app) = h.current_app.lock().unwrap().as_mut().filter(|a| same(a))
            {
                app.displaced = None;
            }
        });
    if let Err(error) = looks {
        tracing::warn!(%error, "returned game windows are not looked at again");
    }
}

/// `look` says whether a window is left to look at. False once the game or its stream changed.
fn look_again(
    mut pause: impl FnMut(),
    mut now: impl FnMut() -> Now,
    mut look: impl FnMut() -> bool,
) -> bool {
    for _ in 0..LOOKS {
        pause();
        match now() {
            Now::Busy => continue,
            Now::Changed => return false,
            Now::Same => {}
        }
        if !look() {
            break;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn looks(now: impl FnMut() -> Now, left: impl Fn(u32) -> bool) -> (u32, u32, bool) {
        let (mut pauses, mut looks) = (0, 0);
        let stayed = look_again(
            || pauses += 1,
            now,
            || {
                looks += 1;
                left(looks)
            },
        );
        (pauses, looks, stayed)
    }

    #[test]
    fn returned_windows_are_looked_at_for_two_seconds_and_no_longer() {
        assert_eq!(looks(|| Now::Same, |_| true), (LOOKS, LOOKS, true));
        assert_eq!(LOOK_EVERY * LOOKS, Duration::from_secs(2));
    }

    #[test]
    fn nothing_is_moved_once_the_game_or_its_stream_changed() {
        let mut states = [Now::Same, Now::Busy, Now::Same, Now::Changed].into_iter();
        assert_eq!(looks(|| states.next().unwrap(), |_| true), (4, 2, false));
        assert_eq!(looks(|| Now::Changed, |_| true), (1, 0, false));
    }

    #[test]
    fn looking_ends_with_the_last_window() {
        assert_eq!(looks(|| Now::Same, |n| n < 3), (3, 3, true));
    }
}
