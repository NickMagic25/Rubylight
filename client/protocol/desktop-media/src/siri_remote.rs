//! The Siri Remote as a relative pointer during a tvOS stream.
//!
//! `ios_bridge/siri_remote.m` only installs the GameController handlers and forwards raw samples;
//! contact tracking, button edges and the queue live here so every platform can test them.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Mouse counts for a swipe across the whole clickpad, before the player's mouse speed. Meant to
/// cross roughly 40 % of a 1920 px desktop. It still needs tuning on hardware.
const COUNTS_PER_PAD_WIDTH: f32 = 800.0;
/// GameController reports each axis from -1 to 1.
const COUNTS_PER_UNIT: f32 = COUNTS_PER_PAD_WIDTH / 2.0;
/// Queued events at which further motion is merged into the last queued motion.
const QUEUE_CAPACITY: usize = 64;

/// One thing the captured remote did, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RemoteEvent {
    /// Relative finger travel, y down, in mouse counts before the player's mouse speed.
    Move { dx: f32, dy: f32 },
    /// A real buttonA edge. A button already held when armed gives nothing until it was let go.
    Button { down: bool },
    /// The remote disconnected or stopped matching. Always the last event of this capture.
    Lost,
}

/// Turns absolute pad positions into travel.
///
/// The pad reports (0, 0) when the finger lifts, and the micro gamepad has no dependable contact-end
/// callback of its own. A lift can also arrive as two callbacks, one axis snapping to 0 before the
/// other, so a sample in which exactly one axis just turned to 0 is held back: a following (0, 0)
/// drops it, anything else carries on from the last accepted position.
#[derive(Default)]
struct ContactTracker {
    /// Last position that motion was measured to; `None` between contacts.
    accepted: Option<(f32, f32)>,
    /// Previous sample, accepted or held.
    previous: (f32, f32),
    /// The first sample may have arrived before the other axis updated.
    landing: bool,
    /// The finger was already down at arm: that contact gives nothing until it lifts.
    ignored: bool,
}

impl ContactTracker {
    /// Travel in counts (y down) caused by this sample.
    fn sample(&mut self, x: f32, y: f32) -> Option<(f32, f32)> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        let previous = std::mem::replace(&mut self.previous, (x, y));
        if x == 0.0 && y == 0.0 {
            self.accepted = None;
            self.ignored = false;
            return None;
        }
        if self.ignored {
            return None;
        }
        let Some((from_x, from_y)) = self.accepted else {
            self.accepted = Some((x, y));
            self.landing = x == 0.0 || y == 0.0;
            return None;
        };
        if std::mem::take(&mut self.landing)
            && ((from_x == 0.0 && y == from_y) || (from_y == 0.0 && x == from_x))
        {
            self.accepted = Some((x, y));
            return None;
        }
        let snapped = (x == 0.0 && previous.0 != 0.0) || (y == 0.0 && previous.1 != 0.0);
        if snapped {
            return None;
        }
        self.accepted = Some((x, y));
        let delta = (
            (x - from_x) * COUNTS_PER_UNIT,
            (from_y - y) * COUNTS_PER_UNIT,
        );
        (delta != (0.0, 0.0)).then_some(delta)
    }
}

/// The remote's state at arm.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct Held {
    button: bool,
    /// The dpad was off centre.
    finger: bool,
}

/// What one armed capture has seen and not yet handed out.
struct Session {
    generation: u64,
    wake: fn(),
    contact: ContactTracker,
    pressed: bool,
    /// The button was down at arm; its release is not an edge the game saw begin.
    held_at_arm: bool,
    lost: bool,
    queue: VecDeque<RemoteEvent>,
}

impl Session {
    /// Appends, merging motion when the queue is full. Edges and `Lost` are always kept.
    fn push(&mut self, event: RemoteEvent) {
        if let RemoteEvent::Move { dx, dy } = event
            && self.queue.len() >= QUEUE_CAPACITY
            && let Some(RemoteEvent::Move { dx: x, dy: y }) = self.queue.back_mut()
        {
            *x += dx;
            *y += dy;
            return;
        }
        self.queue.push_back(event);
    }
}

/// The process's one capture slot.
#[derive(Default)]
struct Mailbox {
    session: Option<Session>,
    last_generation: u64,
}

impl Mailbox {
    const fn new() -> Self {
        Self {
            session: None,
            last_generation: 0,
        }
    }

    /// Takes the slot, unless a capture already holds it.
    fn open(&mut self, wake: fn()) -> Option<u64> {
        if self.session.is_some() {
            return None;
        }
        self.last_generation += 1;
        self.session = Some(Session {
            generation: self.last_generation,
            wake,
            contact: ContactTracker::default(),
            pressed: false,
            held_at_arm: false,
            lost: false,
            queue: VecDeque::new(),
        });
        Some(self.last_generation)
    }

