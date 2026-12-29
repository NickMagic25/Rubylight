//! One cancellable, local decoder test per launcher. Keep the device alive until the last callback.
use crate::{hosts, media};
use nightjar_bench_clip::{self as generator, Clip, ClipError, ClipSpec, Codec, Progress};
use nightjar_core::priority::{ThreadLevel, raise_current_thread};
use nightjar_desktop_config::decode_bench::{Failure, Report, ResultRow, Stage};
use nightjar_policy::decode_bench::{Settings, Verdict};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(target_vendor = "apple")]
mod apple;
mod desktop;
mod memory;
mod pace;

/// Renderer facts captured on the main thread before the worker opens a decoder.
#[derive(Clone, Copy)]
pub struct Device {
    pub hardware: media::Hardware,
    #[cfg(target_os = "linux")]
    pub native: crate::config::NativeDecoding,
    #[cfg(target_os = "linux")]
    pub dmabuf: bool,
}

type Opened = Result<Box<dyn pace::Decoder>, Failure>;
type Candidate<'a> = Box<dyn Fn(&mut ResultRow) -> Opened + 'a>;

/// The decoders a stream would try, in its order, then software.
fn candidates(clip: &Clip, device: Device) -> Vec<Candidate<'_>> {
    let hw = device.hardware;
    let mut list = Vec::<Candidate>::new();
    #[cfg(target_os = "linux")]
    list.push(Box::new(move |row| {
        desktop::native(clip, row, device).ok_or(Failure::Decoder)
    }));
    #[cfg(target_vendor = "apple")]
    if hw != media::Hardware::None && crate::stream::macos_vt::vt_direct_enabled() {
        list.push(Box::new(move |row| apple::open(clip, row, hw)));
    }
    let mut backends = hw.order();
    backends.retain(|backend| *backend != media::Hardware::None);
    backends.push(media::Hardware::None);
    for backend in backends {
        list.push(Box::new(move |row| desktop::open(clip, row, hw, backend)));
    }
    list
}
/// The first decoder that returns pictures of this clip, not just one that opens.
fn first_usable(
    candidates: Vec<Candidate>,
    clip: &Clip,
    row: &mut ResultRow,
    stop: &AtomicBool,
) -> Opened {
    let mut why = Failure::Decoder;
    for open in candidates {
        if stop.load(Ordering::Acquire) {
            break;
        }
        match open(row).and_then(|mut d| pace::probe(&mut *d, clip, stop).map(|()| d)) {
            Ok(decoder) => return Ok(decoder),
            Err(error) => why = error,
        }
        (row.decoder, row.hardware) = (None, None);
    }
    Err(why)
}

type Generate = fn(&ClipSpec, &AtomicBool, &mut dyn FnMut(Progress)) -> Result<Clip, ClipError>;
const LEAVE: Duration = Duration::from_millis(500);

/// Ends the page's progress however the worker ends, and draws it.
struct Ended(Arc<Mutex<Report>>, hosts::Waker);
impl Drop for Ended {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).progress = None;
        (self.1)();
    }
}

