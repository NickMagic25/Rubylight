//! Puts a realtime thread back to normal scheduling before the kernel ends the process for it.
//!
//! The soft limit alone does not save the host. The kernel sends its signal when the thread
//! returns from a system call: one that stays in a driver for longer goes past the hard limit
//! first. And PipeWire, which sets the same limit for itself, makes both equal, after which no
//! signal is sent at all.
use super::{REALTIME, RESET_ON_FORK, limit_realtime, make_realtime, recovery, set_policy};
use std::{
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread::Thread,
    time::Duration,
};

/// CPU without a pause after which a thread is put back. The kernel's end comes at 200 ms, and a
/// run is noticed up to one [`IDLE`] and one [`BUSY`] late.
const LIMIT: Duration = Duration::from_millis(80);
/// How often the threads are looked at while one of them works, and otherwise.
const BUSY: Duration = Duration::from_millis(20);
const IDLE: Duration = Duration::from_millis(30);
/// CPU below which a thread's pauses are not read again, which takes a look into /proc.
const WORTH: Duration = Duration::from_millis(15);
/// The most that rtkit grants: above every thread it watches but the audio thread. That one is its
/// equal, or above it where PipeWire raised it by itself.
const PRIORITY: i32 = 20;

static WATCHER: OnceLock<Option<(Thread, i32)>> = OnceLock::new();

/// Has the realtime threads watched from now on. For the thread that raised one.
pub(super) fn wake() {
    let watcher = WATCHER.get_or_init(|| {
        let (tell, told) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("rt-watch".into())
            .spawn(move || {
                let _ = tell.send(super::thread_id());
                watch();
            })
            .ok()?;
        Some((thread.thread().clone(), told.recv().ok()?))
    });
    let Some((thread, id)) = watcher else {
        return;
    };
    // Asked for here, so that a slow rtkit never keeps the watcher from its work.
    static RAISED: AtomicBool = AtomicBool::new(false);
    if !RAISED.swap(true, Ordering::AcqRel) && !make_realtime(*id, PRIORITY) {
        RAISED.store(false, Ordering::Release);
    }
    thread.unpark();
}

fn watch() {
    let mut runs = [const { Run::NONE }; REALTIME.len()];
    loop {
        let (mut any, mut busy) = (false, false);
        for (slot, run) in REALTIME.iter().zip(&mut runs) {
            let thread = slot.load(Ordering::Acquire);
            if thread == 0 {
                *run = Run::NONE;
                continue;
            }
            any = true;
            let Some(cpu) = cpu(thread) else {
                *run = Run::NONE;
                continue;
            };
            busy |= run.advance(thread, cpu, || pauses(thread));
            if run.length() >= LIMIT {
                if is_realtime(thread) {
                    let _ = set_policy(thread, libc::SCHED_OTHER | RESET_ON_FORK, 0);
                    recovery::notify();
                }
                // It may get its priority back, and then starts from nothing.
                *run = Run::NONE;
            }
        }
        if !any {
            std::thread::park();
            continue;
        }
        // PipeWire moves the soft limit up to the hard one whenever it opens a connection.
        let _ = limit_realtime(false);
        std::thread::sleep(if busy { BUSY } else { IDLE });
    }
}

/// What a thread has computed since it last went to sleep.
struct Run {
    thread: i32,
    /// How often it had gone to sleep when that was last read, and its CPU time then.
    pauses: Option<u64>,
    read: Duration,
    /// Its CPU time when it was first seen with that many pauses.
    start: Duration,
}
impl Run {
    const NONE: Self = Self {
        thread: 0,
        pauses: None,
        read: Duration::ZERO,
        start: Duration::ZERO,
    };
    /// Takes the thread's CPU time. True while it works enough to be looked at often.
    fn advance(
        &mut self,
        thread: i32,
        cpu: Duration,
        pauses: impl FnOnce() -> Option<u64>,
    ) -> bool {
        if self.thread != thread {
            *self = Self {
                thread,
                pauses: pauses(),
                read: cpu,
                start: cpu,
            };
            return true;
        }
        if cpu.saturating_sub(self.read) < WORTH {
            return false;
        }
        let now = pauses();
        if now.is_none() || now != self.pauses {
            self.start = cpu;
            self.pauses = now;
        }
        self.read = cpu;
        true
    }
    fn length(&self) -> Duration {
        self.read.saturating_sub(self.start)
    }
}

