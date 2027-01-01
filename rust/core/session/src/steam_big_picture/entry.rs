//! The library's Steam Big Picture entry ends when the player closes Big Picture.
//!
//! Steam itself keeps running, so its process says nothing. Its interface does: Steam writes
//! every window it opens to `logs/webhelper.txt`, under a name that is the same in every
//! language (`SP BPM_uid0` is Big Picture, `SP Desktop_uid0` the desktop client), with the
//! window's handle. It writes nothing when a window goes, so the host asks the desktop whether
//! that handle still is one. A window behind a game or minimised still exists. MoonDeck Buddy
//! tells the two interfaces apart by the same names (see NOTICE).
use super::command;
use crate::{state::App, steam::Process};
use std::time::{Duration, Instant};

/// How long Big Picture stays away before it counts as closed, once Steam's desktop window is
/// there instead.
const CLOSED: Duration = Duration::from_secs(3);
/// The same with neither window: Steam went to the tray, or quits, or restarts for an update.
const AWAY: Duration = Duration::from_secs(20);

/// Whether the entry only opens Big Picture, in a Steam that is none of the app's own processes.
/// Ending any other entry would close Steam with it.
pub fn only_opens(app: &App) -> bool {
    let mut detached = app
        .extra
        .get("detached")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .filter(|command| !command.trim().is_empty())
        .peekable();
    app.cmd.trim().is_empty() && detached.peek().is_some() && detached.all(command::opens)
}

/// The handles of the newest window of each interface, as Steam's log names them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Windows {
    pub big_picture: Option<u64>,
    pub desktop: Option<u64>,
}
impl Windows {
    /// Takes the next lines of `webhelper.txt`.
    pub fn read(&mut self, log: &News) {
        if log.cut {
            // A newer window may be missing, and an old handle may belong to another one.
            *self = Self::default();
        }
        for line in log.text.lines() {
            // [2026-12-11 13:55:28] SP BPM_uid0: Created window: size: 1280,800 ... window: 0x2068A
            let Some((name, created)) = line.split_once(": Created window: ") else {
                continue;
            };
            let Some(handle) = created
                .rsplit_once(" window: ")
                .and_then(|(_, h)| u64::from_str_radix(h.trim().trim_start_matches("0x"), 16).ok())
                .filter(|handle| *handle != 0)
            else {
                continue;
            };
            // A handle comes back for another window, on X11 already at Steam's next start.
            for slot in [&mut self.big_picture, &mut self.desktop] {
                slot.take_if(|old| *old == handle);
            }
            if name.contains("] SP BPM_uid") {
                self.big_picture = Some(handle);
            } else if name.contains("] SP Desktop_uid") {
                self.desktop = Some(handle);
            }
        }
    }
}

