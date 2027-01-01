//! Thread priority: `SCHED_RR` where the process may, else through rtkit, else a lower nice value.
mod recovery;
mod watch;
use std::sync::{
    LazyLock, Mutex, Once,
    atomic::{AtomicI32, Ordering},
};

const RESET_ON_FORK: i32 = 0x4000_0000;

fn thread_id() -> i32 {
    // SAFETY: gettid has no preconditions.
    unsafe { libc::gettid() }
}

/// `thread` 0 is the calling one.
fn set_policy(thread: i32, policy: i32, priority: i32) -> std::io::Result<()> {
    let param = libc::sched_param {
        sched_priority: priority,
    };
    // SAFETY: the parameter is live, and a thread that ended is an error.
    if unsafe { libc::sched_setscheduler(thread, policy, &param) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Realtime threads of this process, for [`overrun`]; 0 is a free slot.
static REALTIME: [AtomicI32; 64] = [const { AtomicI32::new(0) }; 64];
/// Uninterrupted realtime CPU after which a thread is put back to normal scheduling, and after
/// which the kernel kills the process. rtkit asks for a hard limit of at most 200 ms.
const RT_SOFT_US: u64 = 100_000;
const RT_HARD_US: u64 = 200_000;

/// SIGXCPU: some realtime thread ran [`RT_SOFT_US`] without blocking. The signal goes to the
/// process, so every raised thread is put back to normal scheduling, whichever one runs this.
extern "C" fn overrun(_signal: i32) {
    // SAFETY: only system calls and atomics, which a signal handler may use; errno is put back.
    unsafe {
        let errno = *libc::__errno_location();
        let param = libc::sched_param { sched_priority: 0 };
        for slot in &REALTIME {
            let thread = slot.load(Ordering::Acquire);
            if thread != 0 {
                libc::syscall(
                    libc::SYS_sched_setscheduler,
                    thread,
                    libc::SCHED_OTHER | RESET_ON_FORK,
                    &raw const param,
                );
            }
        }
        // The kernel moved the soft limit a second up when it sent the signal.
        let mut limit: libc::rlimit64 = std::mem::zeroed();
        let none = std::ptr::null::<libc::rlimit64>();
        if libc::syscall(
            libc::SYS_prlimit64,
            0,
            libc::RLIMIT_RTTIME,
            none,
            &raw mut limit,
        ) == 0
        {
            limit.rlim_cur = RT_SOFT_US;
            let unused = std::ptr::null_mut::<libc::rlimit64>();
            libc::syscall(
                libc::SYS_prlimit64,
                0,
                libc::RLIMIT_RTTIME,
                &raw const limit,
                unused,
            );
        }
        recovery::notify();
        *libc::__errno_location() = errno;
    }
}
/// Bounds how long a realtime thread runs without blocking, before the first one is made. With
/// `hard` the kernel's own limit goes down too, which rtkit requires and which cannot be undone.
fn limit_realtime(hard: bool) -> std::io::Result<()> {
    static HANDLER: Once = Once::new();
    // SAFETY: the handler is async-signal-safe and the structures are live and initialised.
    unsafe {
        HANDLER.call_once(|| {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = overrun as extern "C" fn(i32) as usize;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(libc::SIGXCPU, &action, std::ptr::null_mut());
        });
        let mut limit: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_RTTIME, &mut limit) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        if hard {
            limit.rlim_max = limit.rlim_max.min(RT_HARD_US);
        }
        limit.rlim_cur = RT_SOFT_US.min(limit.rlim_max);
        if libc::setrlimit(libc::RLIMIT_RTTIME, &limit) != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}
/// For a child between fork and exec: the games a host starts have no handler for the soft
/// limit, whose signal would end them.
pub(crate) fn restore_child_limit() {
    // SAFETY: async-signal-safe system calls on a live structure.
    unsafe {
        let mut limit: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_RTTIME, &mut limit) == 0 && limit.rlim_cur < limit.rlim_max
        {
            limit.rlim_cur = limit.rlim_max;
            libc::setrlimit(libc::RLIMIT_RTTIME, &limit);
        }
    }
}

/// rtkit on the system bus: it grants real-time priority to desktop processes that limit
/// themselves with RLIMIT_RTTIME, without any capability.
fn rtkit(priority: i32, thread: i32) -> Result<(), String> {
    static BUS: LazyLock<Mutex<Option<zbus::blocking::Connection>>> =
        LazyLock::new(|| Mutex::new(zbus::blocking::Connection::system().ok()));
    let bus = BUS.lock().unwrap_or_else(|e| e.into_inner());
    let bus = bus.as_ref().ok_or("no system bus")?;
    const SERVICE: &str = "org.freedesktop.RealtimeKit1";
    const PATH: &str = "/org/freedesktop/RealtimeKit1";
    let pid = u64::from(std::process::id());
    if priority < 0 {
        bus.call_method(
            Some(SERVICE),
            PATH,
            Some(SERVICE),
            "MakeThreadHighPriorityWithPID",
            &(pid, thread as u64, priority),
        )
    } else {
        limit_realtime(true).map_err(|e| e.to_string())?;
        bus.call_method(
            Some(SERVICE),
            PATH,
            Some(SERVICE),
            "MakeThreadRealtimeWithPID",
            &(pid, thread as u64, priority as u32),
        )
    }
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Makes a thread of this process realtime. It is in the table first, so that an overrun always
/// finds it; a thread the table has no room for stays an ordinary one.
fn raise(thread: i32, priority: i32) -> Option<usize> {
    enter(thread, priority, || make_realtime(thread, priority))
}
/// As [`raise`], where `realtime` sees to the priority and says whether the thread has it.
fn enter(thread: i32, priority: i32, realtime: impl FnOnce() -> bool) -> Option<usize> {
    recovery::start();
    let slot = REALTIME.iter().position(|slot| {
        slot.compare_exchange(0, thread, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
    })?;
    let realtime = realtime();
    if realtime {
        recovery::arm(slot, priority);
        watch::wake();
    } else {
        REALTIME[slot].store(0, Ordering::Release);
    }
    realtime.then_some(slot)
}
fn make_realtime(thread: i32, priority: i32) -> bool {
    #[cfg(test)]
    if !tests::granted() {
        return false;
    }
    (limit_realtime(false).is_ok()
        && set_policy(thread, libc::SCHED_RR | RESET_ON_FORK, priority).is_ok())
        || rtkit(priority, thread).is_ok()
}

/// Threads that a library started in this process, realtime while this lives.
///
/// A realtime thread that spins until such a helper has done its part never ends when both are on
/// the same CPU: the helper waits for that CPU, and the scheduler moves it only by chance.
#[derive(Debug)]
pub struct Helpers {
    /// None where the threads keep their priority once nothing needs it.
    name: Option<String>,
    raised: Vec<i32>,
}
/// Helper threads that are realtime: the thread, its place in `REALTIME`, and how many need it.
/// Encoders on one graphics device share the driver's thread. An audio cycle waits for this lock, so
/// nobody holds it while rtkit answers.
static HELPERS: Mutex<Vec<(i32, usize, usize)>> = Mutex::new(Vec::new());
impl Helpers {
    /// The threads called `name`, realtime until the last holder is gone. `priority` has to be above that of the
    /// threads which wait for them: equal ones take turns only every 100 ms.
    pub fn realtime(name: &str, priority: i32) -> Self {
        // Two encoders that start together must not both raise a thread.
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let raised = std::fs::read_dir("/proc/self/task")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
            .filter(|thread| is_called(*thread, name))
            .filter(|thread| Self::hold(*thread, || raise(*thread, priority)))
            .collect();
        Self {
            name: Some(name.to_owned()),
            raised,
        }
    }
    /// The calling thread, watched while this lives; that may be dropped on another thread. It
    /// keeps its priority, and one that has it already asks for nothing: rtkit grants 25 requests
    /// in 20 seconds, of which each start of a stream takes about a dozen.
    pub(crate) fn current(priority: i32) -> Self {
        let thread = thread_id();
        let held = Self::hold(thread, || {
            enter(thread, priority, || {
                (watch::is_realtime(thread) && limit_realtime(false).is_ok())
                    || make_realtime(thread, priority)
            })
        });
        Self {
            name: None,
            raised: held.then_some(thread).into_iter().collect(),
        }
    }
    /// Counts one more that needs the thread; `enter` has it entered in `REALTIME` for the first.
    fn hold(thread: i32, enter: impl FnOnce() -> Option<usize>) -> bool {
        let helpers = || HELPERS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(helper) = helpers().iter_mut().find(|helper| helper.0 == thread) {
            helper.2 += 1;
            return true;
        }
        let slot = enter();
        helpers().extend(slot.map(|slot| (thread, slot, 1)));
        slot.is_some()
    }
    pub fn count(&self) -> usize {
        self.raised.len()
    }
}
impl Drop for Helpers {
    fn drop(&mut self) {
        let mut helpers = HELPERS.lock().unwrap_or_else(|e| e.into_inner());
        for thread in &self.raised {
            let Some(at) = helpers.iter().position(|helper| helper.0 == *thread) else {
                continue;
            };
            helpers[at].2 -= 1;
            if helpers[at].2 > 0 {
                continue;
            }
            let (_, slot, _) = helpers.swap_remove(at);
            recovery::arm(slot, 0);
            // It may have ended with what it worked for, and its number may be another's now.
            if let Some(name) = &self.name
                && is_called(*thread, name)
            {
                let _ = set_policy(*thread, libc::SCHED_OTHER | RESET_ON_FORK, 0);
            }
            REALTIME[slot].store(0, Ordering::Release);
        }
    }
}
fn is_called(thread: i32, name: &str) -> bool {
    std::fs::read_to_string(format!("/proc/self/task/{thread}/comm"))
        .is_ok_and(|comm| comm.trim_end() == name)
}

/// The calling thread above ordinary work while this lives.
#[derive(Debug)]
pub struct Raised {
    thread: i32,
    realtime: bool,
    nice: Option<i32>,
    slot: Option<usize>,
}
impl Raised {
    /// `SCHED_RR` at `priority` (1 to 20 are what rtkit grants), else the nicest value allowed.
    pub fn realtime(priority: i32) -> Self {
        let thread = thread_id();
        let mut raised = Self {
            thread,
            realtime: false,
            nice: None,
            slot: None,
        };
        raised.slot = raise(thread, priority);
        raised.realtime = raised.slot.is_some();
        if !raised.realtime {
            // SAFETY: both calls only take this thread's id.
            unsafe {
                let before = libc::getpriority(libc::PRIO_PROCESS, thread as u32);
                let nicer = |nice| {
                    nice < before && libc::setpriority(libc::PRIO_PROCESS, thread as u32, nice) == 0
                };
                if nicer(-15)
                    || (before > -15 && rtkit(-15, thread).is_ok())
                    || nicer(-11)
                    || nicer(-5)
                {
                    raised.nice = Some(before);
                }
            }
            static SAID: std::sync::Once = std::sync::Once::new();
            if raised.nice.is_none() {
                SAID.call_once(|| {
                    tracing::warn!(
                        "stream threads run at normal priority: neither CAP_SYS_NICE nor rtkit is available. Install rtkit, or give the service LimitRTPRIO, to keep frame pacing steady under load"
                    );
                });
            }
        }
        raised
    }
    pub fn is_realtime(&self) -> bool {
        self.realtime
    }
}
impl Drop for Raised {
    fn drop(&mut self) {
        // The guard may outlive a move to another thread only by mistake; then the thread keeps
        // its priority and its place in the table.
        if self.thread != thread_id() {
            return;
        }
        if let Some(slot) = self.slot {
            recovery::arm(slot, 0);
            // rtkit sets the reset-on-fork flag, which only a privileged process may clear.
            if let Err(error) = set_policy(0, libc::SCHED_OTHER | RESET_ON_FORK, 0) {
                tracing::warn!(%error, "a thread could not return to normal priority");
            }
        } else if let Some(nice) = self.nice {
            // SAFETY: restores this thread's own nice value.
            unsafe { libc::setpriority(libc::PRIO_PROCESS, self.thread as u32, nice) };
        }
        if let Some(slot) = self.slot {
            REALTIME[slot].store(0, Ordering::Release);
        }
    }
}

/// Lowers the calling thread for good: nice 10, best-effort I/O at its lowest level.
pub fn lower_current_thread() {
    set_background(10, (2 << 13) | 7);
}
pub(crate) fn set_background(nice: i32, io: i32) {
    const IOPRIO_WHO_PROCESS: i32 = 1;
    // SAFETY: both calls only change the calling thread.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, thread_id() as u32, nice);
        libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, 0, io);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::Cell,
        time::{Duration, Instant},
    };

    thread_local! {
        /// How often this thread asked for realtime priority, and whether it gets an answer.
        static ASKED: Cell<u32> = const { Cell::new(0) };
        static GRANT: Cell<fn() -> bool> = const { Cell::new(|| true) };
    }
    pub(super) fn granted() -> bool {
        ASKED.set(ASKED.get() + 1);
        GRANT.get()()
    }
    /// From now on for the requests of the calling thread.
    pub(super) fn answer(grant: fn() -> bool) {
        GRANT.set(grant);
    }

    /// The signal puts every raised thread of the process back, so these tests take turns.
    pub(super) fn alone() -> std::sync::MutexGuard<'static, ()> {
        static TURN: Mutex<()> = Mutex::new(());
        TURN.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn policy() -> i32 {
        // SAFETY: 0 is the calling thread.
        unsafe { libc::sched_getscheduler(0) }
    }
    /// How often the calling thread has gone to sleep.
    fn pauses() -> i64 {
        // SAFETY: the structure is live and all zeroes are valid.
        unsafe {
            let mut usage: libc::rusage = std::mem::zeroed();
            assert_eq!(libc::getrusage(libc::RUSAGE_THREAD, &mut usage), 0);
            usage.ru_nvcsw
        }
    }
    /// Skips, saying so, where neither the kernel nor rtkit grants realtime priority.
    #[test]
    fn a_busy_realtime_thread_is_demoted_and_the_process_lives() {
        let _turn = alone();
        // Twice: the kernel raises the soft limit each time, and the second overrun would kill
        // the process if the handler did not put it back.
        for _ in 0..2 {
            let ran = std::thread::spawn(|| {
                let raised = Raised::realtime(5);
                if !raised.is_realtime() {
                    return None;
                }
                assert_eq!(policy() & !RESET_ON_FORK, libc::SCHED_RR);
                // Another test that starts a program write-protects this process's memory, and a
                // page fault that waits for it is a pause: the kernel counts from 0 again.
                let end = Instant::now() + Duration::from_secs(20);
                let (mut start, mut paused) = (Instant::now(), pauses());
                while start.elapsed() < Duration::from_millis(600) && Instant::now() < end {
                    let spin = Instant::now();
                    while spin.elapsed() < Duration::from_millis(10) {
                        std::hint::black_box(0);
                    }
                    if paused != pauses() {
                        (start, paused) = (Instant::now(), pauses());
                    }
                }
                Some(policy() & !RESET_ON_FORK)
            })
            .join()
            .unwrap();
            match ran {
                None => eprintln!("not run: no realtime priority here"),
                Some(after) => assert_eq!(after, libc::SCHED_OTHER),
            }
        }
    }
    #[test]
    fn a_sleeping_peer_recovers_only_once_after_an_overrun() {
        let _turn = alone();
        let (ready, raised) = std::sync::mpsc::channel();
        let (end, wait) = std::sync::mpsc::channel::<()>();
        let peer = std::thread::spawn(move || {
            let priority = Raised::realtime(5);
            ready.send(priority.is_realtime().then(thread_id)).unwrap();
            let _ = wait.recv();
        });
        if let Some(tid) = raised.recv().unwrap() {
            // SAFETY: the thread stays alive until the sender is dropped.
            let policy = || unsafe { libc::sched_getscheduler(tid) & !RESET_ON_FORK };
            overrun(libc::SIGXCPU);
            assert_eq!(policy(), libc::SCHED_OTHER);
            let start = Instant::now();
            while policy() == libc::SCHED_OTHER && start.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(10));
            }
            eprintln!(
                "sleeping peer after {:?}: policy {}",
                start.elapsed(),
                policy()
            );
            assert_eq!(policy(), libc::SCHED_RR);
            overrun(libc::SIGXCPU);
            std::thread::sleep(Duration::from_millis(400));
            assert_eq!(policy(), libc::SCHED_OTHER);
        } else {
            eprintln!("not run: no realtime priority here");
        }
        drop(end);
        peer.join().unwrap();
    }
    #[test]
    fn a_thread_returns_to_normal_priority() {
        let _turn = alone();
        std::thread::spawn(|| {
            drop(Raised::realtime(5));
            assert_eq!(policy() & !RESET_ON_FORK, libc::SCHED_OTHER);
        })
        .join()
        .unwrap();
    }
    /// PipeWire's data thread, which outlives the streams.
    #[test]
    fn a_thread_that_kept_its_priority_asks_only_once() {
        let _turn = alone();
        std::thread::spawn(|| {
            let watched = || {
                let thread = thread_id();
                REALTIME
                    .iter()
                    .any(|slot| slot.load(Ordering::Acquire) == thread)
            };
            // Refused, it stays as it was, and the next stream asks again.
            answer(|| false);
            assert_eq!(Helpers::current(5).count(), 0);
            assert!(!watched() && !watch::is_realtime(thread_id()));
            answer(|| true);
            let first = Helpers::current(5);
            if first.count() == 0 {
                eprintln!("not run: no realtime priority here");
                return;
            }
            let second = Helpers::current(5);
            drop(first);
            assert!(watched());
            drop(second);
            assert!(!watched() && watch::is_realtime(thread_id()));
            // Counted from here: the first realtime thread of a process asks for the watcher's too.
            ASKED.set(0);
            answer(|| false);
            let next = Helpers::current(5);
            assert_eq!((next.count(), ASKED.get()), (1, 0));
            assert!(watched() && watch::is_realtime(thread_id()));
        })
        .join()
        .unwrap();
    }
    /// An encoder that starts must not hold up a cycle of sound.
    #[test]
    fn nobody_waits_for_another_threads_request() {
        let _turn = alone();
        let (tell, told) = std::sync::mpsc::channel();
        let (end, ended) = std::sync::mpsc::channel::<()>();
        let named = tell.clone();
        let helper = std::thread::Builder::new()
            .name("slow helper".into())
            .spawn(move || {
                named.send(()).unwrap();
                let _ = ended.recv();
            })
            .unwrap();
        told.recv().unwrap();
        static ASKS: Mutex<Option<std::sync::mpsc::Sender<()>>> = Mutex::new(None);
        *ASKS.lock().unwrap() = Some(tell);
        const ANSWER: Duration = Duration::from_secs(2);
        let encoder = std::thread::spawn(|| {
            answer(|| {
                let asks = ASKS.lock().unwrap().take();
                asks.unwrap().send(()).unwrap();
                std::thread::sleep(ANSWER);
                false
            });
            Helpers::realtime("slow helper", 5).count()
        });
        told.recv().unwrap();
        let start = Instant::now();
        std::thread::spawn(|| drop(Helpers::current(5)))
            .join()
            .unwrap();
        let waited = start.elapsed();
        assert_eq!(encoder.join().unwrap(), 0);
        drop(end);
        helper.join().unwrap();
        assert!(waited < ANSWER / 2, "{waited:?}");
    }
    #[test]
    fn a_library_thread_is_raised_and_put_back() {
        let _turn = alone();
        let of = |thread: i32| {
            // SAFETY: only reads the policy of a thread of this process.
            unsafe { libc::sched_getscheduler(thread) & !RESET_ON_FORK }
        };
        let (tell, told) = std::sync::mpsc::channel();
        let (end, ended) = std::sync::mpsc::channel::<()>();
        let helper = std::thread::Builder::new()
            .name("test helper".into())
            .spawn(move || {
                tell.send(thread_id()).unwrap();
                let _ = ended.recv();
            })
            .unwrap();
        let thread = told.recv().unwrap();
        assert_eq!(Helpers::realtime("no such thread", 5).count(), 0);
        let mut raised = Helpers::realtime("test helper", 5);
        if raised.count() == 0 {
            eprintln!("not run: no realtime priority here");
        } else {
            assert_eq!(of(thread), libc::SCHED_RR);
            // It stays realtime until the last of two streams has ended, whichever that is.
            let second = Helpers::realtime("test helper", 5);
            assert_eq!(second.count(), 1);
            drop(raised);
            assert_eq!(of(thread), libc::SCHED_RR);
            raised = second;
        }
        drop(raised);
        assert_eq!(of(thread), libc::SCHED_OTHER);
        let raised = Helpers::realtime("test helper", 5);
        drop(end);
        helper.join().unwrap();
        drop(raised);
        assert!(
            REALTIME
                .iter()
                .all(|slot| slot.load(Ordering::Acquire) != thread)
        );
    }
}
