//! What a buffer goes back to the desktop with, on the fences and timelines of this PC's GPU. The
//! desktop is `csrc/cast_test.c`, everything else is what a stream uses.
use super::*;
use crate::copy::{
    Copier, Outcome,
    tests::{XR24, node, picture, rl_test_fence},
};
use rubylight_linux_wlcapture::Allocated;
use std::{cell::Cell, fs::File, time::Duration};

thread_local!(static RETURNED: Cell<u32> = const { Cell::new(0) });
/// Instead of PipeWire's own, in this test program alone.
#[unsafe(no_mangle)]
extern "C" fn pw_stream_queue_buffer(_stream: *mut c_void, _buffer: *mut c_void) -> c_int {
    RETURNED.set(RETURNED.get() + 1);
    0
}
#[unsafe(no_mangle)]
extern "C" fn pw_thread_loop_lock(_loop: *mut c_void) {}
#[unsafe(no_mangle)]
extern "C" fn pw_thread_loop_unlock(_loop: *mut c_void) {}

unsafe extern "C" {
    fn rl_test_open(dmabuf: c_int, node: c_int) -> *mut c_void;
    fn rl_test_close(desktop: *mut c_void);
    fn rl_test_draw(desktop: *mut c_void, drawn: bool, unscheduled: bool, to: *mut Raw) -> bool;
    fn rl_test_released(desktop: *mut c_void) -> c_int;
    fn rl_test_unscheduled(desktop: *const c_void) -> bool;
}

/// A desktop with a single buffer.
struct Desktop {
    /// Also the cast, which comes first in it.
    own: NonNull<c_void>,
    open: Arc<Open>,
    _gpu: File,
    _buffer: Allocated,
}
impl Desktop {
    fn new(timelines: bool) -> Option<Self> {
        let Some((gpu, gbm)) = node() else {
            println!("skipped: no GPU here");
            return None;
        };
        let buffer = gbm.allocate(64, 64, XR24, &[0]).unwrap();
        let points = if timelines { gpu.as_raw_fd() } else { -1 };
        // SAFETY: both files live as long as the desktop.
        let own = unsafe { rl_test_open(buffer.fds[0].as_raw_fd(), points) };
        let Some(own) = NonNull::new(own) else {
            println!("skipped: this GPU, or the PipeWire this was built with, has no timelines");
            return None;
        };
        Some(Self {
            own,
            open: Arc::new(Open(Mutex::new(Some(own)))),
            _gpu: gpu,
            _buffer: buffer,
        })
    }
    fn draw(&self, drawn: bool, unscheduled: bool) -> Buffer {
        RETURNED.set(0);
        let mut raw = std::mem::MaybeUninit::uninit();
        // SAFETY: a live desktop, and `true` fills the picture.
        let raw = unsafe {
            assert!(rl_test_draw(
                self.own.as_ptr(),
                drawn,
                unscheduled,
                raw.as_mut_ptr()
            ));
            raw.assume_init()
        };
        Buffer {
            raw,
            from: Origin::Desktop(self.open.clone()),
            drawn: OnceLock::new(),
        }
    }
    /// What the next drawing into the buffer waits for, `None` when it would wait for ever.
    fn released(&self) -> Option<OwnedFd> {
        // SAFETY: a live desktop; the fence is new.
        unsafe {
            let fence = rl_test_released(self.own.as_ptr());
            (fence >= 0).then(|| OwnedFd::from_raw_fd(fence))
        }
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: closed once, after its pictures.
        unsafe { rl_test_close(self.own.as_ptr()) };
    }
}
fn fence(raw: &Raw) -> c_int {
    // SAFETY: a whole picture with its memory.
    unsafe { rl_cast_fence(raw) }
}

