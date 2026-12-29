//! Deterministic offline decoder workloads shared by Nightjar desktop and Android.
use std::{
    ffi::c_void,
    fmt,
    sync::atomic::{AtomicBool, Ordering},
};

const FRAMES: u32 = 16;
const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ClipSpec {
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    pub fps_milli: u32,
    pub bitrate_kbps: u32,
    pub hdr: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Clip {
    pub spec: ClipSpec,
    pub access_units: Vec<Vec<u8>>,
    pub actual_kbps: u32,
    pub generator_version: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Progress {
    pub frame: u32,
    pub total: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ClipError {
    Invalid(String),
    NotEnoughMemory { needed: u64 },
    Cancelled,
    Encoder(String),
}

impl fmt::Display for ClipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(s) => write!(f, "Invalid benchmark settings: {s}"),
            Self::NotEnoughMemory { needed } => {
                write!(f, "Clip generation needs approximately {needed} bytes")
            }
            Self::Cancelled => f.write_str("Clip generation cancelled"),
            Self::Encoder(s) => write!(f, "Clip encoder failed: {s}"),
        }
    }
}
impl std::error::Error for ClipError {}

pub fn validate(s: &ClipSpec) -> Result<(), ClipError> {
    let reason = if !(640..=7680).contains(&s.width)
        || !(360..=4320).contains(&s.height)
        || (s.width | s.height) & 1 != 0
    {
        "expected even dimensions from 640×360 to 7680×4320"
    } else if !(10_000..=480_000).contains(&s.fps_milli) {
        "expected 10–480 fps"
    } else if !(1000..=500_000).contains(&s.bitrate_kbps) {
        "expected 1–500 Mbps"
    } else if s.hdr && s.codec == Codec::H264 {
        "H.264 cannot generate HDR"
    } else {
        return Ok(());
    };
    Err(ClipError::Invalid(reason.into()))
}

fn target_bytes(s: &ClipSpec) -> u64 {
    u64::from(s.bitrate_kbps) * 125_000 / u64::from(s.fps_milli.max(1))
}

/// Conservative working set including the native reference pools, input and loop.
pub fn estimate_peak_bytes(s: &ClipSpec) -> u64 {
    let pixels = u64::from(s.width) * u64::from(s.height);
    let per_pixel = match s.codec {
        Codec::H264 => 20,
        Codec::Hevc => 60,
        Codec::Av1 => 46,
    };
    pixels
        .saturating_mul(per_pixel + if s.hdr { 24 } else { 0 })
        .saturating_add(32 << 20)
        .saturating_add(target_bytes(s) * u64::from(FRAMES) * 2)
}

// iOS/tvOS report this process's remaining allocation budget. Android's
// MemAvailable is system-wide, so leave headroom for the OS and player.
#[cfg(any(target_os = "ios", target_os = "tvos"))]
fn budget() -> Option<u64> {
    unsafe extern "C" {
        fn os_proc_available_memory() -> usize;
    }
    // SAFETY: no arguments or retained state. Available since iOS/tvOS 13.
    Some(unsafe { os_proc_available_memory() } as u64)
}
#[cfg(target_os = "android")]
fn budget() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = info
        .lines()
        .find_map(|line| line.strip_prefix("MemAvailable:"))?;
    let kib = line.split_whitespace().next()?.parse::<u64>().ok()?;
    Some(kib * 512)
}

unsafe extern "C" {
    fn nj_clip_open(codec: i32, w: i32, h: i32, fps: i32, hdr: i32) -> *mut c_void;
    fn nj_clip_frame(e: *mut c_void, y: *mut u8, pts: i32, qp: i32, out: *mut *const u8) -> usize;
    fn nj_clip_close(e: *mut c_void);
}
struct Encoder(*mut c_void);
impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: sole owner of the successful open, including on early return.
        unsafe { nj_clip_close(self.0) }
    }
}

fn mix(mut v: u32) -> u32 {
    v ^= v >> 16;
    v = v.wrapping_mul(0x7feb352d);
    v ^= v >> 15;
    v.wrapping_mul(0x846ca68b) ^ (v >> 16)
}

