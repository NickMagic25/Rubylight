//! Tests for closing the RTSS this host started.
use super::*;
use std::{ffi::OsString, path::PathBuf};

const RTSS: u32 = 4321;

#[test]
fn it_closes_a_minute_after_the_last_stream_unless_something_needs_it() {
    let after = |seconds| Some(Duration::from_secs(seconds));
    let free = || false;
    assert_eq!(next(false, None, free), Next::Keep, "a stream needs it");
    assert_eq!(next(false, after(59), free), Next::Keep);
    assert_eq!(next(false, after(60), free), Next::Close);
    assert_eq!(next(false, after(3600), || true), Next::Keep);
    // Whoever opens its window keeps it, during a stream as well.
    assert_eq!(next(true, None, free), Next::Leave);
    assert_eq!(next(true, after(3600), free), Next::Leave);
}

#[test]
fn a_program_that_has_just_opened_its_window_keeps_it() {
    let second = 10_000_000;
    let now = 1_000_000 * second;
    let process = |pid, age: u64| Process {
        pid,
        parent: 4,
        started: now - age * second,
        name: "program.exe".into(),
    };
    let list = [process(10, 5), process(20, 59), process(30, 61)];
    let starts = |shown: &[u32]| starting(&list, &shown.iter().copied().collect(), now);
    assert!(starts(&[20, 30]));
    assert!(!starts(&[30]), "10 and 20 have no window");
    assert!(!starts(&[]));
    assert!(starting(&[], &BTreeSet::new(), now), "nobody knows");
}

/// RTSS's shared list with two entries, for (pid, the tick of its last frames) each.
fn list(entries: &[(u32, u32)]) -> Vec<u32> {
    const SIZE: usize = 300;
    let mut words = vec![0u32; 8];
    // As the bytes S S T R.
    words[..5].copy_from_slice(&[0x5254_5353, 0x0002_0015, SIZE as u32, 32, 2]);
    for &(pid, last) in entries {
        let mut entry = vec![0u32; SIZE / 4];
        entry[0] = pid;
        entry[272 / 4] = last;
        words.extend(entry);
    }
    words
}

#[test]
fn a_program_that_draws_with_rtss_is_read_from_its_list() {
    let draws = |words: &[u32], now| listed_as_drawing(|at| words.get(at / 4).copied(), RTSS, now);
    assert!(draws(&list(&[(0, 0), (77, 10_000)]), 11_000));
    assert!(!draws(&list(&[(0, 0), (77, 10_000)]), 15_000), "it stopped");
    assert!(!draws(&list(&[(0, 9_999), (RTSS, 10_000)]), 10_000));
    assert!(
        draws(&list(&[(0, 0), (77, u32::MAX - 10)]), 100),
        "the tick starts over"
    );
    // What cannot be read counts as drawing.
    assert!(
        draws(&list(&[(0, 0)]), 11_000),
        "the second entry is missing"
    );
    assert!(draws(&[0; 200], 11_000), "no RTSS wrote this");
    let mut endless = list(&[(0, 0), (0, 0)]);
    (endless[2], endless[4]) = (0, u32::MAX);
    assert!(draws(&endless, 11_000));
}

fn ping() -> crate::process::Process {
    crate::process::Process::spawn(
        &PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/ping.exe"),
        &["-n", "60", "127.0.0.1"].map(OsString::from),
        None,
        crate::process::Target::User {
            elevated: crate::process::elevated().unwrap(),
        },
        &Default::default(),
        true,
    )
    .unwrap()
}

