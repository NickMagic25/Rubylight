//! Exercise every valid format without requiring a GPU or a running host.
use nightjar_bench_clip::*;
use std::sync::atomic::{AtomicBool, Ordering};

fn specs() -> impl Iterator<Item = ClipSpec> {
    [
        (Codec::H264, false),
        (Codec::Hevc, false),
        (Codec::Hevc, true),
        (Codec::Av1, false),
        (Codec::Av1, true),
    ]
    .into_iter()
    .map(|(codec, hdr)| ClipSpec {
        codec,
        hdr,
        width: 640,
        height: 360,
        fps_milli: 59940,
        bitrate_kbps: 5000,
    })
}

#[test]
fn limits() {
    let s = specs().next().unwrap();
    for invalid in [
        ClipSpec { width: 638, ..s },
        ClipSpec { height: 361, ..s },
        ClipSpec { height: 4322, ..s },
        ClipSpec {
            fps_milli: 9999,
            ..s
        },
        ClipSpec {
            fps_milli: 480001,
            ..s
        },
        ClipSpec {
            bitrate_kbps: 999,
            ..s
        },
        ClipSpec {
            bitrate_kbps: 500001,
            ..s
        },
        ClipSpec { hdr: true, ..s },
    ] {
        assert!(matches!(validate(&invalid), Err(ClipError::Invalid(_))));
    }
    let high = ClipSpec {
        width: 7680,
        height: 4320,
        fps_milli: 480000,
        bitrate_kbps: 500000,
        ..s
    };
    validate(&high).unwrap();
    assert!(estimate_peak_bytes(&high) > estimate_peak_bytes(&s));
    validate(&ClipSpec {
        fps_milli: 10000,
        bitrate_kbps: 1000,
        ..s
    })
    .unwrap();
}

fn make(s: &ClipSpec) -> Clip {
    let mut n = 0;
    let clip = generate(s, &false.into(), &mut |p| {
        n += 1;
        assert_eq!(
            p,
            Progress {
                frame: n,
                total: 16
            }
        );
    })
    .unwrap();
    assert_eq!(clip.access_units.len(), 16);
    let bytes = clip.access_units.iter().map(Vec::len).sum::<usize>() as u64;
    assert_eq!(
        clip.actual_kbps,
        ((bytes * u64::from(s.fps_milli) + 1_000_000) / 2_000_000) as u32
    );
    assert!(
        clip.actual_kbps.abs_diff(s.bitrate_kbps) <= s.bitrate_kbps / 10,
        "{s:?}: {}",
        clip.actual_kbps
    );
    clip
}

#[test]
fn key_then_inter_and_rate() {
    for s in specs() {
        let clip = make(&s);
        for (i, au) in clip.access_units.iter().enumerate() {
            if s.codec == Codec::Av1 {
                assert!(au.starts_with(&[0x12, 0]));
                assert_eq!(au[2] >> 3, if i == 0 { 1 } else { 6 });
                if s.hdr && i == 0 {
                    assert!(au.windows(4).any(|w| w == [0x2a, 6, 1, 3]));
                    assert!(au.windows(3).any(|w| w == [0x2a, 26, 2]));
                }
            } else {
                assert!(au.starts_with(&[0, 0, 0, 1]));
                let avc = s.codec == Codec::H264;
                let types: Vec<_> = au
                    .windows(4)
                    .filter(|w| w[..3] == [0, 0, 1])
                    .map(|w| if avc { w[3] & 31 } else { (w[3] >> 1) & 63 })
                    .collect();
                let required: &[u8] = match (avc, i) {
                    (true, 0) => &[7, 8, 5],
                    (false, 0) => &[32, 33, 34, 20],
                    _ => &[1],
                };
                for ty in required {
                    assert!(types.contains(ty), "{types:?}");
                }
                assert!(!types.contains(&if avc { 12 } else { 38 }));
                if s.hdr && i == 0 {
                    assert!(types.contains(&39));
                }
            }
        }
    }
}

/// The codecs are compared with each other, so a dense or thin rate must reach all of them.
#[test]
fn dense_and_thin_rates_reach_every_codec() {
    for s in specs() {
        for bitrate_kbps in [2000, 100_000] {
            make(&ClipSpec { bitrate_kbps, ..s });
        }
    }
}

#[test]
fn identical_with_concurrent_callers() {
    for s in specs() {
        let baseline = make(&s);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| assert!(make(&s) == baseline));
            }
        });
    }
}

#[test]
fn cancellation() {
    for s in specs() {
        let flag = AtomicBool::new(false);
        let result = generate(&s, &flag, &mut |p| {
            assert_eq!(p.frame, 1);
            flag.store(true, Ordering::Relaxed)
        });
        assert_eq!(result, Err(ClipError::Cancelled));
        assert_eq!(
            generate(&s, &flag, &mut |_| panic!()),
            Err(ClipError::Cancelled)
        );
    }
}

#[test]
#[ignore = "release-only 4K workload"]
fn uhd() {
    for s in specs() {
        make(&ClipSpec {
            width: 3840,
            height: 2160,
            bitrate_kbps: 80000,
            ..s
        });
    }
}