#[test]
fn a_buffer_nobody_read_goes_back_released_unless_the_desktop_expects_no_release() {
    let Some(desktop) = Desktop::new(true) else {
        return;
    };
    for (read, unscheduled) in [(false, false), (true, false), (false, true), (true, true)] {
        let buffer = Arc::new(desktop.draw(true, unscheduled));
        if read {
            let frame = Frame {
                data: buffer.clone(),
                cursor: None,
                separated: false,
                desktop_updated: true,
            };
            frame.wait_drawn().unwrap();
        }
        assert!(desktop.released().is_none(), "released while it is held");
        drop(buffer);
        assert_eq!(RETURNED.get(), 1);
        // KWin sets no mark and draws again only into a released buffer.
        let expected = read || !unscheduled;
        let released = desktop.released();
        assert_eq!(released.is_some(), expected, "{read} {unscheduled}");
        assert!(released.is_none_or(|fence| wait(fence.as_fd(), 0)));
        // SAFETY: a live desktop.
        let mark = unsafe { rl_test_unscheduled(desktop.own.as_ptr()) };
        assert_eq!(mark, !expected);
    }
}

#[test]
fn a_copy_waits_for_the_drawing_of_its_own_picture() {
    let Some(desktop) = Desktop::new(true) else {
        return;
    };
    let first = desktop.draw(true, false);
    // SAFETY: a new fence.
    let drawn = unsafe { OwnedFd::from_raw_fd(fence(&first.raw)) };
    assert!(wait(drawn.as_fd(), 0));
    drop(first);
    // The picture before was drawn, this one is not.
    assert!(fence(&desktop.draw(false, false).raw) < 0);
}

/// Copies of large pictures keep the GPU busy, so that their fences are open for a while.
#[test]
fn the_desktops_next_drawing_waits_for_the_copy() {
    let Some((gpu, gbm)) = node() else {
        return println!("skipped: no GPU here");
    };
    let large = gbm.allocate(3840, 2160, XR24, &[0]).unwrap();
    let large = picture(&large, 1);
    let mut copier = Copier::new(Some(gpu));
    let until = Instant::now() + Duration::from_secs(5);
    // SAFETY: a whole picture.
    while let Outcome::Original = copier.run(&large, || unsafe { rl_test_fence(&large) }) {
        if let Some(crate::Copying::Off(why)) = copier.note() {
            return println!("skipped: no copies here: {why}");
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(2));
    }
    for timelines in [false, true] {
        let Some(desktop) = Desktop::new(timelines) else {
            continue;
        };
        let mut open = 0;
        for _ in 0..20 {
            let (mut busy, mut copied) = (vec![], None);
            let copy = desktop.draw(true, false).or_copy(|raw| {
                // Not of `raw` itself, to which a driver may add its work's fence as well.
                for _ in 0..3 {
                    busy.push(copier.run(&large, || fence(raw)));
                }
                let outcome = copier.run(&large, || fence(raw));
                if let Outcome::Copied(_, _, fence @ 0..) = &outcome {
                    // SAFETY: an open file, copied for this test.
                    copied = Some(unsafe { OwnedFd::from_raw_fd(libc::dup(*fence)) });
                }
                outcome
            });
            assert!(matches!(copy.unwrap().from, Origin::Copy { .. }));
            assert_eq!(RETURNED.get(), 1, "the buffer is back at once, and once");
            let next = desktop.released().expect("a release");
            let early = wait(next.as_fd(), 0);
            // Asked last: what is open now was open before.
            if copied
                .as_ref()
                .is_some_and(|copied| !wait(copied.as_fd(), 0))
            {
                assert!(!early, "drawn over while the copy reads");
                open += 1;
            }
            assert!(wait(next.as_fd(), 1000));
            for outcome in busy {
                if let Outcome::Copied(raw, copies, fence) = outcome {
                    // SAFETY: a copy that nobody reads, and its own fence.
                    unsafe {
                        rl_copy_free(&raw);
                        libc::close(fence);
                    }
                    drop(copies);
                }
            }
        }
        println!("timelines {timelines}: {open} of 20 copies were still under way");
        if open == 0 {
            println!("skipped: this GPU was done with every copy before the test could look");
        }
    }
}
