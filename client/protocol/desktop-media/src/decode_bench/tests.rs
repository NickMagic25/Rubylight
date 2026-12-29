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

#[test]
fn a_panicking_worker_ends_the_run() {
    let mut bench = Bench::default();
    let (tx, rx) = std::sync::mpsc::channel();
    let tx = Mutex::new(tx);
    let wake: hosts::Waker = Arc::new(move || {
        let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(());
    });
    let hdr = Settings {
        hdr: true,
        ..settings()
    };
    assert!(bench.start_with(hdr, device(), wake, |_, _, _| panic!("test")));
    while bench.state().progress.is_some() {
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
    }
    assert!(!bench.running() && !bench.state().complete);
    bench.finish();
}
#[test]
fn a_stream_start_does_not_wait_for_a_stuck_driver() {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let mut bench = Bench::default();
    bench.thread = Some(std::thread::spawn(move || {
        let _ = rx.recv();
    }));
    bench.state.lock().unwrap().progress = Some(("AV1", Stage::Paced, 1));
    assert!(bench.running());
    let began = Instant::now();
    bench.leave();
    assert!(began.elapsed() < LEAVE * 4);
    assert!(bench.thread.is_some(), "the worker keeps its handle");
    assert!(!bench.running(), "nothing holds the screen awake");
    drop(tx);
}
#[test]
fn a_decoder_that_opens_but_refuses_pictures_is_replaced() {
    struct Fake(bool, Option<u64>);
    impl pace::Decoder for Fake {
        fn send(&mut self, _: &[u8], id: u64) -> Result<(), Failure> {
            self.1 = Some(id);
            self.0.then_some(()).ok_or(Failure::Decoder)
        }
        fn receive(&mut self) -> Result<Option<(u64, Instant)>, Failure> {
            Ok(self.1.take().map(|id| (id, Instant::now())))
        }
    }
    let clip = Clip {
        spec: ClipSpec {
            codec: Codec::Hevc,
            width: 1920,
            height: 1080,
            fps_milli: 240_000,
            bitrate_kbps: 20_000,
            hdr: false,
        },
        access_units: vec![vec![1]],
        actual_kbps: 20_000,
        generator_version: 0,
    };
    let list = |works: &[(&'static str, bool)]| {
        works
            .iter()
            .map(|&(name, works)| -> Candidate {
                Box::new(move |row| {
                    row.decoder = Some(name.into());
                    row.hardware = Some(name != "software");
                    Ok(Box::new(Fake(works, None)))
                })
            })
            .collect::<Vec<_>>()
    };
    let mut row = ResultRow {
        codec: "HEVC",
        actual_kbps: None,
        generator_version: None,
        decoder: None,
        hardware: None,
        verdict: Verdict::Unsupported,
        stats: None,
        failure: None,
    };
    let stop = AtomicBool::new(false);
    let both = list(&[("first", false), ("software", true)]);
    assert!(first_usable(both, &clip, &mut row, &stop).is_ok());
    assert_eq!(
        (row.decoder.as_deref(), row.hardware),
        (Some("software"), Some(false))
    );
    let none = list(&[("first", false)]);
    assert!(first_usable(none, &clip, &mut row, &stop).is_err());
    assert!(row.decoder.is_none());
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
    // The Windows launcher passes its renderer's device. Auto would test NVDEC
    // instead of the D3D11VA path that a stream on this adapter would use.
    #[cfg(windows)]
    let renderer = {
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice,
        };
        let mut renderer = None;
        // SAFETY: A standalone device owned until the worker has finished.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut renderer),
                None,
                None,
            )
        }
        .ok()
        .and(renderer)
    };
    #[cfg(windows)]
    let target = {
        use windows::core::Interface;
        Device {
            hardware: renderer.as_ref().map_or(media::Hardware::None, |d| {
                media::Hardware::D3d11(d.as_raw())
            }),
        }
    };
    #[cfg(not(windows))]
    let target = device();
    assert!(bench.start(s, target, Arc::new(|| {})));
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