#[derive(Default)]
pub struct Bench {
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<Report>>,
    thread: Option<JoinHandle<()>>,
}
impl Bench {
    pub fn state(&self) -> Report {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// A test is under way. The launcher keeps the screen awake for it, but not for a stopped
    /// one: a driver that never answers must not hold it.
    pub fn running(&self) -> bool {
        if self.stop.load(Ordering::Acquire) {
            return false;
        }
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.progress.is_some()
    }
    pub fn start(&mut self, settings: Settings, device: Device, wake: hosts::Waker) -> bool {
        self.start_with(settings, device, wake, generator::generate)
    }
    fn start_with(
        &mut self,
        settings: Settings,
        device: Device,
        wake: hosts::Waker,
        generate: Generate,
    ) -> bool {
        if !settings.valid() || self.thread.as_ref().is_some_and(|t| !t.is_finished()) {
            return false;
        }
        self.finish();
        self.stop = Arc::default();
        self.state = Arc::new(Mutex::new(Report {
            settings: Some(settings),
            progress: Some((
                if settings.hdr { "HEVC" } else { "H.264" },
                Stage::Generate,
                0,
            )),
            ..Default::default()
        }));
        let (stop, state, retained) = (
            self.stop.clone(),
            self.state.clone(),
            media::DeviceRef::of(device.hardware),
        );
        self.thread = std::thread::Builder::new()
            .name("decode-benchmark".into())
            .spawn(move || {
                let _device = retained;
                let ended = Ended(state, wake);
                run(settings, device, &stop, &ended.0, &*ended.1, generate);
            })
            .ok();
        if self.thread.is_none() {
            self.state.lock().unwrap().progress = None;
        }
        self.thread.is_some()
    }
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, stage, _)) = &mut state.progress {
            *stage = Stage::Stopping;
        }
    }
    /// Before a stream starts: stops the test and waits briefly. An encoder or a driver can hold
    /// the worker inside one call; the stream starts anyway and the worker ends when it returns,
    /// keeping the device it uses ([`Bench::finish_until`] guards replacing the renderer).
    pub fn leave(&mut self) {
        if !self.finish_until(Instant::now() + LEAVE) {
            eprintln!("nightjar: the decoding test is still ending; the stream starts without it");
        }
    }
    pub fn finish_until(&mut self, deadline: Instant) -> bool {
        self.stop();
        while self.thread.as_ref().is_some_and(|t| !t.is_finished()) {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        self.finish();
        true
    }
    pub fn finish(&mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
/// Never waits: whatever replaces or ends the renderer does, within a limit, and the worker holds
/// the device it uses.
impl Drop for Bench {
    fn drop(&mut self) {
        self.stop()
    }
}
fn run(
    s: Settings,
    device: Device,
    stop: &AtomicBool,
    state: &Mutex<Report>,
    wake: &(dyn Fn() + Sync),
    generate: Generate,
) {
    for (name, codec) in [
        ("H.264", Codec::H264),
        ("HEVC", Codec::Hevc),
        ("AV1", Codec::Av1),
    ] {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let mut row = ResultRow {
            codec: name,
            actual_kbps: None,
            generator_version: None,
            decoder: None,
            hardware: None,
            verdict: Verdict::Unsupported,
            stats: None,
            failure: None,
        };
        let spec = ClipSpec {
            codec,
            width: s.width,
            height: s.height,
            fps_milli: s.fps_milli,
            bitrate_kbps: s.bitrate_kbps,
            hdr: s.hdr,
        };
        let mut update = |stage, percent| {
            let mut report = state.lock().unwrap();
            if stop.load(Ordering::Acquire) || report.progress == Some((name, stage, percent)) {
                return;
            }
            report.progress = Some((name, stage, percent));
            drop(report);
            wake();
        };
        row.failure = test_codec(&spec, device, stop, &mut row, &mut update, generate).err();
        if stop.load(Ordering::Acquire) {
            break;
        }
        state.lock().unwrap().results.push(row);
    }
    let mut report = state.lock().unwrap();
    if stop.load(Ordering::Acquire) {
        report.progress = None;
    } else {
        report.finish();
    }
}
fn failure(error: ClipError) -> Failure {
    match error {
        ClipError::Invalid(_) => Failure::Invalid,
        ClipError::NotEnoughMemory { .. } => Failure::Memory,
        _ => Failure::Generation,
    }
}
fn fits(needed: u64, available: Option<u64>) -> bool {
    available.is_some_and(|free| free > 0 && needed <= free)
}
fn test_codec(
    spec: &ClipSpec,
    device: Device,
    stop: &AtomicBool,
    row: &mut ResultRow,
    update: &mut (dyn FnMut(Stage, u32) + Send),
    generate: Generate,
) -> Result<(), Failure> {
    if spec.hdr && matches!(spec.codec, Codec::H264) {
        return Err(Failure::Hdr);
    }
    generator::validate(spec).map_err(failure)?;
    let needed = generator::estimate_peak_bytes(spec);
    if !fits(needed, memory::available()) {
        return Err(Failure::Memory);
    }
    update(Stage::Generate, 0);
    let clip = generate(spec, stop, &mut |p| {
        update(
            Stage::Generate,
            (p.frame.saturating_mul(100) / p.total.max(1)).min(100),
        )
    })
    .map_err(failure)?;
    if clip.access_units.is_empty() {
        return Err(Failure::Generation);
    }
    row.actual_kbps = Some(clip.actual_kbps);
    row.generator_version = Some(clip.generator_version);
    update(Stage::Settle, 0);
    for _ in 0..50 {
        if stop.load(Ordering::Acquire) {
            return Err(Failure::Generation);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Decode at a stream's priority, on its own thread so later clips are not encoded at it.
    let (clip, decoder_row) = (&clip, &mut *row);
    let stats = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("decode-bench-run".into())
            .spawn_scoped(scope, move || {
                if let Err(error) = raise_current_thread(ThreadLevel::Decode) {
                    eprintln!("nightjar: the decoding test keeps normal priority: {error}");
                }
                let mut decoder = first_usable(candidates(clip, device), clip, decoder_row, stop)?;
                pace::measure(&mut *decoder, clip, stop, update)
            })
            .map_err(|_| Failure::Decoder)?
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })?;
    row.stats = Some(stats);
    row.verdict = stats.verdict;
    Ok(())
}
#[cfg(test)]
mod tests;
