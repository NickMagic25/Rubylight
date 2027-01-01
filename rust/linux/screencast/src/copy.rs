//! Copies of the desktop's pictures on the GPU. KWin has three buffers, a pointer that moves takes
//! one like a picture does, and a picture it has no buffer for is lost. So its buffer goes back
//! at once, and the stream keeps the copy. While the pointer stands still or is hidden, as in a
//! game that takes the mouse, the originals do: a copy costs the GPU time.
use crate::{Copying, stream::Raw};
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    fs::File,
    os::fd::AsRawFd,
    ptr::NonNull,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn rl_copy_open(node: c_int, like: *const Raw, why: *mut *const c_char) -> *mut c_void;
    fn rl_copy_close(copies: *mut c_void);
    fn rl_copy_fits(copies: *const c_void, picture: *const Raw) -> bool;
    fn rl_copy_run(
        copies: *mut c_void,
        picture: *const Raw,
        drawn: c_int,
        copy: *mut Raw,
        copied: *mut c_int,
        why: *mut *const c_char,
    ) -> c_int;
}

/// Room for copies of pictures of one size and layout.
pub(crate) struct Copies(NonNull<c_void>);
// SAFETY: one thread copies. Others only mark a copy as free, which is atomic.
unsafe impl Send for Copies {}
// SAFETY: as above.
unsafe impl Sync for Copies {}
impl Copies {
    fn open(node: &File, like: &Raw) -> Result<Self, String> {
        let mut why = std::ptr::null();
        // SAFETY: a live file, a whole picture and a live output.
        let copies = unsafe { rl_copy_open(node.as_raw_fd(), like, &mut why) };
        NonNull::new(copies).map(Self).ok_or_else(|| text(why))
    }
}
impl Drop for Copies {
    fn drop(&mut self) {
        // SAFETY: closed once, after the last copy: each keeps a share of this.
        unsafe { rl_copy_close(self.0.as_ptr()) };
    }
}
fn text(why: *const c_char) -> String {
    if why.is_null() {
        return "unknown".into();
    }
    // SAFETY: the C side gives constants.
    unsafe { CStr::from_ptr(why) }
        .to_string_lossy()
        .into_owned()
}

pub(crate) enum Outcome {
    /// The copy, what keeps it, and the fence after which the original may be drawn into.
    Copied(Raw, Arc<dyn Send + Sync>, c_int),
    /// The stream keeps the original.
    Original,
}
enum State {
    Off,
    Wanted,
    /// Opening a GPU takes longer than a picture may wait.
    Opening(mpsc::Receiver<Result<Copies, String>>),
    Ready(Arc<Copies>),
}
/// How long the pointer may rest before the originals serve again.
const REST: Duration = Duration::from_secs(1);