/// Reads on in a log that Steam appends to, and renames to `….previous.txt` when it is full.
#[derive(Debug, Default)]
pub struct Log {
    begun: bool,
    at: u64,
    /// The bytes right before `at`. A file that has others there, or ends earlier, is another one.
    last: Vec<u8>,
}
/// What came to a log since the last call.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct News {
    /// The whole lines.
    pub text: String,
    /// Lines before them are lost, because the log was cut or is another one.
    pub cut: bool,
}
impl Log {
    /// None while the log can't be read, which says nothing. `open` opens a log by its name.
    pub fn next(
        &mut self,
        name: &str,
        open: impl Fn(&str) -> Option<std::fs::File>,
    ) -> Option<News> {
        let Some(mut file) = open(&format!("{name}.txt")) else {
            // Steam writes it with its first window, and it is away for a moment while renamed.
            return (!self.begun).then(News::default);
        };
        let (mut text, mut cut) = (Vec::new(), false);
        if !self.begun || !self.continues_in(&mut file) {
            let mut full = open(&format!("{name}.previous.txt"));
            if self.begun {
                full = full.and_then(|mut full| self.continues_in(&mut full).then_some(full));
            }
            let read = full.map(|full| self.append(full, &mut text));
            cut = self.begun && read != Some(true);
            *self = Self {
                begun: true,
                ..Self::default()
            };
        }
        if !self.append(file, &mut text) {
            cut = true;
        }
        Some(News {
            text: String::from_utf8_lossy(&text).into_owned(),
            cut,
        })
    }
    fn continues_in(&self, file: &mut std::fs::File) -> bool {
        use std::io::{Read, Seek, SeekFrom};
        let mut there = vec![0; self.last.len()];
        file.seek(SeekFrom::Start(self.at - self.last.len() as u64))
            .and_then(|_| file.read_exact(&mut there))
            .is_ok_and(|()| there == self.last)
    }
    /// Adds the lines from `at` on, and says whether these are all.
    fn append(&mut self, mut file: std::fs::File, text: &mut Vec<u8>) -> bool {
        use std::io::{Read, Seek, SeekFrom};
        // Steam starts a new file at 8 MB.
        const LIMIT: u64 = 32 << 20;
        const LAST: usize = 256;
        let had = text.len();
        let read = file
            .seek(SeekFrom::Start(self.at))
            .and_then(|_| file.take(LIMIT).read_to_end(text));
        // The rest of a line that is being written comes with the next call.
        let whole = match read {
            Ok(_) => text[had..].iter().rposition(|b| *b == b'\n'),
            Err(_) => None,
        };
        text.truncate(had + whole.map_or(0, |end| end + 1));
        let new = &text[had..];
        self.at += new.len() as u64;
        self.last
            .extend_from_slice(&new[new.len().saturating_sub(LAST)..]);
        self.last.drain(..self.last.len().saturating_sub(LAST));
        read.is_ok_and(|length| (length as u64) < LIMIT)
    }
}

/// The processes Steam counts as a running game, from `logs/gameprocess_log.txt`: its own
/// answer, also for games that are not Steam's.
#[derive(Clone, Debug, Default)]
pub struct Games {
    programs: std::collections::BTreeMap<u32, String>,
    /// The log was cut, so Steam may have started a game that isn't known here.
    unsure: bool,
}
impl Games {
    pub fn read(&mut self, log: &News) {
        self.unsure |= log.cut;
        for line in log.text.lines() {
            let number = |after: &str| -> Option<u32> {
                let (_, rest) = line.split_once(after)?;
                let end = rest
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(rest.len());
                rest[..end].parse().ok()
            };
            // AppID 570 adding PID 21732 as a tracked process ""E:\...\game.exe" -novid"
            if let Some(pid) = number(" adding PID ") {
                self.programs.insert(pid, line.to_ascii_lowercase());
            } else if (line.contains(" no longer ") || line.contains(" going away"))
                && let Some(pid) = number(" PID ")
            {
                self.programs.remove(&pid);
            }
        }
    }
    /// Whether one of them still runs, or may. After a crash Steam never takes its games off the list,
    /// so the id must still belong to the program the line names.
    pub fn running(&self, processes: &[Process]) -> bool {
        self.unsure
            || processes.iter().any(|process| {
                self.programs
                    .get(&process.pid)
                    .is_some_and(|line| line.contains(&process.name.to_ascii_lowercase()))
            })
    }
}

/// Steam at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    /// The client's process and its creation time.
    pub client: Option<(u32, u64)>,
    pub big_picture: bool,
    pub desktop: bool,
    /// A game runs that Steam started.
    pub game: bool,
    /// Lines of Steam's log are lost: Big Picture may be open without being known.
    pub cut: bool,
}