    fn close(&mut self, generation: u64) {
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.generation == generation)
        {
            self.session = None;
        }
    }

    fn live(&mut self, generation: u64) -> Option<&mut Session> {
        self.session
            .as_mut()
            .filter(|s| s.generation == generation && !s.lost)
    }

    /// What was already down when the handlers went in.
    fn hold_at_arm(&mut self, generation: u64, held: Held) {
        if let Some(session) = self.live(generation) {
            session.held_at_arm = held.button;
            session.pressed = held.button;
            session.contact.ignored = held.finger;
        }
    }

    /// Runs one callback and returns the wake to call if the queue just became non-empty.
    fn deliver(&mut self, generation: u64, apply: impl FnOnce(&mut Session)) -> Option<fn()> {
        let session = self.live(generation)?;
        let was_empty = session.queue.is_empty();
        apply(session);
        (was_empty && !session.queue.is_empty()).then_some(session.wake)
    }

    fn motion(&mut self, generation: u64, x: f32, y: f32) -> Option<fn()> {
        self.deliver(generation, |session| {
            if let Some((dx, dy)) = session.contact.sample(x, y) {
                session.push(RemoteEvent::Move { dx, dy });
            }
        })
    }

    fn button(&mut self, generation: u64, down: bool) -> Option<fn()> {
        self.deliver(generation, |session| {
            if session.pressed == down {
                return;
            }
            session.pressed = down;
            if std::mem::take(&mut session.held_at_arm) {
                return;
            }
            session.push(RemoteEvent::Button { down });
        })
    }

    fn lost(&mut self, generation: u64) -> Option<fn()> {
        self.deliver(generation, |session| {
            // Cancel undelivered presses. The consumer releases any press it already sent.
            session.queue.clear();
            session.push(RemoteEvent::Lost);
            session.lost = true;
        })
    }

    fn drain(&mut self, generation: u64, out: &mut Vec<RemoteEvent>) {
        if let Some(session) = self.session.as_mut().filter(|s| s.generation == generation) {
            out.extend(session.queue.drain(..));
        }
    }
}

static MAILBOX: Mutex<Mailbox> = Mutex::new(Mailbox::new());

fn mailbox() -> MutexGuard<'static, Mailbox> {
    MAILBOX.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(target_os = "tvos")]
mod native {
    use super::{Held, mailbox};

    #[repr(C)]
    pub(super) struct Callbacks {
        motion: extern "C" fn(u64, f32, f32),
        button: extern "C" fn(u64, bool),
        lost: extern "C" fn(u64),
    }

    unsafe extern "C" {
        fn nj_siri_remote_available() -> bool;
        fn nj_siri_remote_arm(generation: u64, callbacks: Callbacks, held: *mut Held) -> bool;
        fn nj_siri_remote_disarm();
    }

    // Each wake runs after the lock is released.
    extern "C" fn motion(generation: u64, x: f32, y: f32) {
        let wake = mailbox().motion(generation, x, y);
        if let Some(wake) = wake {
            wake();
        }
    }

    extern "C" fn button(generation: u64, down: bool) {
        let wake = mailbox().button(generation, down);
        if let Some(wake) = wake {
            wake();
        }
    }

    extern "C" fn lost(generation: u64) {
        let wake = mailbox().lost(generation);
        if let Some(wake) = wake {
            wake();
        }
    }

    pub(super) fn available() -> bool {
        // SAFETY: takes nothing and only reads the connected controllers.
        unsafe { nj_siri_remote_available() }
    }

    /// Whether handlers were installed; `held` receives what was down at that moment.
    pub(super) fn arm(generation: u64, held: &mut Held) -> bool {
        let callbacks = Callbacks {
            motion,
            button,
            lost,
        };
        // SAFETY: `held` is live and laid out as the C struct for the whole call, and the
        // callbacks are static functions.
        unsafe { nj_siri_remote_arm(generation, callbacks, held) }
    }

    pub(super) fn disarm() {
        // SAFETY: restores whatever `arm` replaced and is harmless when nothing is armed.
        unsafe { nj_siri_remote_disarm() }
    }
}

#[cfg(not(target_os = "tvos"))]
mod native {
    pub(super) fn available() -> bool {
        false
    }

    pub(super) fn arm(_generation: u64, _held: &mut super::Held) -> bool {
        false
    }

    pub(super) fn disarm() {}
}

/// Whether a supported physical remote is connected now.
pub fn available() -> bool {
    native::available()
}

/// Process-wide exclusive hold on the remote's clickpad. Dropping it restores the remote and
/// discards what was still queued.
pub struct RemoteCapture {
    /// 0 for a test fake, which holds no slot.
    generation: u64,
    #[cfg(test)]
    scripted: VecDeque<RemoteEvent>,
    _not_send: std::marker::PhantomData<*mut ()>,
}

impl RemoteCapture {
    /// Installs the handlers. `wake` is called from a callback when the queue goes non-empty.
    pub fn arm(wake: fn()) -> Option<Self> {
        let generation = mailbox().open(wake)?;
        let mut held = Held::default();
        if !native::arm(generation, &mut held) {
            mailbox().close(generation);
            return None;
        }
        mailbox().hold_at_arm(generation, held);
        Some(Self::with_generation(generation))
    }

    fn with_generation(generation: u64) -> Self {
        Self {
            generation,
            #[cfg(test)]
            scripted: VecDeque::new(),
            _not_send: std::marker::PhantomData,
        }
    }

    /// Drains what happened since the last call, in order.
    pub fn poll(&mut self, out: &mut Vec<RemoteEvent>) {
        #[cfg(test)]
        out.extend(self.scripted.drain(..));
        mailbox().drain(self.generation, out);
    }

    /// A capture that yields `events` on the first poll and touches no shared or native state.
    #[cfg(test)]
    pub(crate) fn fake(events: impl IntoIterator<Item = RemoteEvent>) -> Self {
        let mut capture = Self::with_generation(0);
        capture.scripted.extend(events);
        capture
    }
}

impl Drop for RemoteCapture {
    fn drop(&mut self) {
        if self.generation != 0 {
            native::disarm();
            mailbox().close(self.generation);
        }
    }
}

#[cfg(test)]
mod tests;