fn lives(pid: u32) -> bool {
    let all = crate::process::processes().unwrap();
    all.iter().any(|process| process.pid == pid)
}
/// Windows may still list a process for a moment after its end.
fn ends(pid: u32) -> bool {
    let until = Instant::now() + Duration::from_secs(10);
    while lives(pid) {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}
fn end(pid: u32) {
    let pid = pid.to_string();
    let ended = std::process::Command::new("taskkill")
        .args(["/F", "/PID", &pid])
        .output()
        .unwrap();
    assert!(ended.status.success(), "{ended:?}");
}

struct Host {
    state: Mutex<State>,
    left: Mutex<Option<(u64, Instant)>>,
    start: Instant,
}
impl Host {
    /// A stream runs, for which the host started `process`.
    fn streams(process: crate::process::Process) -> Self {
        Self {
            state: Mutex::new(State {
                users: 1,
                active: "rtss".into(),
                process: Some((PathBuf::from("rtss"), process)),
                ..Default::default()
            }),
            left: Mutex::new(None),
            start: Instant::now(),
        }
    }
    fn set(&self, users: usize, active: &str) {
        let mut state = self.state.lock().unwrap();
        (state.users, state.active) = (users, active.into());
        state.lease_gen += 1;
    }
    /// Whether RTSS is still the host's after a look `seconds` after the start.
    fn looks(&self, seconds: u64, shown: &[u32], busy: bool) -> bool {
        let now = self.start + Duration::from_secs(seconds);
        let shown = shown.iter().copied().collect();
        follow(&self.state, &self.left, now, &shown, |_| busy);
        self.state.lock().unwrap().process.is_some()
    }
}

#[test]
fn it_waits_for_the_users_limit_and_starts_over_with_each_stream() {
    let process = ping();
    let pid = process.pid;
    let host = Host::streams(process);
    assert!(host.looks(1000, &[], false), "a stream runs");
    // RTSS did not confirm the user's limit yet: the retry still needs it.
    host.set(0, "rtss");
    assert!(host.looks(2000, &[], false));
    assert!(host.looks(2100, &[], false));
    host.set(0, "none");
    assert!(host.looks(3000, &[], false));
    assert!(host.looks(3050, &[], false));
    // The device comes back and leaves again.
    host.set(1, "rtss");
    assert!(host.looks(3070, &[], false));
    host.set(0, "none");
    assert!(host.looks(3080, &[], false));
    assert!(host.looks(3139, &[], false));
    assert!(host.looks(3141, &[], true), "a game runs");
    assert!(lives(pid));
    assert!(!host.looks(3142, &[], false));
    assert!(ends(pid));
}

#[test]
fn one_whose_window_was_opened_is_the_users_and_outlives_the_host() {
    let process = ping();
    let pid = process.pid;
    let host = Host::streams(process);
    assert!(host.looks(1, &[1], false), "another program's window");
    assert!(!host.looks(2, &[1, pid], false));
    host.set(0, "none");
    assert!(!host.looks(500, &[], false));
    drop(host);
    assert!(lives(pid));
    end(pid);
}

#[test]
fn one_that_the_user_closed_is_forgotten() {
    let process = ping();
    end(process.pid);
    process.wait(Duration::from_secs(5)).unwrap();
    let host = Host::streams(process);
    assert!(!host.looks(1, &[], false));
}

/// With the RTSS installed on this PC, which must not run: it starts hidden, is closed with all it
/// started, and stays once its window is up. `RTSS_DRAWS`: a program that draws, to be seen.
#[test]
#[ignore = "starts and closes the installed RTSS"]
fn the_installed_rtss_starts_hidden_and_closes_with_what_it_started() {
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SW_HIDE, SW_SHOWNA, ShowWindow};
    let root = crate::rtss::root(&butterpollo_config::config::Config::parse("").unwrap());
    assert!(!crate::rtss::look_for(&root).unwrap(), "RTSS runs already");
    let rtss = || -> BTreeSet<u32> {
        let all = crate::process::processes().unwrap();
        let rtss = |p: &&Process| p.name.to_ascii_lowercase().starts_with("rtss");
        all.iter().filter(rtss).map(|p| p.pid).collect()
    };
    let before = rtss();
    let up = || with_window().into_iter().collect::<Vec<_>>();
    let start = || {
        // As `rtss::start` does; it may need the administrator, whom only the service can name.
        let process = crate::process::Process::spawn(
            &crate::rtss::executable(&root).unwrap(),
            &[],
            Some(&root),
            crate::process::Target::User {
                elevated: crate::process::elevated().unwrap(),
            },
            &Default::default(),
            true,
        )
        .unwrap();
        for _ in 0..30 {
            assert!(!with_window().contains(&process.pid), "it starts hidden");
            std::thread::sleep(Duration::from_millis(100));
        }
        process
    };

    let process = start();
    let pid = process.pid;
    println!("started with {:?}, before {before:?}", rtss());
    println!("draws, desktop alone: {}", draws(pid));
    if let Some(program) = std::env::var_os("RTSS_DRAWS") {
        let mut program = std::process::Command::new(program).spawn().unwrap();
        std::thread::sleep(Duration::from_secs(8));
        let drew = draws(pid);
        let young = starting(&processes(), &with_window(), now());
        program.kill().unwrap();
        program.wait().unwrap();
        println!("draws, with a program: {drew}, a young window: {young}");
        std::thread::sleep(Duration::from_secs(7));
        println!("draws, after it ended: {}", draws(pid));
        assert!(drew);
    }
    let host = Host::streams(process);
    host.set(0, "none");
    assert!(host.looks(0, &up(), false));
    let began = Instant::now();
    assert!(!host.looks(60, &up(), false));
    println!("closed in {:?}", began.elapsed());
    assert_eq!(rtss(), before);

    let process = start();
    let pid = process.pid;
    let host = Host::streams(process);
    // SAFETY: shows and hides the window of the RTSS started above.
    unsafe {
        let window = FindWindowW(None, w!("RTSS")).unwrap();
        let _ = ShowWindow(window, SW_SHOWNA);
        assert!(!host.looks(1, &up(), false));
        let _ = ShowWindow(window, SW_HIDE);
    }
    drop(host);
    assert!(lives(pid), "it stays without the host");
    end(pid);
    for loader in rtss().difference(&before) {
        end(*loader);
    }
}