/// Whether the player is done with Big Picture.
#[derive(Clone, Copy, Debug, Default)]
pub struct Watch {
    /// The client that showed Big Picture last. Nothing ends before it was seen.
    seen: Option<(u32, u64)>,
    away: Option<Instant>,
}
impl Watch {
    /// Whether Big Picture was closed for good, as far as `look` tells at `now`.
    pub fn closed(&mut self, now: Instant, look: Look) -> bool {
        if look.cut {
            // Ending a stream that still plays is worse than one that stays.
            *self = Self::default();
        }
        if look.big_picture {
            self.seen = look.client.or(self.seen);
        }
        let Some(seen) = self.seen else {
            return false;
        };
        // An updated client that has no window yet still starts: it may bring Big Picture back.
        let starting = !look.desktop && look.client.is_some_and(|client| client != seen);
        if look.big_picture || look.game || starting {
            self.away = None;
            return false;
        }
        let patience = if look.desktop && look.client.is_some() {
            CLOSED
        } else {
            AWAY
        };
        now.saturating_duration_since(*self.away.get_or_insert(now)) >= patience
    }
    /// A look that found nothing out: Big Picture may have been there.
    pub fn unsure(&mut self) {
        self.away = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CLIENT: Option<(u32, u64)> = Some((10, 100));

    /// Feeds one look a second and says after how many the entry ended.
    fn ends(looks: &[(u64, Look)]) -> Option<u64> {
        let start = Instant::now();
        let mut watch = Watch::default();
        let mut second = 0;
        for &(seconds, look) in looks {
            for _ in 0..seconds {
                if watch.closed(start + Duration::from_secs(second), look) {
                    return Some(second);
                }
                second += 1;
            }
        }
        None
    }
    fn open() -> Look {
        Look {
            client: CLIENT,
            big_picture: true,
            ..Look::default()
        }
    }
    fn desktop() -> Look {
        Look {
            client: CLIENT,
            desktop: true,
            ..Look::default()
        }
    }

    #[test]
    fn closing_big_picture_ends_the_entry_and_only_after_it_was_open() {
        assert_eq!(ends(&[(5, open()), (60, desktop())]), Some(8));
        // Steam still opens, or the player signs in first.
        assert_eq!(ends(&[(600, desktop())]), None);
        assert_eq!(ends(&[(600, Look::default())]), None);
        // A glitch of the window list is no close.
        assert_eq!(ends(&[(5, open()), (2, desktop()), (600, open())]), None);
    }

    #[test]
    fn a_game_keeps_the_stream_until_it_ends_too() {
        let game = Look {
            game: true,
            ..desktop()
        };
        assert_eq!(ends(&[(5, open()), (3600, game)]), None);
        assert_eq!(
            ends(&[(5, open()), (3600, game), (60, desktop())]),
            Some(3608)
        );
    }

    #[test]
    fn a_steam_that_updates_itself_may_come_back_with_big_picture() {
        let gone = Look::default();
        let starting = Look {
            client: Some((20, 200)),
            ..Look::default()
        };
        let back = Look {
            big_picture: true,
            ..starting
        };
        let on_the_desktop = Look {
            desktop: true,
            ..starting
        };
        // Its windows go first, then the client, and the next one takes its time.
        assert_eq!(
            ends(&[(5, open()), (8, gone), (300, starting), (600, back)]),
            None
        );
        assert_eq!(
            ends(&[
                (5, open()),
                (8, gone),
                (300, starting),
                (60, on_the_desktop)
            ]),
            Some(316)
        );
        // Steam was quit from Big Picture's own menu, or stays in the tray without a window.
        assert_eq!(ends(&[(5, open()), (60, gone)]), Some(25));
        let tray = Look {
            client: CLIENT,
            ..Look::default()
        };
        assert_eq!(ends(&[(5, open()), (60, tray)]), Some(25));
    }

    #[test]
    fn the_newest_window_of_each_interface_is_read_from_steams_log() {
        let mut windows = Windows::default();
        windows.read(&news(
            "[2026-12-11 13:50:00] SP Desktop_uid0: Created window: size: 1010,600 pos: 1,2 mode: System window: 00000000006E0AFE\r\n\
             [2026-12-11 13:55:28] SP Shared JS Context-'SharedJSCo': CreatingPopup name:SP BPM_uid0 browser:65536\r\n\
             [2026-12-11 13:55:28] SP BPM_uid0: Created window: size: 1280,800 pos: 3,4 mode: System window: 000000000002068A\r\n\
             [2026-12-11 13:55:28] SP BPM_uid0-'Big-Pictur': WasHidden 0: (0, 0) 1280x800\r\n\
             [2026-12-11 13:55:29] contextmenu_14_uid0: Created window: size: 2,1 pos: 5,6 mode: System window: 00000000000A0578\r\n",
        ));
        assert_eq!(windows.big_picture, Some(0x2068a));
        assert_eq!(windows.desktop, Some(0x6e_0afe));
        // On Linux it is an X window. The sign-in window is neither interface.
        windows.read(&news(
            "[2026-12-31 04:14:00] SP BPM_uid0: Created window: size: 1280,800 pos: 3,4 mode: OpenGL window: 0x1c00013\n\
             [2026-12-31 04:14:00] SP DesktopLoginWindow_uid0: Created window: size: 7,8 pos: 3,4 mode: OpenGL window: 0x1c00099\n",
        ));
        assert_eq!(windows.big_picture, Some(0x1c0_0013));
        assert_eq!(windows.desktop, Some(0x6e_0afe));
        // After a restart the same id may belong to a menu.
        windows.read(&news("[2026-12-31 05:00:00] contextmenu_1_uid0: Created window: size: 2,1 pos: 5,6 mode: OpenGL window: 0x1c00013\n"));
        assert_eq!(windows.big_picture, None);
    }

    /// A folder with Steam's logs.
    struct Logs(tempfile::TempDir);
    impl Logs {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }
        fn path(&self, name: &str) -> std::path::PathBuf {
            self.0.path().join(name)
        }
        fn write(&self, text: &str) {
            std::fs::write(self.path("webhelper.txt"), text).unwrap();
        }
        fn rename(&self) {
            std::fs::rename(
                self.path("webhelper.txt"),
                self.path("webhelper.previous.txt"),
            )
            .unwrap();
        }
        fn next(&self, log: &mut Log) -> Option<News> {
            log.next("webhelper", |name| {
                std::fs::File::open(self.path(name)).ok()
            })
        }
    }
    fn news(text: &str) -> News {
        News {
            text: text.into(),
            cut: false,
        }
    }
    fn cut(text: &str) -> News {
        News {
            text: text.into(),
            cut: true,
        }
    }

