//! Session-scoped Siri Remote pointer capture and routing.

use super::{Streaming, mouse_mode::PointerMap};
use crate::siri_remote::{self, RemoteCapture, RemoteEvent};
use sdl3_sys::everything::*;
#[derive(Default)]
pub(super) struct RemotePointer {
    on: bool,
    pub(super) suspended: bool,
    capture: Option<RemoteCapture>,
    events: Vec<RemoteEvent>,
    release: Option<Box<dyn FnOnce(bool)>>,
}

impl RemotePointer {
    pub(super) fn close(&mut self) {
        self.capture = None;
        self.events.clear();
        if let Some(release) = self.release.take() {
            release(false);
        }
    }

    pub(super) fn held(&self) -> bool {
        self.release.is_some()
    }

    pub(super) fn dispatch(
        &mut self,
        open: bool,
        event: RemoteEvent,
        press: impl FnOnce() -> Box<dyn FnOnce(bool)>,
    ) -> Dispatch {
        if !open || event == RemoteEvent::Lost {
            self.close();
            return Dispatch::Stop;
        }
        match event {
            RemoteEvent::Move { dx, dy } if dx.is_finite() && dy.is_finite() => {
                Dispatch::Move(dx, dy)
            }
            RemoteEvent::Button { down } if down != self.held() => {
                if down {
                    self.release = Some(press());
                } else if let Some(release) = self.release.take() {
                    release(true);
                }
                Dispatch::Button
            }
            _ => Dispatch::Ignore,
        }
    }
}

