//! Keyboard and mouse through a wlroots compositor's virtual devices, for users whose
//! `/dev/uinput` is closed.
use super::uinput::{EV_KEY, EV_REL, EV_SYN, Emit};
use anyhow::{Context, Result};
use rubylight_linux_desktop::{
    wayland_client::{
        Connection, Dispatch, EventQueue, QueueHandle, delegate_noop,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{
            wl_keyboard::{self, KeymapFormat, WlKeyboard},
            wl_pointer::{Axis, AxisSource, ButtonState},
            wl_registry::{self, WlRegistry},
            wl_seat::WlSeat,
        },
    },
    wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
        zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
        zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
    },
    wayland_protocols_wlr::virtual_pointer::v1::client::{
        zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
        zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
    },
};
use std::{
    io::Write,
    os::fd::{AsFd, FromRawFd},
    sync::{Mutex, PoisonError},
    time::Instant,
};

struct State;
impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(State: ignore WlSeat);
delegate_noop!(State: ZwpVirtualKeyboardManagerV1);
delegate_noop!(State: ZwpVirtualKeyboardV1);
delegate_noop!(State: ZwlrVirtualPointerManagerV1);
delegate_noop!(State: ZwlrVirtualPointerV1);

const KEYMAP: &str = concat!(
    "xkb_keymap {\n",
    "xkb_keycodes { include \"evdev+aliases(qwerty)\" };\n",
    "xkb_types { include \"complete\" };\n",
    "xkb_compat { include \"complete\" };\n",
    "xkb_symbols { include \"pc+us+inet(evdev)\" };\n",
    "};\n\0"
);

/// The keys that change modifiers, with their bit in a US keymap.
const MODIFIERS: [(u16, u32); 9] = [
    (42, 1),
    (54, 1),
    (29, 4),
    (97, 4),
    (56, 8),
    (100, 8),
    (125, 64),
    (126, 64),
    (58, 0),
];

struct Held {
    down: Vec<u16>,
    caps: bool,
    num: bool,
}
pub(super) struct Virtual {
    connection: Connection,
    pointer: ZwlrVirtualPointerV1,
    keyboard: ZwpVirtualKeyboardV1,
    held: Mutex<Held>,
    started: Instant,
    _queue: Mutex<EventQueue<State>>,
}
/// Interrupt both blocking registry round trips on timeout. Shutting down
/// the duplicate descriptor also wakes the reader on the original one.
fn handshake_timeout(
    fd: std::os::fd::BorrowedFd<'_>,
    limit: std::time::Duration,
) -> Result<std::sync::mpsc::Sender<()>> {
    let socket = std::os::unix::net::UnixStream::from(fd.try_clone_to_owned()?);
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("input handshake".into())
        .spawn(move || {
            if wait.recv_timeout(limit) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                let _ = socket.shutdown(std::net::Shutdown::Both);
            }
        })?;
    Ok(done)
}