    #[test]
    fn a_log_is_read_on_in_whole_lines_also_after_steam_renamed_it() {
        let (logs, mut log) = (Logs::new(), Log::default());
        assert_eq!(logs.next(&mut log), Some(news("")));
        logs.write("one\ntw");
        assert_eq!(logs.next(&mut log), Some(news("one\n")));
        assert_eq!(logs.next(&mut log), Some(news("")));
        logs.write("one\ntwo\nthree\n");
        logs.rename();
        // Between the two names it says nothing.
        assert_eq!(logs.next(&mut log), None);
        // The new one may already be the longer one.
        logs.write("4\nfive\nsix\nseven\neight\n");
        assert_eq!(
            logs.next(&mut log),
            Some(news("two\nthree\n4\nfive\nsix\nseven\neight\n"))
        );
        assert_eq!(logs.next(&mut log), Some(news("")));
    }

    #[test]
    fn the_first_look_also_reads_the_log_before() {
        let (logs, mut log) = (Logs::new(), Log::default());
        logs.write("one\n");
        logs.rename();
        logs.write("");
        assert_eq!(logs.next(&mut log), Some(news("one\n")));
        assert_eq!(logs.next(&mut log), Some(news("")));
        logs.write("two\n");
        assert_eq!(logs.next(&mut log), Some(news("two\n")));
    }

    #[test]
    fn a_log_that_was_cut_says_so() {
        let (logs, mut log) = (Logs::new(), Log::default());
        // An older full log is there, longer than what was read of the present one.
        logs.write("an old line that is long\nand one more\n");
        logs.rename();
        logs.write("one\ntwo\n");
        logs.next(&mut log).unwrap();
        logs.write("");
        assert_eq!(logs.next(&mut log), Some(cut("")));
        assert_eq!(logs.next(&mut log), Some(news("")));
        logs.write("three\n");
        assert_eq!(logs.next(&mut log), Some(news("three\n")));
        // Cut and written on past the old place before the next look.
        logs.write("four\nfive\nsix\n");
        assert_eq!(logs.next(&mut log), Some(cut("four\nfive\nsix\n")));
        // Renamed twice, so the lines between are gone.
        logs.rename();
        logs.write("seven\n");
        logs.rename();
        logs.write("eight\n");
        assert_eq!(logs.next(&mut log), Some(cut("eight\n")));
    }