impl Drop for RemotePointer {
    fn drop(&mut self) {
        self.close();
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Dispatch {
    Move(f32, f32),
    Button,
    Stop,
    Ignore,
}

struct Gate {
    on: bool,
    captured: bool,
    focused: bool,
    takes_input: bool,
    primary: bool,
    blocked: [bool; 10],
    suspended: bool,
    ending: bool,
}

impl Gate {
    fn open(&self) -> bool {
        self.on
            && self.captured
            && self.focused
            && self.takes_input
            && self.primary
            && !self.blocked.contains(&true)
            && !self.suspended
            && !self.ending
    }
}

impl Streaming {
    /// Whether to offer Siri Remote pointer mode on this side of the stream.
    pub fn remote_pointer_offered(&self) -> bool {
        cfg!(target_os = "tvos")
            && self.direct_motion.is_primary()
            && self.takes_input()
            && (self.remote_pointer.on || siri_remote::available())
    }

    /// The session choice, including while an overlay temporarily holds input.
    pub fn remote_pointer_on(&self) -> bool {
        self.remote_pointer.on
    }

    /// Enables or disables the remote as a pointer for this stream.
    pub fn toggle_remote_pointer(&mut self) {
        if self.remote_pointer.on {
            self.remote_pointer.on = false;
            self.close_remote_pointer();
        } else if self.remote_pointer_offered() {
            self.remote_pointer.on = true;
            // Enabling the pointer requests capture once the last overlay closes.
            self.overlay_capture.note_explicit_capture(true);
        }
    }

    fn remote_pointer_open(&self, window: *mut SDL_Window) -> bool {
        Gate {
            on: self.remote_pointer.on,
            captured: self.captured,
            focused: self.focused
                // SAFETY: called on the main thread with the live stream window.
                && unsafe {
                    let flags = SDL_GetWindowFlags(window);
                    flags & SDL_WINDOW_INPUT_FOCUS != 0
                        && flags & (SDL_WINDOW_HIDDEN | SDL_WINDOW_MINIMIZED) == 0
                },
            takes_input: self.takes_input(),
            primary: self.direct_motion.is_primary(),
            blocked: [
                self.menu_visible,
                self.controller_mouse_active,
                self.curtain_down(),
                self.agent_approval_holds_cursor,
                self.agent_banner_pointer_active,
                self.radial_wheel_visible,
                self.virtual_keyboard_visible,
                self.shortcut_sheet.is_some(),
                self.overlay_capture.any_open(),
                self.split_input_held(),
            ],
            suspended: self.remote_pointer.suspended || self.quick_suspend.paused(),
            ending: self.exit.is_some() || self.render_device_lost(),
        }
        .open()
    }

    pub(super) fn close_remote_pointer(&mut self) {
        self.remote_pointer.close();
    }

    pub(super) fn close_remote_pointer_if_blocked(&mut self, window: *mut SDL_Window) {
        if self.remote_pointer.on && !self.remote_pointer_open(window) {
            self.close_remote_pointer();
        }
    }

    /// Drains native input on the main thread, after local input has had a chance to close the gate.
    pub fn service_remote_pointer(
        &mut self,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
        wake: fn(),
    ) {
        if !self.remote_pointer.on {
            return;
        }
        if !self.remote_pointer_open(window) {
            self.close_remote_pointer();
            return;
        }
        if self.remote_pointer.capture.is_none() {
            if !siri_remote::available() {
                return;
            }
            self.remote_pointer.capture = RemoteCapture::arm(wake);
        }
        let Some(capture) = self.remote_pointer.capture.as_mut() else {
            return;
        };
        let mut events = std::mem::take(&mut self.remote_pointer.events);
        capture.poll(&mut events);
        for event in events.drain(..) {
            let open = self.remote_pointer_open(window);
            match self
                .remote_pointer
                .dispatch(open, event, || self.direct_motion.press_remote_left())
            {
                Dispatch::Stop => {
                    if open {
                        self.mouse_buttons_changed(window);
                    }
                    break;
                }
                Dispatch::Move(dx, dy) => {
                    self.direct_motion.note_human_motion();
                    if !self.absolute {
                        self.direct_motion.send(dx, dy, self.settings.mouse_speed);
                    } else if self.motion_switches_to_relative(SDL_MouseID(0)) {
                        self.switch_on_motion(window, (dx, dy));
                    } else if !renderer.is_null() {
                        let map = self.pointer_map(window, renderer);
                        let at = self.tv_pointer_seed(map);
                        let (x, y) = move_pointer(
                            map,
                            self.confined_rect,
                            at,
                            (dx, dy),
                            self.settings.mouse_speed,
                        );
                        self.warp_pointer(window, x, y);
                        self.send_absolute_position(map.reference(x, y));
                    }
                }
                Dispatch::Button => {
                    self.mouse_buttons_changed(window);
                }
                Dispatch::Ignore => {}
            }
        }
        self.remote_pointer.events = events;
    }
}

fn move_pointer(
    map: PointerMap,
    confinement: Option<(i32, i32, i32, i32)>,
    at: (f32, f32),
    delta: (f32, f32),
    speed: u32,
) -> (f32, f32) {
    let scale = super::direct_motion::speed_factor(speed) / map.density.max(0.01);
    let (x, y, w, h) = confinement.map_or_else(
        || {
            let density = map.density.max(0.01);
            let (x, y, w, h) = map.rect;
            (
                x / density,
                y / density,
                (w - 1.0) / density,
                (h - 1.0) / density,
            )
        },
        |(x, y, w, h)| (x as f32, y as f32, (w - 1) as f32, (h - 1) as f32),
    );
    (
        (at.0 + delta.0 * scale).clamp(x, x + w.max(0.0)),
        (at.1 + delta.1 * scale).clamp(y, y + h.max(0.0)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_gate() -> Gate {
        Gate {
            on: true,
            captured: true,
            focused: true,
            takes_input: true,
            primary: true,
            blocked: [false; 10],
            suspended: false,
            ending: false,
        }
    }

    #[test]
    fn remote_pointer_gate_requires_every_condition() {
        assert!(open_gate().open());
        for gate in [
            Gate {
                on: false,
                ..open_gate()
            },
            Gate {
                captured: false,
                ..open_gate()
            },
            Gate {
                focused: false,
                ..open_gate()
            },
            Gate {
                takes_input: false,
                ..open_gate()
            },
            Gate {
                primary: false,
                ..open_gate()
            },
            Gate {
                suspended: true,
                ..open_gate()
            },
            Gate {
                ending: true,
                ..open_gate()
            },
        ] {
            assert!(!gate.open());
        }
        for index in 0..open_gate().blocked.len() {
            let mut gate = open_gate();
            gate.blocked[index] = true;
            assert!(!gate.open());
        }
    }

    #[test]
    fn remote_pointer_loss_keeps_the_switch_for_this_stream_only() {
        let mut remote = RemotePointer {
            on: true,
            suspended: false,
            capture: None,
            events: Vec::new(),
            release: None,
        };
        assert_eq!(
            remote.dispatch(true, RemoteEvent::Lost, || panic!("Lost cannot press")),
            Dispatch::Stop
        );
        assert!(remote.on);
        assert!(remote.capture.is_none());
        assert!(!RemotePointer::default().on);
    }

    #[test]
    fn remote_pointer_absolute_delta_clamps_to_picture_and_confinement() {
        let map = PointerMap {
            rect: (200.0, 100.0, 1000.0, 800.0),
            flipped: false,
            density: 2.0,
            window: (700.0, 500.0),
            picture: (1920, 1080),
        };
        let at = move_pointer(map, None, (300.0, 200.0), (12.5, -25.0), 200);
        assert_eq!(
            move_pointer(map, None, (300.0, 200.0), (12.5, -25.0), 100),
            (306.25, 187.5)
        );
        assert_eq!(at, (312.5, 175.0));
        assert_eq!(map.reference(at.0, at.1), (425, 250, 1000, 800));
        assert_eq!(
            move_pointer(map, None, at, (-1000.0, 1000.0), 100),
            (100.0, 449.5)
        );
        assert_eq!(
            move_pointer(map, Some((300, 200, 50, 30)), at, (1000.0, -1000.0), 100),
            (349.0, 200.0)
        );
    }
}
