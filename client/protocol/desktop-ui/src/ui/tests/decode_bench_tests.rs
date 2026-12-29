//! Exercise the real page, including controller focus and the copy action.
use super::*;
use nightjar_desktop_config::decode_bench::{Failure as Reason, Report, ResultRow, Stage};
use nightjar_policy::decode_bench::{ResultStats, Settings as Spec, Verdict};

fn decode_frames() -> Frames {
    let mut f = latency_benchmark_frames(false);
    f.l.go(Screen::DecodeBenchmark);
    f
}
#[test]
fn decode_benchmark_controls_and_results() {
    let mut f = decode_frames();
    f.settle();
    for text in ["Resolution", "Refresh rate", "Bitrate", "HDR", "Start test"] {
        assert!(f.drawn.iter().any(|t| t == text), "{text} {:?}", f.drawn);
    }
    let commands = f.click_at(last_text_at(&f, "Start test"), egui::PointerButton::Primary);
    assert!(commands.iter().any(|c| matches!(
        c, Command::StartDecodeBenchmark(s)
            if s.width==1920 && s.fps_milli==60000 && s.bitrate_kbps==20000
    )));
    f.l.decode_report.progress = Some(("AV1", Stage::Generate, 42));
    f.settle();
    assert!(f.drawn.iter().any(|t| t.contains("42%")));
    let stop = f.click_at(last_text_at(&f, "Stop test"), egui::PointerButton::Primary);
    assert!(
        stop.iter()
            .any(|c| matches!(c, Command::StopDecodeBenchmark))
    );
    f.l.decode_report = Report {
        settings: Spec::parse("3840", "2160", "59.94", "35.75", true),
        results: vec![ResultRow {
            codec: "H.264",
            decoder: None,
            hardware: None,
            actual_kbps: None,
            generator_version: None,
            verdict: Verdict::Unsupported,
            stats: None,
            failure: Some(Reason::Hdr),
        }],
        ..Default::default()
    };
    f.settle();
    assert!(f.drawn.iter().any(|t| t.contains("does not support HDR")));
    f.click_at(
        last_text_at(&f, "Copy results"),
        egui::PointerButton::Primary,
    );
    assert!(f.drawn.iter().any(|t| t == "Results copied"));
}
/// One smooth, one late and one failed codec, so every kind of line is drawn.
fn sample_report() -> Report {
    let stats = |fps, late, p95_ms, verdict| ResultStats {
        verdict,
        fps,
        late,
        frames: 1200,
        p50_ms: p95_ms * 0.9,
        p95_ms,
        p99_ms: p95_ms * 1.2,
        highest_fps: fps * 1.5,
    };
    let row = |codec, stats: Option<ResultStats>, failure| ResultRow {
        codec,
        decoder: stats.map(|_| "VideoToolbox".into()),
        hardware: stats.map(|_| true),
        actual_kbps: stats.map(|_| 79_412),
        generator_version: Some(1),
        verdict: stats.map_or(Verdict::Unsupported, |s| s.verdict),
        stats,
        failure,
    };
    Report {
        settings: Spec::parse("3840", "2160", "120", "80", true),
        results: vec![
            row("H.264", None, Some(Reason::Hdr)),
            row("HEVC", Some(stats(120., 0, 3.37, Verdict::Smooth)), None),
            row(
                "AV1",
                Some(stats(103.4, 317, 12.81, Verdict::CannotKeepUp)),
                None,
            ),
        ],
        ..Default::default()
    }
}
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn decode_benchmark_screenshots() {
    use crate::config::{Language, Theme};
    let dir = std::path::PathBuf::from(std::env::var_os("NIGHTJAR_SHOTS").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    for (name, w, h, scale, lang, theme) in [
        ("phone", 393., 852., 1., Language::English, Theme::Dark),
        ("desktop", 1280., 800., 1., Language::English, Theme::Dark),
        ("tv", 1280., 720., 1.5, Language::German, Theme::Light),
        ("tv4k", 1280., 720., 3., Language::Japanese, Theme::Oled),
    ] {
        let mut f = decode_frames();
        f.size = vec2(w, h);
        f.native_ppp = scale;
        f.l.settings.language = lang;
        f.l.settings.theme = theme;
        if name.starts_with("tv") {
            f.l.tv = true;
            f.l.apple_tv = true;
            f.l.input_source = crate::input_source::InputSource::Remote;
        }
        if lang == Language::Japanese {
            let path = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT").unwrap();
            f.settle();
            f.ctx
                .data_mut(|d| d.insert_temp(crate::theme::fonts_key(), crate::strings::Lang::Ja));
            let font = egui::FontData::from_owned(std::fs::read(path).unwrap());
            f.ctx
                .set_fonts(crate::theme::definitions(crate::theme::SystemFonts {
                    regular: Some(font.clone()),
                    semibold: Some(font),
                    ..Default::default()
                }));
        }
        f.settle();
        f.shoot(&dir, name);
        if name == "phone" {
            f.l.decode_options.size = None;
            f.l.decode_options.rate = None;
            f.settle();
            let height = last_text_at(&f, "Height");
            let value = last_text_at(&f, "1080");
            assert!((height.y - value.y).abs() < 5., "{height:?} {value:?}");
            f.shoot(&dir, "phone-custom");
        }
        f.l.decode_report = sample_report();
        f.l.decode_report.progress = Some(("AV1", Stage::Generate, 42));
        f.settle();
        f.shoot(&dir, &format!("{name}-running"));
        f.l.decode_report.finish();
        f.settle();
        f.shoot(&dir, &format!("{name}-results"));
    }
}

#[test]
fn decode_benchmark_shows_finished_results_above_the_settings() {
    let mut f = decode_frames();
    f.size = vec2(393., 852.);
    f.l.decode_report = sample_report();
    f.l.decode_report.progress = Some(("AV1", Stage::Maximum, 90));
    f.settle();
    f.l.decode_report.finish();
    f.settle();
    let recommended = last_text_at(&f, "Recommended · HEVC");
    let copy = last_text_at(&f, "Copy results");
    assert!(recommended.y > 0. && recommended.y < copy.y);
    assert!(copy.y < last_text_at(&f, "Resolution").y);
    // The button that follows the last result holds the focus the Stop button had.
    f.press(Key::Enter);
    f.settle();
    assert!(f.drawn.iter().any(|t| t == "Results copied"));
}

#[test]
fn decode_benchmark_remote_opens_custom_width() {
    let mut f = decode_frames();
    f.l.decode_options.size = None;
    f.l.input_source = crate::input_source::InputSource::Remote;
    f.l.tv = true;
    f.l.apple_tv = true;
    f.settle();
    f.press(Key::ArrowDown);
    f.settle();
    f.press(Key::Enter);
    assert!(numpad::is_open(&f.ctx), "{:?}", f.drawn);
}