impl Virtual {
    pub(super) fn open() -> Result<Self> {
        let connection = rubylight_linux_desktop::connect()?;
        let _deadline = handshake_timeout(connection.as_fd(), std::time::Duration::from_secs(5))?;
        let (globals, mut queue) = registry_queue_init::<State>(&connection)?;
        let handle = queue.handle();
        let seat: WlSeat = globals.bind(&handle, 1..=1, ()).context("no seat")?;
        let pointers: ZwlrVirtualPointerManagerV1 = globals
            .bind(&handle, 1..=1, ())
            .context("the compositor has no virtual pointers")?;
        let keyboards: ZwpVirtualKeyboardManagerV1 = globals
            .bind(&handle, 1..=1, ())
            .context("the compositor has no virtual keyboards")?;
        let pointer = pointers.create_virtual_pointer(Some(&seat), &handle, ());
        let keyboard = keyboards.create_virtual_keyboard(&seat, &handle, ());
        // SAFETY: the name is terminated; a valid descriptor is owned by the file alone.
        let mut keymap = unsafe {
            let fd = libc::memfd_create(c"keymap".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 {
                return Err(std::io::Error::last_os_error()).context("the keymap's memory");
            }
            std::fs::File::from_raw_fd(fd)
        };
        keymap.write_all(KEYMAP.as_bytes())?;
        keyboard.keymap(
            KeymapFormat::XkbV1 as u32,
            keymap.as_fd(),
            KEYMAP.len() as u32,
        );
        queue
            .roundtrip(&mut State)
            .context("the compositor refused virtual input")?;
        Ok(Self {
            connection,
            pointer,
            keyboard,
            held: Mutex::new(Held {
                down: vec![],
                caps: false,
                num: false,
            }),
            started: Instant::now(),
            _queue: Mutex::new(queue),
        })
    }
    fn time(&self) -> u32 {
        self.started.elapsed().as_millis() as u32
    }
    fn send(&self) -> Result<()> {
        self.connection
            .flush()
            .context("the compositor's connection for input ended")
    }
    pub(super) fn disconnected(&self) -> bool {
        // A full outgoing queue can also fail flush. Only a terminal
        // connection error is remembered by the Wayland backend.
        self.connection.backend().last_error().is_some()
    }
    pub(super) fn caps(&self) -> bool {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .caps
    }
    pub(super) fn keys(&self, events: &[(u16, bool)]) -> Result<()> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        for &(code, down) in events {
            self.keyboard
                .key(self.time(), u32::from(code), u32::from(down));
            held.down.retain(|key| *key != code);
            if down {
                held.down.push(code);
                match code {
                    58 => held.caps ^= true,
                    69 => held.num ^= true,
                    _ => {}
                }
            }
            if code == 69 || MODIFIERS.iter().any(|(key, _)| *key == code) {
                let depressed = MODIFIERS
                    .iter()
                    .filter(|(key, _)| held.down.contains(key))
                    .fold(0, |mask, (_, bit)| mask | bit);
                let locked = if held.caps { 2 } else { 0 } | if held.num { 16 } else { 0 };
                self.keyboard.modifiers(depressed, 0, locked, 0);
            }
        }
        self.send()
    }
    pub(super) fn absolute(&self, x: u32, y: u32) -> Result<()> {
        self.pointer
            .motion_absolute(self.time(), x, y, 65535, 65535);
        self.pointer.frame();
        self.send()
    }
    /// Mouse events as an evdev mouse would report them.
    pub(super) fn mouse(&self, events: &[Emit]) -> Result<()> {
        let time = self.time();
        let (mut dx, mut dy) = (0, 0);
        for &Emit(kind, code, value) in events {
            match (kind, code) {
                (EV_REL, 0) => dx += value,
                (EV_REL, 1) => dy += value,
                (EV_REL, code) => {
                    let Some((axis, distance, notches)) = wheel(code, value) else {
                        continue;
                    };
                    self.pointer.axis_source(AxisSource::Wheel);
                    match notches {
                        Some(notches) => {
                            self.pointer.axis_discrete(time, axis, distance, notches);
                        }
                        None => self.pointer.axis(time, axis, distance),
                    }
                }
                (EV_KEY, button) => {
                    let state = if value != 0 {
                        ButtonState::Pressed
                    } else {
                        ButtonState::Released
                    };
                    self.pointer.button(time, u32::from(button), state);
                }
                (EV_SYN, _) => {
                    if dx != 0 || dy != 0 {
                        self.pointer.motion(time, f64::from(dx), f64::from(dy));
                        (dx, dy) = (0, 0);
                    }
                    self.pointer.frame();
                }
                _ => {}
            }
        }
        self.send()
    }
}
impl Drop for Virtual {
    fn drop(&mut self) {
        self.pointer.destroy();
        self.keyboard.destroy();
        let _ = self.connection.flush();
    }
}