// A panning triangle wave behind moving textured blocks. The density of the
// blocks controls entropy without inserting filler or making another pass.
fn paint<T: From<u8> + Copy>(
    plane: &mut [T],
    width: usize,
    t: u32,
    density: u64,
    cancel: &AtomicBool,
) -> Result<(), ClipError> {
    for (y, row) in plane.chunks_exact_mut(width).enumerate() {
        if y % 64 == 0 && cancel.load(Ordering::Relaxed) {
            return Err(ClipError::Cancelled);
        }
        let y = y as u32;
        for (block, chunk) in row.chunks_mut(16).enumerate() {
            let x = block as u32 * 16;
            let textured = u64::from(mix((y / 16) * 1024 + (x / 16 + t) % 512) & 65535) < density;
            let seed = mix(y * 8192 + x + t * 40_000_000);
            for (i, p) in chunk.iter_mut().enumerate() {
                let phase = (x + i as u32 + y + 3 * t) & 511;
                let base = phase.min(511 - phase) / 4 + 96;
                let value = if textured {
                    32 + (mix(seed.wrapping_add(i as u32)) % 192)
                } else {
                    base
                };
                *p = T::from(value as u8);
            }
        }
    }
    Ok(())
}

pub fn generate(
    s: &ClipSpec,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<Clip, ClipError> {
    validate(s)?;
    let check = || {
        if cancel.load(Ordering::Relaxed) {
            Err(ClipError::Cancelled)
        } else {
            Ok(())
        }
    };
    check()?;
    let oom = || ClipError::NotEnoughMemory {
        needed: estimate_peak_bytes(s),
    };
    #[cfg(any(target_os = "ios", target_os = "tvos", target_os = "android"))]
    if budget().is_some_and(|available| estimate_peak_bytes(s) > available) {
        return Err(oom());
    }
    let pixels = (s.width * s.height) as usize;
    let samples = pixels * 3 / 2;
    // Use aligned storage even for 8-bit input. Only one picture is live.
    let mut buf = Vec::<u16>::new();
    let words = if s.hdr { samples } else { samples.div_ceil(2) };
    buf.try_reserve_exact(words).map_err(|_| oom())?;
    buf.resize(words, if s.hdr { 512 } else { 0x8080 });
    // SAFETY: validated dimensions and enums, no borrowed arguments retained.
    let raw = unsafe {
        nj_clip_open(
            s.codec as i32,
            s.width as i32,
            s.height as i32,
            s.fps_milli as i32,
            s.hdr.into(),
        )
    };
    if raw.is_null() {
        return Err(ClipError::Encoder(format!("{:?} initialization", s.codec)));
    }
    let encoder = Encoder(raw);
    let mut access_units = Vec::with_capacity(FRAMES as usize);
    let mut bytes = 0u64;
    let target = target_bytes(s);
    let mut density = (target * 65536 * 8 / (pixels as u64 * 5)).clamp(1, 65536);
    let mut qp = 28;
    for frame in 0..FRAMES {
        check()?;
        if s.hdr {
            paint(&mut buf[..pixels], s.width as usize, frame, density, cancel)?;
            for v in &mut buf[..pixels] {
                *v <<= 2;
            }
        } else {
            // SAFETY: initialized u16 storage has at least samples bytes.
            let luma =
                unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), pixels) };
            paint(luma, s.width as usize, frame, density, cancel)?;
        }
        check()?;
        let mut ptr = std::ptr::null();
        // SAFETY: contiguous planar I420/I42016 at the exact dimensions passed to open.
        let size = unsafe {
            nj_clip_frame(
                encoder.0,
                buf.as_mut_ptr().cast(),
                frame as i32,
                qp,
                &mut ptr,
            )
        };
        if size == 0 || ptr.is_null() {
            return Err(ClipError::Encoder(format!("{:?} picture {frame}", s.codec)));
        }
        check()?;
        let mut au = Vec::new();
        au.try_reserve_exact(size).map_err(|_| oom())?;
        // SAFETY: packet remains owned by the encoder until the next call or close.
        au.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr, size) });
        access_units.push(au);
        bytes += size as u64;
        // Repay accumulated error over the remaining pictures. Bound the gain
        // for keyframes, very low targets and saturated high-rate requests.
        let remaining = u64::from(FRAMES - frame - 1).max(1);
        let want = (target * u64::from(FRAMES)).saturating_sub(bytes) / remaining;
        let ratio = (want * 1024 / size as u64).clamp(256, 4096);
        density = (density * ratio / 1024).clamp(1, 65536);
        if density == 65536 && ratio > 1120 {
            qp = (qp - 4).max(1);
        }
        if ratio < 900 && (density < 256 || qp < 28) {
            qp = (qp + 4).min(51);
        }
        progress(Progress {
            frame: frame + 1,
            total: FRAMES,
        });
    }
    check()?;
    let denom = u64::from(FRAMES) * 125_000;
    Ok(Clip {
        spec: *s,
        access_units,
        actual_kbps: ((bytes * u64::from(s.fps_milli) + denom / 2) / denom) as u32,
        generator_version: VERSION,
    })
}