/// The CPU time of a thread of this process, `None` once it has ended.
pub(super) fn cpu(thread: i32) -> Option<Duration> {
    // The kernel's MAKE_THREAD_CPUCLOCK with CPUCLOCK_SCHED.
    let clock = (!thread << 3) | 6;
    // SAFETY: the structure is live, and a clock without a thread is an error.
    unsafe {
        let mut time: libc::timespec = std::mem::zeroed();
        (libc::clock_gettime(clock, &mut time) == 0)
            .then(|| Duration::new(time.tv_sec as u64, time.tv_nsec as u32))
    }
}
/// How often a thread has gone to sleep. Being pushed aside is no pause: the kernel counts on.
fn pauses(thread: i32) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/self/task/{thread}/status")).ok()?;
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("voluntary_ctxt_switches:"))?;
    line.trim().parse().ok()
}
pub(super) fn is_realtime(thread: i32) -> bool {
    // SAFETY: only reads the policy, and a thread that ended is an error.
    let policy = unsafe { libc::sched_getscheduler(thread) } & !RESET_ON_FORK;
    // PipeWire makes its data thread realtime too, as the other kind.
    matches!(policy, libc::SCHED_RR | libc::SCHED_FIFO)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::{RT_HARD_US, Raised};
    use std::time::Instant;

    const fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn only_work_without_a_pause_adds_up() {
        let mut run = Run::NONE;
        run.advance(7, ms(500), || Some(3));
        assert_eq!(run.length(), ms(0));
        // Four looks at a thread that never sleeps.
        for turn in 1..=4 {
            assert!(run.advance(7, ms(500 + 20 * turn), || Some(3)));
        }
        assert_eq!(run.length(), ms(80));
        // A thread that sleeps between pictures starts again each time.
        for turn in 1..=40 {
            run.advance(7, ms(580 + 20 * turn), || Some(3 + turn));
            assert_eq!(run.length(), ms(0));
        }
        // Little work is not worth a look into /proc.
        run.advance(7, ms(1385), || panic!("read"));
        // The number belongs to another thread now.
        run.advance(8, ms(9000), || Some(43));
        assert_eq!(run.length(), ms(0));
    }

    /// Runs `work` on a realtime thread, or says that there is no such priority here. The kernel
    /// ends the whole test process if the thread is not put back in time.
    fn survives(work: impl FnOnce() + Send + 'static) {
        let _turn = crate::sched::tests::alone();
        std::thread::spawn(|| {
            let raised = Raised::realtime(5);
            if !raised.is_realtime() {
                eprintln!("not run: no realtime priority here");
                return;
            }
            // SAFETY: a live structure. The kernel's end stays at 200 ms, as rtkit asks for.
            unsafe {
                let limit = libc::rlimit {
                    rlim_cur: RT_HARD_US,
                    rlim_max: RT_HARD_US,
                };
                assert_eq!(libc::setrlimit(libc::RLIMIT_RTTIME, &limit), 0);
            }
            work();
            assert!(!is_realtime(crate::sched::thread_id()));
        })
        .join()
        .unwrap();
    }

    /// PipeWire's limit: the soft one is as high as the hard one, so no signal comes (#485).
    #[test]
    fn a_busy_thread_does_not_end_the_host_at_pipewires_limit() {
        survives(|| {
            let start = Instant::now();
            while start.elapsed() < ms(600) {
                std::hint::black_box(0);
            }
        });
    }

    /// The signal waits for the system call to end, and by then the hard limit has passed (#485).
    #[test]
    fn a_thread_stuck_in_a_driver_does_not_end_the_host() {
        survives(|| {
            // Random bytes, again and again into the same place, in one call.
            let mut room = vec![0u8; 1 << 20];
            let parts = [libc::iovec {
                iov_base: room.as_mut_ptr().cast(),
                iov_len: room.len(),
            }; 512];
            let source = std::fs::File::open("/dev/urandom").unwrap();
            let start = Instant::now();
            // SAFETY: every part is the same live buffer, which nothing else reads meanwhile.
            let read = unsafe {
                libc::readv(
                    std::os::fd::AsRawFd::as_raw_fd(&source),
                    parts.as_ptr(),
                    parts.len() as i32,
                )
            };
            assert!(read > 0);
            eprintln!("{read} bytes in one call of {:?}", start.elapsed());
        });
    }
}
