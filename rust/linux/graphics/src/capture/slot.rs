//! The hand-over from a capture's thread: always the newest picture, never a queue.
use super::GpuImage;
use crate::timing::Signal;
use anyhow::{Error, Result};
use std::{
    os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::Instant,
};

#[derive(Default)]
struct Latest {
    image: Option<GpuImage>,
    error: Option<Error>,
    started: bool,
}
/// What the capture's thread and its owner share.
pub(super) struct Slot {
    latest: Mutex<Latest>,
    signal: Signal,
    stop: AtomicBool,
    wake: OwnedFd,
    opening: Instant,
}
impl Slot {
    pub fn put(&self, mut image: GpuImage) {
        let mut latest = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        // A pointer that moved must not hide that the picture before it was new.
        if let Some(replaced) = latest.image.take() {
            image.desktop_updated |= replaced.desktop_updated;
        }
        latest.image = Some(image);
        let first = !std::mem::replace(&mut latest.started, true);
        drop(latest);
        let _ = self.signal.set();
        if first {
            let after_ms = self.opening.elapsed().as_secs_f64() * 1000.;
            tracing::info!(after_ms, "first picture captured");
        }
    }
    pub fn fail(&self, error: Error) {
        let mut latest = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        latest.error.get_or_insert(error);
        drop(latest);
        let _ = self.signal.set();
    }
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    fn wake(&self) {
        let one = 1u64.to_ne_bytes();
        // SAFETY: eight bytes from a live local.
        unsafe { libc::write(self.wake.as_raw_fd(), one.as_ptr().cast(), 8) };
    }
    /// Sleeps until `fd` can be read or the owner wants something. True when `fd` can be read.
    pub fn wait(&self, fd: BorrowedFd<'_>) -> bool {
        let mut fds = [fd.as_raw_fd(), self.wake.as_raw_fd()].map(|fd| libc::pollfd {
            fd,
            events: libc::POLLIN | libc::POLLPRI,
            revents: 0,
        });
        // SAFETY: two live entries.
        unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        if fds[1].revents != 0 {
            let mut count = [0u8; 8];
            // SAFETY: eight bytes into a live local.
            unsafe { libc::read(self.wake.as_raw_fd(), count.as_mut_ptr().cast(), 8) };
        }
        fds[0].revents != 0
    }
}

/// The realtime priority of a running capture's thread. A graphics driver that starts or compiles
/// must not do so with it: the kernel ends the process of a realtime thread that works for long
/// (#485).
pub(super) struct Realtime(Option<super::Priority>);
impl Realtime {
    fn new() -> Self {
        Self(Some(super::Priority::input()))
    }
    /// Opens something on the thread as an ordinary one.
    pub fn without<T>(&mut self, open: impl FnOnce() -> T) -> T {
        self.0 = None;
        let opened = open();
        *self = Self::new();
        opened
    }
}

/// A capture on its own thread.
pub(super) struct Runner {
    slot: Arc<Slot>,
    thread: Option<JoinHandle<()>>,
}
impl Runner {
    /// Runs `open` on a thread of its own and waits for its word, then goes on there with `run`,
    /// whose error ends the capture. The thread is realtime only during `run`, and what was opened
    /// is closed after the owner can read the error: a driver may take long for that.
    pub fn start<T: 'static>(
        name: &str,
        open: impl FnOnce(&Slot) -> Result<T> + Send + 'static,
        run: impl FnOnce(&Slot, &mut T, &mut Realtime) -> Result<()> + Send + 'static,
    ) -> Result<Self> {
        // SAFETY: a new descriptor, owned here alone.
        let wake = unsafe {
            let fd = libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK);
            anyhow::ensure!(fd >= 0, std::io::Error::last_os_error());
            OwnedFd::from_raw_fd(fd)
        };
        let slot = Arc::new(Slot {
            latest: Mutex::default(),
            signal: Signal::new()?,
            stop: AtomicBool::new(false),
            wake,
            opening: Instant::now(),
        });
        let (ready, opened) = mpsc::sync_channel(1);
        let shared = slot.clone();
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let mut capture = match open(&shared) {
                    Ok(capture) => capture,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                let _ = ready.send(Ok(()));
                // Declared after the capture, so it is gone before that closes.
                let mut priority = Realtime::new();
                if let Err(error) = run(&shared, &mut capture, &mut priority) {
                    shared.fail(error);
                }
            })?;
        let runner = Self {
            slot,
            thread: Some(thread),
        };
        opened
            .recv()
            .map_err(|_| anyhow::anyhow!("the capture ended while it opened"))??;
        Ok(runner)
    }
    pub fn take(&self) -> Result<Option<GpuImage>> {
        let mut latest = self
            .slot
            .latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match latest.error.take() {
            Some(error) => Err(error),
            None => Ok(latest.image.take()),
        }
    }
    pub fn signal(&self) -> &Signal {
        &self.slot.signal
    }
    /// Lets the thread look at what it was told.
    pub fn wake(&self) {
        self.slot.wake();
    }
}
impl Drop for Runner {
    fn drop(&mut self) {
        self.slot.stop.store(true, Ordering::Release);
        self.slot.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Every capture opens and runs through [`Runner::start`], so this holds for the test of the encoder
/// in `compositor::settle` too, which is part of its `open`. It does not see a capture that raises
/// its thread by itself, nor work for the driver that is put into `run` outside of
/// [`Realtime::without`].
#[test]
fn a_capture_is_realtime_only_while_it_runs() {
    let (tell, told) = mpsc::channel();
    let runner = Runner::start(
        "test order",
        |_| Ok(realtime()),
        move |_, opening, priority| {
            let running = realtime();
            let reopening = priority.without(realtime);
            let asked = priority.0.is_some();
            let _ = tell.send((*opening, running, reopening, asked, realtime()));
            Ok(())
        },
    );
    let _runner = runner.unwrap();
    let (opening, running, reopening, asked, again) = told.recv().unwrap();
    assert!(!opening && !reopening && asked);
    if !running {
        eprintln!("not run: no realtime priority here");
    } else if !again {
        // rtkit grants only so many requests in a while.
        eprintln!("not run: the second request for realtime priority was refused");
    }
}
#[cfg(test)]
fn realtime() -> bool {
    // SAFETY: only reads the calling thread's policy.
    let policy = unsafe { libc::sched_getscheduler(0) };
    policy & !libc::SCHED_RESET_ON_FORK != libc::SCHED_OTHER
}
#[test]
fn the_owner_reads_the_error_before_the_capture_closes() {
    use std::time::Duration;
    /// A capture whose driver takes long to close.
    struct Slow(mpsc::Receiver<()>, mpsc::Sender<bool>);
    impl Drop for Slow {
        fn drop(&mut self) {
            let _ = self.1.send(realtime());
            let _ = self.0.recv_timeout(Duration::from_secs(10));
        }
    }
    let (close, closes) = mpsc::channel();
    let (tell, told) = mpsc::channel();
    let runner = Runner::start(
        "test end",
        move |_| Ok(Slow(closes, tell)),
        |_, _, _| anyhow::bail!("the end"),
    )
    .unwrap();
    let closing_realtime = told.recv().unwrap();
    let read = runner.take();
    close.send(()).unwrap();
    assert_eq!(read.err().unwrap().to_string(), "the end");
    assert!(!closing_realtime);
}
