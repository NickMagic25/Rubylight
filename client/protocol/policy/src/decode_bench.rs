//! Local decoder test. All times are relative to the start of one pass, in nanoseconds.
//! JNI callers supply completed pictures and the wall time including the final drain.
use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub struct Settings {
    pub width: u32,
    pub height: u32,
    pub fps_milli: u32,
    pub bitrate_kbps: u32,
    pub hdr: bool,
}
impl Settings {
    pub fn parse(width: &str, height: &str, hz: &str, mbps: &str, hdr: bool) -> Option<Self> {
        fn milli(text: &str) -> Option<u32> {
            let (n, f) = text.split_once(['.', ',']).unwrap_or((text, ""));
            if f.len() > 3
                || !f.bytes().all(|b| b.is_ascii_digit())
                || n.is_empty()
                || !n.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            n.parse::<u32>()
                .ok()?
                .checked_mul(1000)?
                .checked_add(format!("{f:0<3}").parse().ok()?)
        }
        let s = Self {
            width: width.parse().ok()?,
            height: height.parse().ok()?,
            fps_milli: milli(hz)?,
            bitrate_kbps: milli(mbps)?,
            hdr,
        };
        s.valid().then_some(s)
    }
    // Generator validation can further restrict a codec's size and rate.
    pub fn valid(self) -> bool {
        (640..=7680).contains(&self.width)
            && (360..=4320).contains(&self.height)
            && (self.width | self.height) & 1 == 0
            && (10_000..=480_000).contains(&self.fps_milli)
            && (1000..=500_000).contains(&self.bitrate_kbps)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Verdict {
    Smooth,
    Borderline,
    CannotKeepUp,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct ResultStats {
    pub frames: usize,
    pub late: usize,
    pub fps: f64,
    pub highest_fps: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub verdict: Verdict,
}
#[derive(Clone, Copy, Debug)]
pub struct Picture {
    pub due_ns: u64,
    pub sent_ns: u64,
    pub ready_ns: u64,
}

/// A stable pipeline may span several refreshes. Allow its usual delay plus half
/// a refresh of jitter. Count missed submissions even when decode catches up.
pub fn assess(
    fps_milli: u32,
    pictures: &[Picture],
    elapsed_ns: u64,
    highest_fps: f64,
) -> Option<ResultStats> {
    if pictures.is_empty()
        || fps_milli == 0
        || elapsed_ns == 0
        || !highest_fps.is_finite()
        || highest_fps <= 0.0
    {
        return None;
    }
    // A picture that overtakes an earlier one still waits for it to be shown.
    let mut pictures = pictures.to_vec();
    pictures.sort_by_key(|p| p.sent_ns);
    let mut shown = 0;
    for p in &mut pictures {
        shown = p.ready_ns.max(shown);
        p.ready_ns = shown;
    }
    let mut times = pictures
        .iter()
        .map(|p| p.ready_ns.checked_sub(p.sent_ns))
        .collect::<Option<Vec<_>>>()?;
    times.sort_unstable();
    let frames = times.len();
    let at = |rank: usize| times[(frames * rank).div_ceil(100) - 1];
    let margin = 500_000_000_000 / u64::from(fps_milli);
    let late = pictures
        .iter()
        .filter(|p| {
            p.sent_ns.saturating_sub(p.due_ns) > margin
                || p.ready_ns.saturating_sub(p.due_ns) > at(50).saturating_add(margin)
        })
        .count();
    let fps = frames as f64 * 1e9 / elapsed_ns as f64;
    let ratio = fps * 1000.0 / f64::from(fps_milli);
    // Allow 1% scheduling noise. Losing over 5% of the requested cadence,
    // or missing more than one deadline in twenty, is sustained trouble.
    let verdict = if ratio >= 0.99 && late * 100 <= frames {
        Verdict::Smooth
    } else if ratio >= 0.95 && late * 20 <= frames {
        Verdict::Borderline
    } else {
        Verdict::CannotKeepUp
    };
    Some(ResultStats {
        frames,
        late,
        fps,
        highest_fps,
        p50_ms: at(50) as f64 / 1e6,
        p95_ms: at(95) as f64 / 1e6,
        p99_ms: at(99) as f64 / 1e6,
        verdict,
    })
}
/// Index of the smooth result with the shortest tail, from each codec's result and its
/// clip's measured kbps. Require headroom and at least 0.25 ms separation to avoid picking a
/// winner from noise. No winner when a contender's clip missed the requested rate by over
/// 10%: it decoded another load than the rest.
pub fn recommend(settings: Settings, results: &[Option<(ResultStats, u32)>]) -> Option<usize> {
    let mut candidates = Vec::new();
    for (i, r) in results.iter().enumerate() {
        let Some((r, kbps)) = r else { continue };
        if r.verdict != Verdict::Smooth
            || r.highest_fps < f64::from(settings.fps_milli) * 1.05 / 1000.
        {
            continue;
        }
        if kbps.abs_diff(settings.bitrate_kbps) > settings.bitrate_kbps / 10 {
            return None;
        }
        candidates.push((i, r.p95_ms));
    }
    candidates.sort_by(|a, b| a.1.total_cmp(&b.1));
    let &(i, best) = candidates.first()?;
    candidates
        .get(1)
        .is_none_or(|(_, next)| next - best >= 0.25)
        .then_some(i)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_custom_values() {
        let s = Settings::parse("1920", "1080", "59.94", "12,345", true).unwrap();
        assert_eq!((s.fps_milli, s.bitrate_kbps), (59940, 12345));
        for bad in ["", "0", "-1", "NaN", "59.9401", "4294968", "12.1.3"] {
            assert!(Settings::parse("1920", "1080", bad, "40", false).is_none());
        }
        assert!(Settings::parse("1919", "1080", "60", "10", false).is_none());
        assert!(Settings::parse("1920", "1080", "60", "0", false).is_none());
    }
    #[test]
    fn sustained_cadence_and_deadlines() {
        let mut p: Vec<_> = (0..100)
            .map(|i| Picture {
                due_ns: i * 10000000,
                sent_ns: i * 10000000,
                ready_ns: i * 10000000 + 18000000,
            })
            .collect();
        let score = |p: &[Picture], elapsed| assess(100000, p, elapsed, 125.).unwrap();
        let smooth = score(&p, 1_000_000_000);
        assert_eq!(smooth.verdict, Verdict::Smooth);
        assert_eq!(score(&p, 1_040_000_000).verdict, Verdict::Borderline);
        assert_eq!(score(&p, 1_100_000_000).verdict, Verdict::CannotKeepUp);
        let s = Settings::parse("1920", "1080", "100", "20", false).unwrap();
        assert_eq!(recommend(s, &[None, Some((smooth, 20_000))]), Some(1));
        assert_eq!(recommend(s, &[Some((smooth, 20_000)); 2]), None);
        // A faster result from a much thinner clip is not comparable.
        let faster = ResultStats {
            p95_ms: 1.,
            ..smooth
        };
        let pair = |kbps| [Some((faster, kbps)), Some((smooth, 20_000))];
        assert_eq!(recommend(s, &pair(18_500)), Some(0));
        assert_eq!(recommend(s, &pair(12_000)), None);
        for v in &mut p[..5] {
            v.ready_ns += 7000000;
        }
        let r = score(&p, 1_000_000_000);
        assert_eq!(
            (r.verdict, r.late, r.p95_ms, r.p99_ms),
            (Verdict::Borderline, 5, 18., 25.)
        );
        p[5].sent_ns += 6000000;
        assert_eq!(score(&p, 1_000_000_000).verdict, Verdict::CannotKeepUp);
        assert_eq!(recommend(s, &[None, Some((r, 20_000))]), None);
    }
    #[test]
    fn an_overtaking_picture_waits_for_the_one_before() {
        // Each pair completes backwards: 24 ms, then 1 ms after a send 10 ms later.
        let mut p: Vec<_> = (0..100)
            .map(|i| Picture {
                due_ns: i * 10_000_000,
                sent_ns: i * 10_000_000,
                ready_ns: i * 10_000_000 + if i % 2 == 0 { 24_000_000 } else { 1_000_000 },
            })
            .collect();
        p.sort_by_key(|p| p.ready_ns);
        let r = assess(100_000, &p, 1_000_000_000, 125.).unwrap();
        assert_eq!((r.p50_ms, r.p95_ms), (14., 24.));
        assert_eq!((r.late, r.verdict), (50, Verdict::CannotKeepUp));
    }
}
