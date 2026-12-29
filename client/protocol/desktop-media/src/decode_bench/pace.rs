//! Bounded, zero-reorder decode passes. Callback timestamps exclude collection latency.
use super::*;
use nightjar_policy::decode_bench::{Picture, ResultStats, assess};
use std::collections::VecDeque;

pub(super) trait Decoder {
    fn send(&mut self, unit: &[u8], id: u64) -> Result<(), Failure>;
    fn receive(&mut self) -> Result<Option<(u64, Instant)>, Failure>;
}

const STALL: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_micros(100);

pub(super) fn measure(
    d: &mut dyn Decoder,
    clip: &Clip,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(Stage, u32),
) -> Result<ResultStats, Failure> {
    let rate = clip.spec.fps_milli;
    let (pictures, elapsed) = pass(
        d,
        &clip.access_units,
        stop,
        Some(rate),
        Duration::from_secs(10),
        progress,
    )?;
    let (fast, wall) = pass(
        d,
        &clip.access_units,
        stop,
        None,
        Duration::from_secs(2),
        progress,
    )?;
    assess(
        rate,
        &pictures,
        elapsed,
        fast.len() as f64 * 1e9 / wall as f64,
    )
    .ok_or(Failure::Decoder)
}
/// Decodes the first four pictures untimed: some backends open and then refuse the format.
pub(super) fn probe(d: &mut dyn Decoder, clip: &Clip, stop: &AtomicBool) -> Result<(), Failure> {
    let rate = clip.spec.fps_milli;
    let length = Duration::from_nanos(4_000_000_000_000 / u64::from(rate));
    let units = &clip.access_units;
    let (pictures, _) = pass(d, units, stop, Some(rate), length, &mut |_, _| {})?;
    if pictures.is_empty() {
        return Err(Failure::Decoder);
    }
    Ok(())
}
fn pass(
    d: &mut dyn Decoder,
    units: &[Vec<u8>],
    stop: &AtomicBool,
    rate: Option<u32>,
    length: Duration,
    progress: &mut dyn FnMut(Stage, u32),
) -> Result<(Vec<Picture>, u64), Failure> {
    let start = Instant::now();
    let mut last = start;
    let mut pending = VecDeque::<(u64, Picture)>::new();
    let mut completed = Vec::new();
    let mut index = 0u64;
    let mut shown = None;
    let end = length.as_nanos() as u64;
    loop {
        if stop.load(Ordering::Acquire) {
            return Err(Failure::Decoder);
        }
        if let Some((id, ready)) = d.receive()? {
            let Some(pos) = pending.iter().position(|(key, _)| *key == id) else {
                return Err(Failure::Decoder);
            };
            let (_, mut pic) = pending.remove(pos).unwrap();
            pic.ready_ns = ready.duration_since(start).as_nanos() as u64;
            completed.push(pic);
            last = Instant::now();
            continue;
        }
        let now = start.elapsed().as_nanos() as u64;
        let percent = (now * 100 / end).min(100) as u32;
        if shown != Some(percent) {
            progress(
                if rate.is_some() {
                    Stage::Paced
                } else {
                    Stage::Maximum
                },
                percent,
            );
            shown = Some(percent);
        }
        let due = rate.map_or(0, |fps| index * 1_000_000_000_000 / u64::from(fps));
        let done = now >= end || due >= end;
        if pending.is_empty() && done {
            return Ok((completed, now.max(end)));
        }
        if !pending.is_empty() && last.elapsed() >= STALL {
            return Err(Failure::Stall);
        }
        if !done && now >= due && pending.len() < 4 {
            if pending.is_empty() {
                last = Instant::now();
            }
            let id = index + 1;
            pending.push_back((
                id,
                Picture {
                    due_ns: due,
                    sent_ns: now,
                    ready_ns: 0,
                },
            ));
            d.send(&units[index as usize % units.len()], id)?;
            index += 1;
        } else {
            let nap = if pending.is_empty() {
                Duration::from_nanos((due - now) * 3 / 4)
                    .min(Duration::from_millis(20))
                    .max(POLL)
            } else {
                POLL
            };
            std::thread::sleep(nap);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_slow_decoder_finishes_with_a_throughput_verdict() {
        struct Slow(Option<u64>);
        impl Decoder for Slow {
            fn send(&mut self, _: &[u8], id: u64) -> Result<(), Failure> {
                std::thread::sleep(Duration::from_millis(10));
                self.0 = Some(id);
                Ok(())
            }
            fn receive(&mut self) -> Result<Option<(u64, Instant)>, Failure> {
                Ok(self.0.take().map(|id| (id, Instant::now())))
            }
        }
        let (frames, elapsed) = pass(
            &mut Slow(None),
            &[vec![1]],
            &AtomicBool::new(false),
            Some(240_000),
            Duration::from_millis(60),
            &mut |_, _| {},
        )
        .unwrap();
        let stats = assess(240_000, &frames, elapsed, 100.).unwrap();
        assert_eq!(stats.verdict, Verdict::CannotKeepUp);
        assert!(stats.fps < 120.);
    }

    #[derive(Default)]
    struct Silent(usize);
    impl Decoder for Silent {
        fn send(&mut self, _: &[u8], _: u64) -> Result<(), Failure> {
            self.0 += 1;
            Ok(())
        }
        fn receive(&mut self) -> Result<Option<(u64, Instant)>, Failure> {
            Ok(None)
        }
    }
    #[test]
    fn stall_limits_outstanding_and_cancel_interrupts_wait() {
        let mut d = Silent::default();
        let stop = AtomicBool::new(false);
        let run = |d: &mut Silent| {
            pass(
                d,
                &[vec![1]],
                &stop,
                None,
                Duration::from_millis(20),
                &mut |_, _| {},
            )
            .unwrap_err()
        };
        assert_eq!(run(&mut d), Failure::Stall);
        assert_eq!(d.0, 4);
        stop.store(true, Ordering::Release);
        assert_eq!(run(&mut d), Failure::Decoder);
        assert_eq!(d.0, 4);
    }
}
