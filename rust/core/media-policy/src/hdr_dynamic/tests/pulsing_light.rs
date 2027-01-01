//! A small bright light whose own brightness changes must not move the brightness
//! instructions for the whole picture (Nightjar #521), and scenes must still be followed.
//! Made-up pictures on the GPU pass's 240x135 grid, no hardware.

use super::*;
use crate::dovi::Level1;

const GRID: u32 = 240 * 135;
const RATES: [u64; 4] = [30, 60, 120, 240];

/// A histogram with the grid spread like a bell around `nits`.
fn room(nits: f32) -> [u32; 1024] {
    let centre = nits_to_pq(nits) * 1024.;
    let weight = |bin: usize| (-((bin as f32 - centre) / 50.).powi(2)).exp();
    let sum: f32 = (0..1024).map(weight).sum();
    std::array::from_fn(|bin| (weight(bin) / sum * GRID as f32).round() as u32)
}

/// `share` of the picture replaced by one flat `nits` area.
fn with_area(mut bins: [u32; 1024], share: f32, nits: f32) -> [u32; 1024] {
    for count in &mut bins {
        *count = (*count as f32 * (1. - share)).round() as u32;
    }
    bins[((nits_to_pq(nits) * 1024.) as usize).min(1023)] += (GRID as f32 * share).round() as u32;
    bins
}

fn measure(bins: &[u32; 1024]) -> FrameStats {
    let centre = |bin: usize| (bin as f32 + 0.5) / 1024.;
    let low = bins.iter().position(|&count| count > 0).unwrap();
    let high = bins.iter().rposition(|&count| count > 0).unwrap();
    FrameStats::from_histogram(bins, centre(low), centre(high)).unwrap()
}

#[derive(Clone, Copy)]
struct Sent {
    at: f32,
    cut: bool,
    l1: Level1,
    vivid: Vivid,
    hdr10_plus: Hdr10Plus,
}

impl Sent {
    fn of(at: f32, smoothed: &Smoothed) -> Self {
        Self {
            at,
            cut: smoothed.scene_cut,
            l1: Level1::from_stats(&smoothed.stats).unwrap(),
            vivid: Vivid::from_stats(&smoothed.stats).unwrap(),
            hdr10_plus: Hdr10Plus::from_stats(&smoothed.stats).unwrap(),
        }
    }
}

/// What the pictures of `scene` (a histogram for each second) carry at `rate` a second.
fn replay(rate: u64, seconds: f32, scene: impl Fn(f32) -> [u32; 1024]) -> Vec<Sent> {
    let mut smoother = StatsSmoother::default();
    let start = Instant::now();
    (0..(seconds * rate as f32) as u64)
        .map(|picture| {
            let at = picture as f32 / rate as f32;
            let now = start + Duration::from_micros(picture * 1_000_000 / rate);
            Sent::of(at, &smoother.update_at(&measure(&scene(at)), now).unwrap())
        })
        .collect()
}

/// The largest difference of `code` between two pictures at most a second apart, and
/// between two neighbours.
fn movement(sent: &[Sent], rate: u64, code: impl Fn(&Sent) -> u16) -> (u16, u16) {
    let codes: Vec<u16> = sent.iter().map(code).collect();
    let second = codes
        .windows(rate as usize + 1)
        .map(|w| w.iter().max().unwrap() - w.iter().min().unwrap())
        .max()
        .unwrap();
    let step = codes.windows(2).map(|w| w[0].abs_diff(w[1])).max().unwrap();
    (second, step)
}

fn linear_code(value: u32) -> u16 {
    (nits_to_pq(value as f32 / 10.) * 4095.).round() as u16
}

#[test]
fn a_pulsing_light_leaves_the_whole_picture_alone() {
    let dark = room(1.5);
    let mut failed = Vec::new();
    for hz in [0.5, 1., 3., 8.] {
        for share in [0.0005, 0.002, 0.01] {
            for rate in RATES {
                // In view from the first to the ninth second, between 60 and 1500 nits.
                let sent = replay(rate, 9., |at| {
                    if at < 1. {
                        return dark;
                    }
                    let pulse = 0.5 - 0.5 * (std::f32::consts::TAU * hz * at).cos();
                    with_area(dark, share, 60. * 25f32.powf(pulse))
                });
                let view = &sent[4 * rate as usize..];
                let l1 = movement(view, rate, |s| s.l1.max_pq);
                let mean = movement(view, rate, |s| s.vivid.average_maxrgb);
                let vivid = movement(view, rate, |s| s.vivid.maximum_maxrgb);
                let plus = movement(view, rate, |s| linear_code(s.hdr10_plus.maxscl));
                let plus_mean = movement(view, rate, |s| linear_code(s.hdr10_plus.average_maxrgb));
                println!(
                    "{hz} Hz, {:.2}% of the picture, {rate}/s: within a second (and a picture) \
                     L1 max {l1:?}, Vivid max {vivid:?} mean {mean:?}, HDR10+ maxSCL {plus:?} mean {plus_mean:?}",
                    share * 100.
                );
                assert!(view.iter().all(|s| !s.cut));
                if [l1, vivid, plus, plus_mean]
                    .iter()
                    .any(|&(second, _)| second > 10)
                    // The mean's own small change is real and stays.
                    || mean.0 > 15
                {
                    failed.push((hz, share, rate));
                }
            }
        }
    }
    assert!(
        failed.is_empty(),
        "{} of 48 breathe: {failed:?}",
        failed.len()
    );
}

