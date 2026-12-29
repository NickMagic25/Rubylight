//! Local fixtures exercise the decoder independently of the encoder build.
use super::*;
use crate::{latency_bench, mp4};
fn device() -> Device {
    Device {
        hardware: media::Hardware::Auto(std::ptr::null_mut(), None),
        #[cfg(target_os = "linux")]
        native: crate::config::NativeDecoding::Automatic,
        #[cfg(target_os = "linux")]
        dmabuf: false,
    }
}
fn settings() -> Settings {
    Settings::parse("1920", "1080", "60", "20", false).unwrap()
}
#[test]
fn skips_hdr_h264_and_reports_encoder_errors() {
    let s = Settings {
        hdr: true,
        ..settings()
    };
    let state = Mutex::new(Report {
        settings: Some(s),
        ..Default::default()
    });
    run(
        s,
        device(),
        &AtomicBool::new(false),
        &state,
        &|| {},
        |_, _, _| Err(ClipError::Encoder("private error".into())),
    );
    let report = state.into_inner().unwrap();
    assert_eq!(report.results[0].failure, Some(Failure::Hdr));
    assert_eq!(report.results[1].failure, Some(Failure::Generation));
    assert!(!report.json().contains("private"));
    assert!(report.recommended.is_none());
}
#[test]
fn stops_during_generation() {
    let state = Mutex::default();
    run(
        settings(),
        device(),
        &AtomicBool::new(false),
        &state,
        &|| {},
        |_, cancel, _| {
            cancel.store(true, Ordering::Release);
            Err(ClipError::Cancelled)
        },
    );
    let report = state.into_inner().unwrap();
    assert!(!report.complete && report.progress.is_none() && report.results.is_empty());
}
#[test]
#[ignore = "36 seconds of real decoding plus settling time; use release"]
fn bundled_1080p() {
    let s = settings();
    let state = Mutex::new(Report {
        settings: Some(s),
        ..Default::default()
    });
    run(
        s,
        device(),
        &AtomicBool::new(false),
        &state,
        &|| {},
        |spec, _, _| {
            let (codec, bytes) = match spec.codec {
                Codec::H264 => (Codec::H264, latency_bench::H264_CLIP),
                Codec::Hevc => (Codec::Hevc, latency_bench::HEVC_CLIP),
                Codec::Av1 => (Codec::Av1, latency_bench::AV1_CLIP),
            };
            let clip = mp4::read(bytes).unwrap();
            let actual_kbps = (clip.samples.iter().map(Vec::len).sum::<usize>() * 8 * 60
                / clip.samples.len()
                / 1000) as u32;
            Ok(Clip {
                spec: ClipSpec {
                    codec,
                    width: 1920,
                    height: 1080,
                    fps_milli: 60000,
                    bitrate_kbps: actual_kbps,
                    hdr: false,
                },
                access_units: clip.samples,
                actual_kbps,
                generator_version: 0,
            })
        },
    );
    let report = state.into_inner().unwrap();
    println!("{}", report.json());
    assert!(report.results.iter().all(|r| r.stats.is_some()));
}

#[test]
fn refuses_unavailable_or_insufficient_memory() {
    assert!(!fits(1, None));
    assert!(!fits(2049, Some(2048)));
    assert!(fits(2048, Some(2048)));
}
#[test]
fn renderer_wait_preserves_a_live_worker() {
    let mut bench = Bench::default();
    let (tx, rx) = std::sync::mpsc::channel();
    bench.thread = Some(std::thread::spawn(move || {
        rx.recv().unwrap();
    }));
    assert!(!bench.finish_until(Instant::now()));
    assert!(bench.stop.load(Ordering::Acquire));
    assert!(bench.thread.is_some());
    tx.send(()).unwrap();
    assert!(bench.finish_until(Instant::now() + Duration::from_secs(1)));
    assert!(bench.thread.is_none());
}

/// One run per invocation to keep timing independent of other workloads.
#[test]
#[ignore = "release only, set NIGHTJAR_BENCH_CASE to 1080, 1080hdr, 2160 or 2160hdr"]
fn generated_workload() {
    let case = std::env::var("NIGHTJAR_BENCH_CASE").unwrap();
    let (w, h, rate) = match case.trim_end_matches("hdr") {
        "1080" => ("1920", "1080", "20"),
        "2160" => ("3840", "2160", "80"),
        _ => panic!("unknown benchmark case"),
    };
    let s = Settings::parse(w, h, "60", rate, case.ends_with("hdr")).unwrap();
    let mut bench = Bench::default();
    assert!(bench.start(s, device(), Arc::new(|| {})));
    let deadline = Instant::now() + Duration::from_secs(120);
    while bench.state().progress.is_some() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(100));
    }
    bench.finish();
    let report = bench.state();
    println!("{}", report.json());
    assert!(report.complete);
    assert_eq!(report.results.len(), 3);
    for row in report.results {
        if s.hdr && row.codec == "H.264" {
            assert_eq!(row.failure, Some(Failure::Hdr));
        } else {
            assert!(row.stats.is_some(), "{}", row.codec);
        }
    }
}
