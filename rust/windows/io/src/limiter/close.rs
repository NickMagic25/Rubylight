//! Closes the RTSS this host started once no stream needs it, so it doesn't stay behind on the PC.
//!
//! One the user had running is never the host's ([`rtss::start`]), and one whose window somebody
//! opened is theirs from then on: the host starts it hidden, so only a person brings a window up.
//!
//! RTSS takes its library out of every program as it ends. A game that starts can crash from that
//! for as long as RTSS holds back from it, 15 s (#361). So RTSS stays while a game of the host's
//! runs, while a program draws with it, and until programs with a window have run for a minute.

use super::{ManagedProcess, State, rtss_op, rtss_processes, state};
use butterpollo_session::steam::Process;
use std::{
    collections::BTreeSet,
    sync::Mutex,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM},
    System::{
        Memory::{
            FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MapViewOfFile, OpenFileMappingW,
            UnmapViewOfFile, VirtualQuery,
        },
        SystemInformation::{GetSystemTimeAsFileTime, GetTickCount},
    },
    UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible},
};
use windows::core::{BOOL, w};

/// How long after the last stream, and how old every program with a window has to be. A device
/// that comes back within it finds RTSS warm.
const SETTLED: Duration = Duration::from_secs(60);
/// A program drew with RTSS if it did within this time: RTSS counts frames for a second each.
const DRAWS_WITHIN: u32 = 5_000;

/// Since when the last stream no longer needs the RTSS of this lease.
static LEFT: Mutex<Option<(u64, Instant)>> = Mutex::new(None);

/// Whether an RTSS this host started is still its own.
pub fn started_rtss() -> bool {
    state().lock().unwrap().process.is_some()
}

/// One look at it, once a second. `game`: a game this host started still runs.
pub fn follow_started_rtss(game: bool) {
    // Whoever holds it works on RTSS itself; the next look comes soon enough.
    let Ok(_op) = rtss_op().try_lock() else {
        return;
    };
    let shown = with_window();
    let busy = |process: &crate::process::Process| {
        game || draws(process.pid) || starting(&processes(), &shown, now())
    };
    follow(state(), &LEFT, Instant::now(), &shown, busy);
}

#[derive(Debug, PartialEq, Eq)]
enum Next {
    Keep,
    /// Somebody opened its window: it is theirs.
    Leave,
    Close,
}

/// `idle`: how long no stream has needed it, None while one does.
fn next(shown: bool, idle: Option<Duration>, busy: impl FnOnce() -> bool) -> Next {
    if shown {
        Next::Leave
    } else if idle.is_some_and(|idle| idle >= SETTLED) && !busy() {
        Next::Close
    } else {
        Next::Keep
    }
}

fn follow(
    shared: &Mutex<State>,
    left: &Mutex<Option<(u64, Instant)>>,
    now: Instant,
    shown: &BTreeSet<u32>,
    busy: impl FnOnce(&crate::process::Process) -> bool,
) {
    let (mut owned, idle) = {
        let mut state = shared.lock().unwrap();
        let mut left = left.lock().unwrap();
        // An RTSS that still has the stream's limit is asked for the user's first.
        let idle = (state.users == 0 && state.active == "none").then(|| {
            let since = match *left {
                Some((lease, since)) if lease == state.lease_gen => since,
                _ => now,
            };
            *left = Some((state.lease_gen, since));
            now.saturating_duration_since(since)
        });
        (state.process.take(), idle)
    };
    super::forget_exited(&mut owned);
    if let Some((_, process)) = &owned {
        match next(shown.contains(&process.pid), idle, || busy(process)) {
            Next::Keep => {}
            Next::Leave => match process.leave_children_running() {
                Ok(()) => {
                    tracing::info!(
                        pid = process.pid,
                        "RTSS's window was opened; Rubylight leaves it running"
                    );
                    owned = None;
                }
                Err(error) => {
                    tracing::debug!(%error, "RTSS could not be left running on its own")
                }
            },
            Next::Close => close(&mut owned),
        }
    }
    shared.lock().unwrap().process = owned;
}