/// Seconds from `from` on until L1's mean and maximum stay within 5% of `end`.
fn settled(sent: &[Sent], from: f32, end: [u32; 1024]) -> f32 {
    let want = Level1::from_stats(&measure(&end)).unwrap();
    let off = |is: u16, want: u16| f32::from(is.abs_diff(want)) > 0.05 * f32::from(want);
    sent.iter()
        .rfind(|s| s.at >= from && (off(s.l1.max_pq, want.max_pq) || off(s.l1.avg_pq, want.avg_pq)))
        .map_or(0., |s| s.at - from)
}

#[test]
fn scenes_flashes_and_menus_are_still_followed() {
    let (dark, day) = (room(1.5), room(150.));
    let menu = with_area(dark, 0.4, 300.);
    let light = with_area(dark, 0.002, 1500.);
    let fade = |from: f32, to: f32| {
        move |at: f32| room(from * (to / from).powf(((at - 3.) / 2.).clamp(0., 1.)))
    };
    type Scene<'a> = Box<dyn Fn(f32) -> [u32; 1024] + 'a>;
    let step = |before, after, from: f32, to: f32| -> Scene<'_> {
        Box::new(move |at| {
            if (from..to).contains(&at) {
                after
            } else {
                before
            }
        })
    };
    // Name, scene, when it is over, where it ends, the longest it may take.
    let cases: [(&str, Scene<'_>, f32, [u32; 1024], f32); 9] = [
        ("dark to day, cut", step(dark, day, 3., 99.), 3., day, 0.),
        ("day to dark, cut", step(day, dark, 3., 99.), 3., dark, 0.),
        (
            "dark to day in 2 s",
            Box::new(fade(1.5, 150.)),
            5.,
            day,
            0.1,
        ),
        (
            "day to dark in 2 s",
            Box::new(fade(150., 1.5)),
            5.,
            dark,
            0.5,
        ),
        (
            "flash of 0.1 s",
            step(dark, room(800.), 3., 3.1),
            3.1,
            dark,
            0.15,
        ),
        (
            "explosion of 0.6 s",
            step(dark, room(800.), 3., 3.6),
            3.6,
            dark,
            0.15,
        ),
        ("menu opens", step(dark, menu, 3., 99.), 3., menu, 0.),
        (
            "menu closes after 0.5 s",
            step(dark, menu, 3., 3.5),
            3.5,
            dark,
            0.15,
        ),
        ("light leaves", step(dark, light, 1., 5.), 5., dark, 3.),
    ];
    let mut failed = Vec::new();
    for (name, scene, over, end, limit) in &cases {
        for rate in RATES {
            let seconds = settled(&replay(rate, over + 9., scene), *over, *end);
            println!("{name}, {rate}/s: within 5% after {seconds:.2} s");
            if seconds > *limit {
                failed.push((*name, rate, seconds));
            }
        }
    }
    assert!(failed.is_empty(), "too slow: {failed:?}");
}

#[test]
fn a_new_highlight_is_taken_at_once_and_eases_out_after_the_hold() {
    let light = with_area(room(1.5), 0.002, 1500.);
    let sent = replay(120, 14., |at| {
        if (1. ..3.).contains(&at) {
            light
        } else {
            room(1.5)
        }
    });
    let high = Level1::from_stats(&measure(&light)).unwrap().max_pq;
    let at = |seconds: f32| sent[(seconds * 120.) as usize].l1.max_pq;
    // Never clipped for long: within 1% of the signal range after 0.2 s.
    assert!(at(1.2) + 40 > high, "{} of {high}", at(1.2));
    // Held for two seconds after the light has gone, then down gently.
    assert!(at(4.95) + 2 > high);
    let (_, step) = movement(&sent[3 * 120..], 120, |s| s.l1.max_pq);
    assert!(step <= 20, "{step} codes in one picture");
    assert_eq!(
        at(13.),
        Level1::from_stats(&measure(&room(1.5))).unwrap().max_pq
    );
}

#[test]
fn a_still_desktop_does_not_keep_an_old_peak() {
    let start = Instant::now();
    let at = |millis: u64| start + Duration::from_millis(millis);
    let (plain, light) = (
        measure(&room(1.5)),
        measure(&with_area(room(1.5), 0.002, 1500.)),
    );
    let mut smoother = StatsSmoother::default();
    // The first picture of a stream is taken as it is.
    assert_eq!(smoother.update_at(&light, at(0)).unwrap().stats, light);
    // Nothing moves for ten seconds, then one picture without the light is all there is.
    let only = smoother.update_at(&plain, at(10_000)).unwrap();
    assert!(!only.scene_cut);
    assert!((only.stats.max_pq - plain.max_pq).abs() < 0.002);
    assert!((only.stats.mean_pq - plain.mean_pq).abs() < 0.002);
}
