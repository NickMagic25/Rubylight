//! The host's virtual sinks on a PipeWire of the test's own: no device, no desktop sound.
//! Skips, saying so, where PipeWire or WirePlumber is not installed.
#![cfg(target_os = "linux")]
mod pipewire;
use rubylight_linux_io::{audio::Loopback, audio_route::Route};
use std::time::{Duration, Instant};

#[test]
fn the_hosts_sink_delivers_one_packet_per_cycle() {
    let directory = tempfile::tempdir().unwrap();
    // SAFETY: the only test of this process, before it makes a thread that reads them.
    let Some(_server) = (unsafe { pipewire::serve(directory.path()) }) else {
        return;
    };
    // Where the kernel grants realtime priority by itself, rtkit is not needed.
    let direct = {
        // SAFETY: a live structure, and the environment as above.
        unsafe {
            let mut limit: libc::rlimit = std::mem::zeroed();
            assert_eq!(libc::getrlimit(libc::RLIMIT_RTPRIO, &mut limit), 0);
            if limit.rlim_cur >= 20 {
                std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent");
            }
            limit.rlim_cur >= 20
        }
    };
    let config = butterpollo_config::config::Config::parse("").unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    // The session manager publishes the default devices a moment after it starts.
    let (desktop, mut capture) = loop {
        let opened = Route::acquire(&config, directory.path(), false, 2).and_then(|route| {
            Loopback::new_sink_traced(2, &route.sink, true).map(|capture| (route, capture))
        });
        match opened {
            Ok(opened) => break opened,
            Err(error) if Instant::now() > until => panic!("{error:#}"),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    let mut trace = butterpollo_media_policy::audio_cadence::Trace::new();
    let mut packet = Vec::new();
    let mut packets = 0;
    let until = Instant::now() + Duration::from_secs(10);
    while packets < 100 && Instant::now() < until {
        capture.wait(Duration::from_millis(50));
        while capture.read_into(240, &mut packet).unwrap() {
            packets += 1;
        }
        capture.drain_trace(&mut trace);
    }
    assert!(packets >= 100, "only {packets} packets of silence arrived");
    // The first cycles may still run at the pace the graph had before.
    let late: Vec<_> = trace.captured.iter().skip(10).map(|c| c.frames).collect();
    assert!(late.iter().all(|frames| *frames == 240), "{late:?}");

    // A second viewer must not replace the live stereo sink under the first capture.
    let wider = Route::acquire(&config, directory.path(), false, 6).unwrap();
    assert_eq!(wider.set_channels(6).unwrap(), 2);
    capture.wait(Duration::from_millis(50));
    capture.read_into(240, &mut packet).unwrap();
    drop(wider);

    // A private game must keep its own monitor across a reconnect. Never open
    // the desktop sink by mistake, even if a stale route asks for it.
    let reservation = rubylight_linux_io::process::gamescope::reserve(1).unwrap();
    let game = |local, channels| {
        Route::gamescope(&config, directory.path(), local, channels, &reservation).unwrap()
    };
    let first = game(Some(false), 2);
    let name = first.capture_sink(&config).unwrap();
    assert_ne!(name, desktop.sink);
    assert!(first.open_capture(2, 48_000, &desktop.sink, false).is_err());
    drop(first);
    let resumed = game(Some(true), 6);
    assert_eq!(game(None, 8).capture_sink(&config).unwrap(), name);
    assert_eq!(resumed.warning(true), None);
    // It keeps the layout of the client that started the game.
    assert_eq!(resumed.set_channels(6).unwrap(), 2);
    assert_eq!(resumed.capture_sink(&config).unwrap(), name);
    let mut private = resumed.open_capture(6, 48_000, &name, false).unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    while !private.read_into(240, &mut packet).unwrap() {
        assert!(
            Instant::now() < until,
            "the private sink delivered no packets"
        );
        private.wait(Duration::from_millis(50));
    }
    assert_eq!(packet.len(), 240 * 6);
    assert!(
        rubylight_linux_io::audio_route::endpoints()
            .unwrap()
            .iter()
            .any(|e| e.id == desktop.sink && e.default)
    );
    drop((private, resumed, reservation));

    let file = directory.path().join("game.wav");
    std::fs::write(&file, stereo_game()).unwrap();
    for (starts, layout) in [(2, 2), (6, 6), (8, 8), (12, 8)] {
        let reservation = rubylight_linux_io::process::gamescope::reserve(1).unwrap();
        let game = |local, channels| {
            Route::gamescope(&config, directory.path(), local, channels, &reservation).unwrap()
        };
        let owner = game(Some(true), starts);
        let name = owner.capture_sink(&config).unwrap();
        let Some(_player) = play(directory.path(), &name, &file) else {
            return;
        };
        for client in [2, 6, 8] {
            // A guest or a resume, with the layout of its own.
            let route = game(None, client);
            let mut stream = route.open_capture(client, 48_000, &name, false).unwrap();
            assert_eq!(stream.source().0, layout, "started with {starts}");
            hears_the_game(&mut stream, client, &format!("{starts} to {client}"));
        }
        // The owner also plays the game on the PC, here on the desktop's virtual output.
        assert_eq!(owner.warning(true), None);
        hears_the_game(&mut capture, 2, &format!("{starts} on the PC"));
    }

    // A game may play 7.1 into a stereo output all the same, and PipeWire adds its channels up.
    std::fs::write(&file, loud_surround_game()).unwrap();
    let reservation = rubylight_linux_io::process::gamescope::reserve(1).unwrap();
    let route = Route::gamescope(&config, directory.path(), Some(false), 2, &reservation).unwrap();
    let name = route.capture_sink(&config).unwrap();
    let Some(_player) = play(directory.path(), &name, &file) else {
        return;
    };
    let mut stream = route.open_capture(2, 48_000, &name, false).unwrap();
    hears_a_clean_tone(&mut stream);
    let playing = data_thread();
    drop((stream, route, reservation, capture));
    the_data_thread_keeps_its_priority(playing, &desktop.sink, direct);
}

/// PipeWire's data thread outlives the streams. `rt-watch` sleeps while there is none, and the next
/// stream asks for no priority that the thread still has.
fn the_data_thread_keeps_its_priority(playing: (i32, (i32, i32)), sink: &str, direct: bool) {
    let (data, before) = playing;
    assert!(!the_watch_looks(), "a closed stream is still watched");
    assert_eq!(data_thread(), playing);
    if before == (libc::SCHED_OTHER, 0) {
        eprintln!("not run: no realtime priority here");
        return;
    }
    if !direct {
        eprintln!("not run: rtkit gives the priority here, which cannot be made to refuse");
        return;
    }
    // SAFETY: a live structure, and the policy of a thread of this process. From here on the kernel
    // refuses realtime priority, and rtkit is out of reach.
    unsafe {
        let mut limit: libc::rlimit = std::mem::zeroed();
        assert_eq!(libc::getrlimit(libc::RLIMIT_RTPRIO, &mut limit), 0);
        limit.rlim_cur = 0;
        assert_eq!(libc::setrlimit(libc::RLIMIT_RTPRIO, &limit), 0);
    }
    let stream = delivering(sink);
    assert!(the_watch_looks(), "the second stream asked");
    assert_eq!(data_thread(), (data, before));
    drop(stream);
    assert!(!the_watch_looks());

    // A thread that lost the priority asks, in vain here, and plays on as it is.
    let none = libc::sched_param { sched_priority: 0 };
    let ordinary = libc::SCHED_OTHER | libc::SCHED_RESET_ON_FORK;
    // SAFETY: a live structure and a thread of this process.
    let set = unsafe { libc::sched_setscheduler(data, ordinary, &none) };
    assert_eq!(set, 0);
    let stream = delivering(sink);
    assert!(!the_watch_looks());
    assert_eq!(data_thread(), (data, (libc::SCHED_OTHER, 0)));
    drop(stream);
}
/// A capture of `sink` that has brought its first packet.
fn delivering(sink: &str) -> Loopback {
    let mut capture = Loopback::new_sink_traced(2, sink, false).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while !capture.read_into(240, &mut Vec::new()).unwrap() {
        assert!(Instant::now() < until, "no packet");
        capture.wait(Duration::from_millis(50));
    }
    capture
}
/// The thread's number, its policy and its priority.
fn data_thread() -> (i32, (i32, i32)) {
    let thread = threads()
        // `data-loop.0`, and `pw-data-loop` before PipeWire 1.2.
        .find(|(_, name)| name.contains("data-loop"))
        .expect("PipeWire's data thread")
        .0;
    let mut param = libc::sched_param { sched_priority: 0 };
    // SAFETY: a live structure and a thread of this process.
    let policy = unsafe {
        assert_eq!(libc::sched_getparam(thread, &mut param), 0);
        libc::sched_getscheduler(thread)
    };
    let policy = policy & !libc::SCHED_RESET_ON_FORK;
    (thread, (policy, param.sched_priority))
}
/// Whether `rt-watch` looks at threads: how often it goes to sleep tells.
fn the_watch_looks() -> bool {
    let looks = || {
        let (thread, _) = threads().find(|(_, name)| name == "rt-watch")?;
        std::fs::read_to_string(format!("/proc/self/task/{thread}/status"))
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("voluntary_ctxt_switches:"))
            .map(str::to_owned)
    };
    // It notices a closed stream at its next look.
    std::thread::sleep(Duration::from_millis(200));
    let before = looks();
    std::thread::sleep(Duration::from_millis(300));
    looks() != before
}
fn threads() -> impl Iterator<Item = (i32, String)> {
    std::fs::read_dir("/proc/self/task")
        .unwrap()
        .flatten()
        .filter_map(|task| {
            let name = std::fs::read_to_string(task.path().join("comm")).ok()?;
            let thread = task.file_name().to_str()?.parse().ok()?;
            Some((thread, name.trim_end().to_owned()))
        })
}

/// The game's level on each side, in dB below full scale.
const PLAYED: [f64; 2] = [6., 12.];

/// A stereo game that plays for as long as all clients together may listen to it, 16 seconds,
/// and a while longer: 440 Hz on the left, 550 Hz on the right.
fn stereo_game() -> Vec<u8> {
    wave(
        60,
        [(440., PLAYED[0]), (550., PLAYED[1])].map(|(hz, below)| {
            // The level is an RMS, and a sine's peak is 3 dB above it.
            (hz, 10f64.powf(-below / 20.) * std::f64::consts::SQRT_2)
        }),
    )
}

/// Ten seconds of the same tone in all eight channels of a game.
fn loud_surround_game() -> Vec<u8> {
    wave(10, [(LOUD_HZ, 0.9); 8])
}
const LOUD_HZ: f64 = 110.;

/// So many seconds as a WAV file, with a sine of this frequency and peak in each channel.
fn wave<const CHANNELS: usize>(seconds: u32, sines: [(f64, f64); CHANNELS]) -> Vec<u8> {
    let samples = (0..seconds * 48_000).flat_map(|at| {
        sines.map(|(hz, peak)| {
            let phase = std::f64::consts::TAU * hz * f64::from(at) / 48_000.;
            (phase.sin() * peak * 32767.) as i16
        })
    });
    let data: Vec<u8> = samples.flat_map(i16::to_le_bytes).collect();
    let frame = CHANNELS as u16 * 2;
    let mut file = b"RIFF".to_vec();
    file.extend((36 + data.len() as u32).to_le_bytes());
    file.extend(b"WAVEfmt \x10\0\0\0\x01\0");
    file.extend((CHANNELS as u16).to_le_bytes());
    file.extend(48_000u32.to_le_bytes());
    file.extend((48_000 * u32::from(frame)).to_le_bytes());
    file.extend(frame.to_le_bytes());
    file.extend(b"\x10\0data");
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(data);
    file
}

struct Player(std::process::Child);
impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Plays `file` on the test's own PipeWire until the value drops.
fn play(directory: &std::path::Path, sink: &str, file: &std::path::Path) -> Option<Player> {
    use std::process::{Command, Stdio};

    let player = Command::new("pw-cat")
        .args(["--playback", "--target", sink])
        // Only the fronts play, whatever this PipeWire would make of stereo.
        .args(["--properties", "{ channelmix.upmix = false }"])
        .arg(file)
        .env("XDG_RUNTIME_DIR", directory)
        .env("PIPEWIRE_RUNTIME_DIR", directory)
        .env_remove("PIPEWIRE_REMOTE")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match player {
        Ok(player) => Some(Player(player)),
        Err(error) => {
            eprintln!("levels not measured: pw-cat: {error}");
            None
        }
    }
}

/// Both sides arrive at the level they are played at, in the client's front channels.
fn hears_the_game(capture: &mut Loopback, channels: usize, name: &str) {
    let mut packet = Vec::new();
    let mut level = [f64::NEG_INFINITY; 2];
    let until = Instant::now() + Duration::from_secs(4);
    while Instant::now() < until {
        // 200 ms at a time: the first ones may hold the player's start.
        let (mut packets, mut power) = (0, [0f64; 2]);
        while packets < 40 && Instant::now() < until {
            capture.wait(Duration::from_millis(50));
            while capture.read_into(240, &mut packet).unwrap() {
                // On a busy machine the player comes too late for a cycle, and PipeWire fills it
                // with silence. That says nothing about the level it plays at.
                let silent = packet.chunks_exact(channels).filter(|f| f[..2] == [0.; 2]);
                if silent.count() > 2 {
                    continue;
                }
                for frame in packet.chunks_exact(channels) {
                    for (power, sample) in power.iter_mut().zip(frame) {
                        *power += f64::from(*sample).powi(2);
                    }
                }
                packets += 1;
            }
        }
        if packets < 40 {
            break;
        }
        level = power.map(|sum| 10. * (sum / f64::from(packets * 240)).log10());
        if level
            .iter()
            .zip(PLAYED)
            .all(|(got, below)| (got + below).abs() < 0.1)
        {
            println!("{name}: {level:.2?} dB");
            return;
        }
    }
    panic!("{name}: {level:.2?} dB, played at -{PLAYED:?}");
}

/// [`loud_surround_game`] arrives in stereo at full scale and is still a sine.
fn hears_a_clean_tone(capture: &mut Loopback) {
    let mut packet = Vec::new();
    let mut heard = String::new();
    let until = Instant::now() + Duration::from_secs(4);
    while Instant::now() < until {
        // 200 ms of the left side, which hold 22 whole waves.
        let mut left: Vec<f64> = Vec::new();
        while left.len() < 9600 && Instant::now() < until {
            capture.wait(Duration::from_millis(50));
            while left.len() < 9600 && capture.read_into(240, &mut packet).unwrap() {
                left.extend(packet.iter().step_by(2).map(|v| f64::from(*v)));
            }
        }
        let peak = left.iter().fold(0f64, |peak, v| peak.max(v.abs()));
        let (mut sine, mut cosine, mut power) = (0., 0., 0.);
        for (at, sample) in left.iter().enumerate() {
            let phase = std::f64::consts::TAU * LOUD_HZ * at as f64 / 48_000.;
            sine += sample * phase.sin();
            cosine += sample * phase.cos();
            power += sample * sample;
        }
        let tone = 2. * (sine * sine + cosine * cosine) / left.len() as f64;
        let rest = (1. - tone / power).max(0.).sqrt();
        heard = format!("peak {peak:.3}, {:.2} % is not the tone", rest * 100.);
        if (0.99..=1.).contains(&peak) && rest < 0.01 {
            println!("7.1 into stereo: {heard}");
            return;
        }
    }
    panic!("7.1 into stereo: {heard}");
}