/// The keymap a compositor gives its programs.
struct Keyboard(Option<(std::os::fd::OwnedFd, u32)>);
impl Dispatch<WlRegistry, GlobalListContents> for Keyboard {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(Keyboard: ignore WlSeat);
impl Dispatch<WlKeyboard, ()> for Keyboard {
    fn event(
        keyboard: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Keymap { fd, size, .. } = event {
            keyboard.0 = Some((fd, size));
        }
    }
}
/// The keymap of the desktop's keyboard. Its layouts are all in it, not the one in use.
pub(super) fn keymap() -> Result<Vec<u8>> {
    use std::os::unix::fs::FileExt;
    let connection = rubylight_linux_desktop::connect()?;
    let (globals, mut queue) = registry_queue_init::<Keyboard>(&connection)?;
    let handle = queue.handle();
    let seat: WlSeat = globals.bind(&handle, 1..=1, ()).context("no seat")?;
    seat.get_keyboard(&handle, ());
    let mut keyboard = Keyboard(None);
    queue.roundtrip(&mut keyboard)?;
    let (fd, size) = keyboard.0.context("the compositor gave no keymap")?;
    anyhow::ensure!(size <= 1 << 20, "the compositor's keymap is too large");
    let mut keymap = vec![0; size as usize];
    std::fs::File::from(fd).read_exact_at(&mut keymap, 0)?;
    Ok(keymap)
}

/// One turn of a wheel, up and left negative: as whole notches when it is made of nothing else, or
/// as a distance alone. Programs add the two up when they get both, and X programs get their wheel
/// clicks from either.
/// Whole notches come with the 15 units a real wheel has. A distance alone is 10 a notch, by which
/// XWayland, SDL, Qt, GTK 3 and Chromium divide it. GTK 4 takes it for pixels.
fn wheel(code: u16, value: i32) -> Option<(Axis, f64, Option<i32>)> {
    let (axis, value) = match code {
        // Evdev counts up as positive, Wayland as negative.
        11 => (Axis::VerticalScroll, -value),
        12 => (Axis::HorizontalScroll, value),
        _ => return None,
    };
    let notches = (value % 120 == 0).then_some(value / 120);
    let distance = if notches.is_some() {
        f64::from(value) * 15. / 120.
    } else {
        // Wayland counts in 256ths and cuts off the rest, and three thirds would be no notch.
        let parts = f64::from(value) * 10. * 256. / 120.;
        parts.abs().ceil().copysign(parts) / 256.
    };
    (value != 0).then_some((axis, distance, notches))
}

#[test]
fn a_scroll_is_whole_notches_or_smooth_and_never_both() {
    let turned = |events: &[(u16, i32)]| -> Vec<_> {
        let each = events
            .iter()
            .filter_map(|(code, value)| wheel(*code, *value));
        each.collect()
    };
    let (up, right) = (Axis::VerticalScroll, Axis::HorizontalScroll);
    // Halves of a notch, as the device reports them: the second one completes it.
    assert_eq!(turned(&[(11, 60)]), [(up, -5., None)]);
    assert_eq!(turned(&[(11, 60), (8, 1)]), [(up, -5., None)]);
    // More than a notch, but not two.
    assert_eq!(turned(&[(11, -180), (8, -1)]), [(up, 15., None)]);
    // Two notches of a plain wheel.
    assert_eq!(turned(&[(12, 240), (6, 2)]), [(right, 30., Some(2))]);
    // No turn: a distance of zero would tell programs that the scrolling has ended.
    assert_eq!(turned(&[(11, 0)]), []);
    // However finely a notch is divided, it is a whole one in the end and hardly more.
    for steps in [2, 3, 4, 8, 12, 15] {
        let sent = (wheel(12, 120 / steps).unwrap().1 * 256.) as i32 * steps;
        assert!((2_560..2_600).contains(&sent), "{steps}: {sent}");
    }
}

#[test]
fn stalled_input_handshake_is_closed_but_a_finished_one_survives() -> Result<()> {
    use std::{io::Read, os::unix::net::UnixStream, time::Duration};
    let (mut client, _silent) = UnixStream::pair()?;
    client.set_read_timeout(Some(Duration::from_secs(2)))?;
    let _timeout = handshake_timeout(client.as_fd(), Duration::from_millis(10))?;
    assert_eq!(client.read(&mut [0])?, 0);
    let (mut client, mut desktop) = UnixStream::pair()?;
    let done = handshake_timeout(client.as_fd(), Duration::from_secs(1))?;
    drop(done);
    desktop.write_all(b"x")?;
    let mut reply = [0];
    client.read_exact(&mut reply)?;
    assert_eq!(reply, *b"x");
    Ok(())
}