    #[test]
    fn a_cut_log_never_ends_the_stream() {
        let line = |name: &str, window: u32| {
            format!(
                "[2026-12-31 04:14:00] SP {name}_uid0: Created window: size: 1,2 pos: 3,4 mode: OpenGL window: {window:#x}\n"
            )
        };
        let mut windows = Windows::default();
        windows.read(&news(&(line("Desktop", 1) + &line("BPM", 2))));
        // Big Picture was opened anew while the log was cut. Only the desktop's window is known.
        windows.read(&cut(&line("Desktop", 3)));
        assert_eq!((windows.big_picture, windows.desktop), (None, Some(3)));
        let lost = Look {
            cut: true,
            ..desktop()
        };
        assert_eq!(ends(&[(5, open()), (1, lost), (600, desktop())]), None);
        // Seen again, it counts again.
        assert_eq!(
            ends(&[(5, open()), (1, lost), (5, open()), (60, desktop())]),
            Some(14)
        );
        // A game may have started unseen.
        let mut games = Games::default();
        assert!(!games.running(&[]));
        games.read(&cut(""));
        assert!(games.running(&[]));
    }

    #[test]
    fn a_look_without_an_answer_is_no_time_away() {
        let start = Instant::now();
        let mut watch = Watch::default();
        let at = |second| start + Duration::from_secs(second);
        assert!(!watch.closed(at(0), open()));
        assert!(!watch.closed(at(1), desktop()));
        watch.unsure();
        assert!(!watch.closed(at(60), desktop()));
        assert!(watch.closed(at(63), desktop()));
    }

    #[test]
    fn steams_games_run_as_long_as_one_of_their_programs() {
        let process = |pid, name: &str| Process {
            pid,
            parent: 10,
            started: 1,
            name: name.into(),
        };
        let mut games = Games::default();
        games.read(&news(
            "[2026-12-21 10:36:45] AppID 1142710 adding PID 15528 as a tracked process \"\"E:\\steam\\WARHAMMER\\twmm.exe\"\"\n\
             [2026-12-21 10:37:52] AppID 1142710 adding PID 18916 as a tracked process \"\"E:\\steam\\WARHAMMER\\Warhammer3.exe\" used_mods.txt ;\"\n\
             [2026-12-21 10:38:00] AppID 1142710 no longer tracking PID 15528, exit code 0\n",
        ));
        assert!(games.running(&[process(18916, "Warhammer3.exe")]));
        assert!(!games.running(&[process(15528, "twmm.exe")]));
        // The id went to another program after Steam had crashed.
        assert!(!games.running(&[process(18916, "chrome.exe")]));
        games.read(&news(
            "[2026-12-21 16:37:49] Game 1142710 going away, PID 18916\n",
        ));
        assert!(!games.running(&[process(18916, "Warhammer3.exe")]));
    }

    #[test]
    fn only_an_entry_whose_steam_is_not_its_own_process_is_watched() {
        let app = |cmd: &str, detached: serde_json::Value| -> App {
            serde_json::from_value(json!({"name":"Steam", "cmd":cmd, "detached":detached})).unwrap()
        };
        assert!(only_opens(&app("", json!(["steam://open/bigpicture"]))));
        assert!(only_opens(&app(
            "",
            json!([r"C:\Steam\steam.exe -gamepadui", ""])
        )));
        // Ending these would close Steam, or a program next to it.
        assert!(!only_opens(&app(
            r"C:\Steam\steam.exe -bigpicture",
            json!([])
        )));
        assert!(!only_opens(&app(
            "",
            json!(["steam://open/bigpicture", "tool.exe"])
        )));
        assert!(!only_opens(&app(
            "",
            json!([r#"cmd /c start "" steam://open/bigpicture && start "" tool.exe"#])
        )));
        assert!(!only_opens(&app("", json!(["launcher.exe -bigpicture"]))));
        assert!(!only_opens(&app("", json!(["steam://rungameid/570"]))));
        assert!(!only_opens(&app("", json!([]))));
    }
}