/// Whether and how a cast copies.
pub(crate) struct Copier {
    state: State,
    pointer: Option<[i32; 2]>,
    moved: Option<Instant>,
    node: Option<Arc<File>>,
    note: Option<Copying>,
}
impl Copier {
    /// `None`: this cast keeps its originals, as nothing is gained by a copy.
    pub fn new(node: Option<File>) -> Self {
        Self {
            state: if node.is_some() {
                State::Wanted
            } else {
                State::Off
            },
            node: node.map(Arc::new),
            note: None,
            pointer: None,
            moved: None,
        }
    }
    /// Where the pointer is with this update, `None` while it is hidden. Tells whether it moves,
    /// so that a picture has to be copied.
    pub fn follow(&mut self, pointer: Option<[i32; 2]>, now: Instant) -> bool {
        if pointer.is_some() && self.pointer.is_some() && pointer != self.pointer {
            self.moved = Some(now);
        }
        self.pointer = pointer;
        self.moved
            .is_some_and(|at| now.saturating_duration_since(at) < REST)
    }
    pub fn on(&self) -> bool {
        !matches!(self.state, State::Off)
    }
    /// What the log should say, once each time it changes.
    pub fn note(&mut self) -> Option<Copying> {
        self.note.take()
    }
    pub fn stop(&mut self, why: String) {
        self.state = State::Off;
        self.note = Some(Copying::Off(why));
    }
    /// After copies that worked. Whatever it was may come again with each picture, so that the
    /// originals serve for the rest of this capture.
    fn fail(&mut self, why: String) -> Outcome {
        self.state = State::Off;
        self.note = Some(Copying::Failed(why));
        Outcome::Original
    }
    /// `drawn` gives a fence for the picture's drawing, which the copy waits for.
    pub fn run(&mut self, picture: &Raw, drawn: impl FnOnce() -> c_int) -> Outcome {
        if let State::Opening(opened) = &self.state {
            match opened.try_recv() {
                Ok(Ok(copies)) => {
                    self.state = State::Ready(Arc::new(copies));
                    self.note = Some(Copying::On(picture.modifier));
                }
                Ok(Err(why)) => self.stop(format!("{why} ({:#x})", picture.modifier)),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.stop("it did not start".into()),
            }
        }
        if let State::Ready(copies) = &self.state {
            // SAFETY: both live.
            if !unsafe { rl_copy_fits(copies.0.as_ptr(), picture) } {
                self.state = State::Wanted;
            }
        }
        match (&self.state, &self.node) {
            (State::Wanted, Some(node)) => {
                let (send, opened) = mpsc::sync_channel(1);
                let (node, like) = (node.clone(), picture.layout());
                let started = std::thread::Builder::new()
                    .name("cast-copies".into())
                    .spawn(move || drop(send.send(Copies::open(&node, &like))));
                match started {
                    Ok(_) => self.state = State::Opening(opened),
                    Err(error) => self.stop(error.to_string()),
                }
                Outcome::Original
            }
            (State::Ready(copies), _) => {
                let copies = copies.clone();
                self.copy(copies, picture, drawn())
            }
            _ => Outcome::Original,
        }
    }
    fn copy(&mut self, copies: Arc<Copies>, picture: &Raw, drawn: c_int) -> Outcome {
        if drawn < 0 {
            let error = std::io::Error::from_raw_os_error(-drawn);
            return self.fail(format!("the desktop's drawing gives no fence: {error}"));
        }
        let (mut copy, mut copied, mut why) =
            (std::mem::MaybeUninit::uninit(), -1, std::ptr::null());
        // SAFETY: live copies of this layout, which this thread alone uses, a whole picture and
        // live outputs. The fence is given away.
        let result = unsafe {
            rl_copy_run(
                copies.0.as_ptr(),
                picture,
                drawn,
                copy.as_mut_ptr(),
                &mut copied,
                &mut why,
            )
        };
        match result {
            // SAFETY: a result of one fills it.
            1 => Outcome::Copied(unsafe { copy.assume_init() }, copies, copied),
            0 => Outcome::Original,
            _ => self.fail(text(why)),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rubylight_linux_wlcapture::{Allocated, Gbm};
    use std::{os::fd::BorrowedFd, path::Path, time::Instant};

    pub(crate) const XR24: u32 = u32::from_le_bytes(*b"XR24");
    const XB30: u32 = u32::from_le_bytes(*b"XB30");

    pub(crate) fn picture(buffer: &Allocated, id: u64) -> Raw {
        // SAFETY: integers and nullable pointers.
        let mut raw: Raw = unsafe { std::mem::zeroed() };
        (raw.width, raw.height, raw.fourcc) = (buffer.width, buffer.height, buffer.fourcc);
        (raw.modifier, raw.id, raw.dmabuf) = (buffer.modifier, id, 1);
        raw.planes = buffer.planes.len() as u32;
        for (at, plane) in buffer.planes.iter().enumerate() {
            (raw.offsets[at], raw.strides[at]) = (plane.offset, plane.stride);
            raw.fds[at] = buffer.fds[at.min(buffer.fds.len() - 1)].as_raw_fd();
        }
        raw
    }
    /// The rows of a linear picture.
    fn rows<R>(raw: &Raw, run: impl FnOnce(&mut [u8]) -> R) -> R {
        let length = raw.offsets[0] as usize + raw.strides[0] as usize * raw.height as usize;
        // SAFETY: a mapping of the buffer's own size, gone before the buffer is.
        unsafe {
            let access = libc::PROT_READ | libc::PROT_WRITE;
            let at = libc::mmap(
                std::ptr::null_mut(),
                length,
                access,
                libc::MAP_SHARED,
                raw.fds[0],
                0,
            );
            assert_ne!(at, libc::MAP_FAILED);
            let result = run(std::slice::from_raw_parts_mut(at.cast(), length));
            libc::munmap(at, length);
            result
        }
    }
    pub(crate) fn node() -> Option<(File, Gbm)> {
        let path = std::env::var("RUBYLIGHT_TEST_GPU").unwrap_or("/dev/dri/renderD128".into());
        let file = File::options().read(true).write(true).open(&path).ok()?;
        Some((file, Gbm::open(Some(Path::new(&path))).ok()?))
    }
    fn copy(copies: &Copies, raw: &Raw) -> Raw {
        let (mut to, mut done, mut why) = (std::mem::MaybeUninit::uninit(), -1, std::ptr::null());
        // SAFETY: as in `Copier::copy`; the fence is this test's own.
        unsafe {
            let drawn = rl_test_fence(raw);
            assert!(drawn >= 0, "{drawn}");
            let result = rl_copy_run(
                copies.0.as_ptr(),
                raw,
                drawn,
                to.as_mut_ptr(),
                &mut done,
                &mut why,
            );
            assert_eq!(result, 1, "{}", text(why));
            if done >= 0 {
                assert!(crate::stream::wait(BorrowedFd::borrow_raw(done), 1000));
                libc::close(done);
            }
            to.assume_init()
        }
    }
    unsafe extern "C" {
        #[link_name = "rl_cast_implicit_fence"]
        pub(crate) fn rl_test_fence(picture: *const Raw) -> c_int;
        fn rl_copy_free(copy: *const Raw);
    }

    #[test]
    fn only_a_pointer_that_moves_makes_copies_necessary() {
        let mut copier = Copier::new(None);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        // A still pointer, and a game that hides it.
        for (ms, pointer) in [
            (0, Some([5, 5])),
            (16, Some([5, 5])),
            (33, None),
            (50, None),
        ] {
            assert!(!copier.follow(pointer, at(ms)));
        }
        assert!(!copier.follow(Some([9, 9]), at(60)));
        assert!(copier.follow(Some([9, 10]), at(70)));
        assert!(copier.follow(Some([9, 10]), at(1069)));
        assert!(!copier.follow(Some([9, 10]), at(1070)));
    }

    #[test]
    fn a_copy_has_every_pixel_also_with_ten_bits() {
        let Some((file, gbm)) = node() else {
            return println!("no GPU here");
        };
        for (fourcc, width, height) in [(XR24, 1282, 722), (XB30, 640, 360)] {
            let from = gbm.allocate(width, height, fourcc, &[0]).unwrap();
            let drawn = picture(&from, 1);
            let open = |like: &Raw| Copies::open(&file, like);
            let (desktop, copies) = match open(&drawn).and_then(|d| Ok((d, open(&drawn)?))) {
                Ok(both) => both,
                Err(why) => return println!("no copies here: {why}"),
            };
            // A buffer the test may draw into, too.
            let raw = copy(&desktop, &drawn);
            for seed in 0..12u8 {
                rows(&raw, |bytes| {
                    for (at, byte) in bytes.iter_mut().enumerate() {
                        *byte = (at as u8)
                            .wrapping_mul(31)
                            .wrapping_add((at >> 9) as u8 ^ seed);
                    }
                });
                let to = copy(&copies, &raw);
                let read = |raw: &Raw| {
                    rows(raw, |bytes| {
                        let stride = raw.strides[0] as usize;
                        let lines = bytes[raw.offsets[0] as usize..].chunks(stride);
                        let row = width as usize * 4;
                        lines.map(|line| line[..row].to_vec()).collect::<Vec<_>>()
                    })
                };
                assert!(read(&raw) == read(&to), "picture {seed}");
                // SAFETY: the copy is not read any more.
                unsafe { rl_copy_free(&to) };
            }
        }
    }

    #[test]
    fn a_new_size_or_format_gets_new_copies_and_the_old_ones_stay_whole() {
        let Some((file, gbm)) = node() else {
            return println!("no GPU here");
        };
        let mut copier = Copier::new(Some(file));
        let mut kept = vec![];
        for (id, fourcc, width, height) in [
            (1, XR24, 640, 360),
            (2, XR24, 800, 600),
            (3, XB30, 800, 600),
        ] {
            let from = gbm.allocate(width, height, fourcc, &[0]).unwrap();
            let raw = picture(&from, id);
            let until = Instant::now() + Duration::from_secs(5);
            // The originals serve until the GPU is ready for the new ones.
            let (copy, copies, done) = loop {
                // SAFETY: a whole picture.
                match copier.run(&raw, || unsafe { rl_test_fence(&raw) }) {
                    Outcome::Copied(copy, copies, done) => break (copy, copies, done),
                    Outcome::Original => {}
                }
                if let Some(Copying::Off(why)) = copier.note() {
                    return println!("no copies here: {why}");
                }
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(2));
            };
            if done >= 0 {
                // SAFETY: this test's own fence.
                unsafe {
                    assert!(crate::stream::wait(BorrowedFd::borrow_raw(done), 1000));
                    libc::close(done);
                }
            }
            assert_eq!(
                (copy.width, copy.height, copy.fourcc),
                (width, height, fourcc)
            );
            rows(&copy, |bytes| bytes.fill(id as u8));
            kept.push((copy, copies));
        }
        for (at, (copy, _copies)) in kept.iter().enumerate() {
            assert!(rows(copy, |bytes| bytes
                .iter()
                .all(|byte| *byte == at as u8 + 1)));
            // SAFETY: not read any more.
            unsafe { rl_copy_free(copy) };
        }
    }

    #[test]
    fn a_layout_the_driver_does_not_copy_is_refused_before_it_sees_a_picture() {
        let Some((file, gbm)) = node() else {
            return println!("no GPU here");
        };
        let from = gbm.allocate(640, 360, XR24, &[0]).unwrap();
        if let Err(why) = Copies::open(&file, &picture(&from, 1)) {
            return println!("no copies here: {why}");
        }
        let refused = |change: fn(&mut Raw)| {
            let mut like = picture(&from, 1);
            change(&mut like);
            let why = Copies::open(&file, &like).err().expect("refused");
            println!("{why}");
            why
        };
        // Intel's and AMD's: one of them is another GPU's, and must not crash the driver.
        for layout in [0x0100_0000_0000_0001, 0x0200_0000_0000_0001] {
            let mut like = picture(&from, 1);
            like.modifier = layout;
            println!("{layout:#x}: {:?}", Copies::open(&file, &like).err());
        }
        assert!(refused(|like| like.modifier = 0x7f << 56 | 1).contains("does not know"));
        assert!(refused(|like| like.modifier = 0x00ff_ffff_ffff_ffff).contains("does not name"));
        assert!(refused(|like| like.planes = 2).contains("planes"));
        assert!(refused(|like| like.width = 1 << 20).contains("too large"));
    }

    #[test]
    fn a_picture_in_separate_buffers_is_not_copied_and_ends_the_copies_with_a_warning() {
        let Some((file, gbm)) = node() else {
            return println!("no GPU here");
        };
        let (from, other) = (
            gbm.allocate(640, 360, XR24, &[0]).unwrap(),
            gbm.allocate(640, 360, XR24, &[0]).unwrap(),
        );
        let mut raw = picture(&from, 1);
        let copies = match Copies::open(&file, &raw) {
            Ok(copies) => copies,
            Err(why) => return println!("no copies here: {why}"),
        };
        raw.planes = 2;
        raw.fds[1] = other.fds[0].as_raw_fd();
        let mut copier = Copier::new(Some(file));
        // SAFETY: a whole picture.
        let drawn = unsafe { rl_test_fence(&raw) };
        assert!(matches!(
            copier.copy(Arc::new(copies), &raw, drawn),
            Outcome::Original
        ));
        assert!(matches!(copier.note(), Some(Copying::Failed(why)) if why.contains("separate")));
        assert!(!copier.on());
    }

    /// `RUBYLIGHT_TEST_MODIFIERS`: the layouts to measure, in hexadecimal.
    #[test]
    #[ignore = "a measurement"]
    fn what_a_copy_costs() {
        let (file, gbm) = node().unwrap();
        let kinds = std::env::var("RUBYLIGHT_TEST_MODIFIERS").unwrap_or("0".into());
        for kind in kinds.split(',') {
            let modifier = u64::from_str_radix(kind, 16).unwrap();
            for (width, height) in [(1920, 1080), (3840, 2160)] {
                let Ok(from) = gbm.allocate(width, height, XR24, &[modifier]) else {
                    println!("{width}x{height} {kind}: not at this size");
                    continue;
                };
                let raw = picture(&from, 1);
                let start = Instant::now();
                let copies = Copies::open(&file, &raw).unwrap();
                let opened = start.elapsed();
                let mut whole = vec![];
                for _ in 0..300 {
                    let start = Instant::now();
                    let to = copy(&copies, &raw);
                    whole.push(start.elapsed().as_micros());
                    // SAFETY: a finished copy, not read any more.
                    unsafe { rl_copy_free(&to) };
                    std::thread::sleep(std::time::Duration::from_millis(3));
                }
                whole.sort_unstable();
                println!(
                    "{width}x{height} {kind}: open {opened:?}, a copy with its submission p50 {} p95 {} us",
                    whole[150], whole[285]
                );
            }
        }
    }
}