/// Asks it to close, as its own menu does, so it takes its library out of other programs itself.
fn close(owned: &mut ManagedProcess) {
    let Some((_, process)) = owned.take() else {
        return;
    };
    rtss_processes::host_closes(process.pid);
    if let Err(error) = process.stop_graceful(Duration::from_secs(3)) {
        tracing::warn!(error = %format!("{error:#}"), "the RTSS started for the stream could not be closed");
    }
}

fn processes() -> Vec<Process> {
    crate::process::session_processes().unwrap_or_default()
}

/// 100 ns since 1601, as a process's start.
fn now() -> u64 {
    // SAFETY: no arguments; it returns the time by value.
    let time = unsafe { GetSystemTimeAsFileTime() };
    u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
}

/// Whether a program with a window started less than [`SETTLED`] ago. Without a list nobody knows.
fn starting(list: &[Process], shown: &BTreeSet<u32>, now: u64) -> bool {
    let settled = SETTLED.as_nanos() as u64 / 100;
    list.is_empty()
        || list
            .iter()
            .any(|p| shown.contains(&p.pid) && now.saturating_sub(p.started) < settled)
}

/// The programs that have a window up, also a minimised one.
fn with_window() -> BTreeSet<u32> {
    unsafe extern "system" fn visit(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: EnumWindows passes the set below, which outlives the enumeration.
        unsafe {
            if IsWindowVisible(window).as_bool() {
                let mut pid = 0;
                GetWindowThreadProcessId(window, Some(&mut pid));
                (*(found.0 as *mut BTreeSet<u32>)).insert(pid);
            }
        }
        true.into()
    }
    let mut found = BTreeSet::new();
    // SAFETY: `found` outlives the synchronous call that fills it through `visit`.
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&raw mut found as isize));
    }
    found
}

/// Whether a program other than RTSS (`rtss`) draws with RTSS in it, by the list RTSS shares with
/// other programs. A list that cannot be read counts as yes: RTSS then stays.
fn draws(rtss: u32) -> bool {
    // SAFETY: the mapping is only read, inside the size its own header names and Windows confirms,
    // and is unmapped and closed once.
    unsafe {
        let Ok(mapping) = OpenFileMappingW(FILE_MAP_READ.0, false, w!("RTSSSharedMemoryV2")) else {
            return true;
        };
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
        let mut region = MEMORY_BASIC_INFORMATION::default();
        let size = VirtualQuery(Some(view.Value), &mut region, size_of_val(&region));
        let draws = if view.Value.is_null() || size == 0 {
            true
        } else {
            let read = |at: usize| {
                (at + 4 <= region.RegionSize)
                    .then(|| view.Value.byte_add(at).cast::<u32>().read_unaligned())
            };
            listed_as_drawing(read, rtss, GetTickCount())
        };
        if !view.Value.is_null() {
            let _ = UnmapViewOfFile(view);
        }
        let _ = CloseHandle(mapping);
        draws
    }
}

/// [`draws`] of the list's 32-bit words. Its header has the signature, the version, and the size,
/// place and number of the programs' entries; an entry starts with the program's id.
fn listed_as_drawing(read: impl Fn(usize) -> Option<u32>, rtss: u32, now: u32) -> bool {
    /// Where an entry has the tick at which the program's latest second of frames ended.
    const LAST_FRAMES: usize = 272;
    let look = || {
        if read(0)? != u32::from_be_bytes(*b"RTSS") {
            return None;
        }
        let (size, first, count) = (read(8)? as usize, read(12)? as usize, read(16)? as usize);
        if size < LAST_FRAMES + 4 {
            return None;
        }
        for entry in 0..count {
            let at = first.checked_add(entry.checked_mul(size)?)?;
            let pid = read(at)?;
            let last = read(at.checked_add(LAST_FRAMES)?)?;
            if pid != 0 && pid != rtss && now.wrapping_sub(last) < DRAWS_WITHIN {
                return Some(true);
            }
        }
        Some(false)
    };
    look().unwrap_or(true)
}

#[cfg(test)]
mod tests;
