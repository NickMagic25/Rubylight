//! What a virtual monitor advertises and which id names it: mode lists, the timing numbers
//! behind one `(width, height, refresh)`, monitor ids and container GUIDs.
//!
//! Adapted from punktfunk's `pf_driver_proto::vdisplay` (Enrico Bühler (unom), MIT OR
//! Apache-2.0). Refresh rates are millihertz here, as the Rubylight host keeps them, so a
//! 59.94 Hz client gets a 59.94 Hz mode instead of a rounded one.

use alloc::vec::Vec;

/// Largest width or height the driver accepts.
pub const MAX_DIMENSION: u32 = 16384;
/// Slowest and fastest refresh, in millihertz: 1 Hz to 1000 Hz, so 120, 240 and 480 Hz fit.
pub const MIN_REFRESH_MHZ: u32 = 1_000;
pub const MAX_REFRESH_MHZ: u32 = 1_000_000;
/// Monitor ids are `1..=MAX_MONITOR_ID`: the IddCx connector index must stay below the
/// adapter's `MaxMonitorsSupported` of 16.
pub const MAX_MONITOR_ID: u32 = 15;
/// The adapter's `MaxMonitorsSupported`.
pub const MAX_MONITORS: u32 = 16;

/// One resolution and the refresh rates (millihertz) it offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub refresh_mhz: Vec<u32>,
}

/// One `(width, height, refresh)`: a mode list flattened over its refresh rates.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ModeItem {
    pub width: u32,
    pub height: u32,
    pub refresh_mhz: u32,
}

/// Flatten a mode list in the order the mode DDIs report it.
pub fn flatten(modes: &[Mode]) -> impl Iterator<Item = ModeItem> + '_ {
    modes.iter().flat_map(|m| {
        m.refresh_mhz.iter().map(|&refresh_mhz| ModeItem {
            width: m.width,
            height: m.height,
            refresh_mhz,
        })
    })
}

/// How many resolutions a monitor's list may accumulate across resizes.
pub const MODE_LIST_CAP: usize = 12;
/// Rates a faster mode can fall back to when Windows refuses it. It dropped 4K at 1000 Hz on a
/// Windows 11 23H2 PC (issue #40), also with libvirtualdisplay. The host offers a slower one
/// itself where Windows refuses these too.
const FAST_RATES: [u32; 2] = [480_000, 240_000];
/// The rates every size offers: the `asked` ones, and nothing slower that a game could pull the
/// display down to. A game in exclusive fullscreen picks from this list, and at the stream's
/// own rate every drift between the two clocks costs pictures: Dark Souls III fell from 60
/// to about 40 new pictures a second for two seconds in every twenty (issue #460).
/// Only beside a rate above 480 Hz, which Windows may refuse, stand 480 and 240 Hz. Never a rate
/// above the asked one: a game picking the fastest would run faster than the stream asked for
/// (issue #119).
fn offered_rates(asked: &[u32]) -> Vec<u32> {
    let mut rates: Vec<u32> = Vec::new();
    for &rate in asked {
        if !rates.contains(&rate) {
            rates.push(rate);
        }
    }
    if rates.iter().any(|&rate| rate > FAST_RATES[0]) {
        for rate in FAST_RATES {
            if !rates.contains(&rate) {
                rates.push(rate);
            }
        }
    }
    rates
}

/// Append each missing size up to [`MODE_LIST_CAP`], at the rates it offers for `asked`.
/// Existing order, including the preferred mode, stays.
fn add_sizes(into: &mut Vec<Mode>, sizes: impl IntoIterator<Item = (u32, u32)>, asked: &[u32]) {
    for (width, height) in sizes {
        if into.len() >= MODE_LIST_CAP {
            break;
        }
        if !into.iter().any(|m| (m.width, m.height) == (width, height)) {
            into.push(Mode {
                width,
                height,
                refresh_mhz: offered_rates(asked),
            });
        }
    }
}

/// Add the sizes a monitor advertised before (`history`) to `into`. Windows pins a monitor's
/// settable set when it arrives, so they stay available, but at the rates `asked` for now:
/// an earlier stream's 1000 Hz must not come back (issue #119), and neither may its 60 Hz.
pub fn add_history(into: &mut Vec<Mode>, history: &[Mode], asked: &[u32]) {
    add_sizes(into, history.iter().map(|m| (m.width, m.height)), asked);
}

/// The list a monitor advertises: the requested mode first, then the fallback sizes, then the
/// sizes it advertised before (`history`, empty when it is created). Every size has the
/// requested rates, so the display stays as fast as the host made it whatever a game picks.
#[must_use]
pub fn advertised_modes(requested: Mode, history: &[Mode]) -> Vec<Mode> {
    advertised_screens(None, requested, history)
}

/// [`advertised_modes`] for a monitor that serves both `screens` of a foldable. While
/// `requested` is one of them, the other follows it, before every fallback.
#[must_use]
pub fn advertised_screens(
    screens: Option<&[(u32, u32); 2]>,
    requested: Mode,
    history: &[Mode],
) -> Vec<Mode> {
    let size = (requested.width, requested.height);
    let other = match screens {
        Some(&[a, b]) if a == size => Some(b),
        Some(&[a, b]) if b == size => Some(a),
        _ => None,
    };
    let asked = &requested.refresh_mhz;
    let mut modes = Vec::new();
    add_sizes(&mut modes, [size].into_iter().chain(other), asked);
    add_sizes(&mut modes, FALLBACK_SIZES, asked);
    add_history(&mut modes, history, asked);
    modes
}

/// The refreshes a live monitor may still be asked for: once, twice or four times a usual frame
/// rate.
const LATER_RATES: [u32; 12] = [
    90_000, 120_000, 144_000, 165_000, 180_000, 200_000, 240_000, 288_000, 330_000, 360_000,
    480_000, 1_000_000,
];

/// What a monitor says about itself when it arrives: the `listed` modes, and the first size also
/// at every faster rate of [`LATER_RATES`]. A stream that comes back from another device can need
/// one, and Windows switches a live monitor to an offered mode only if the monitor had it from the
/// start. Games find the offered modes alone (`IddCxMonitorUpdateModes2`, the target modes).
#[must_use]
pub fn described_modes(mut listed: Vec<Mode>) -> Vec<Mode> {
    if let Some(first) = listed.first_mut() {
        let fastest = first.refresh_mhz.iter().copied().max().unwrap_or(0);
        let faster = LATER_RATES.iter().filter(|&&rate| rate > fastest + 1_000);
        first.refresh_mhz.extend(faster);
    }
    listed
}

/// Let fullscreen games enlarge a fixed-size HUD without changing the preferred desktop.
/// Like every size, these run at the rates the first mode was asked for.
/// Expand only the copy sent to Windows. Derived sizes must never occupy history slots.
#[must_use]
pub fn with_game_sizes(mut modes: Vec<Mode>) -> Vec<Mode> {
    let Some(first) = modes.first() else {
        return modes;
    };
    let (w, h, rates) = (first.width, first.height, first.refresh_mhz.clone());
    let mut add = |width: u32, height: u32| {
        if !modes.iter().any(|m| (m.width, m.height) == (width, height)) {
            modes.push(Mode {
                width,
                height,
                refresh_mhz: rates.clone(),
            });
        }
    };
    let mut add_scaled = |width: u32, height: u32| {
        if width.min(height) >= 720 && width.max(height) >= 1280 {
            add(width, height);
        }
    };
    // Round proportional sizes down to whole chroma pairs on both axes.
    let three_quarters = |n: u32| (n - n.div_ceil(4)) & !1;
    add_scaled(three_quarters(w), three_quarters(h));
    add_scaled((w / 2) & !1, (h / 2) & !1);
    // Panels with extra rows above a 16:10 picture (e.g. 3024×1964) also
    // get the exact 16:10 half-width size (1512×945).
    if w > h && w.is_multiple_of(16) && w / 16 * 10 < h {
        add_scaled(w / 2, w / 16 * 5);
    }
    // 2026-12-30: append classic fullscreen sizes after every existing mode. An
    // exact full-height 4:3 image needs a whole number of 4x3 blocks.
    let full_height = (h / 3).saturating_mul(4);
    for (width, height) in [
        (800, 600),
        (1024, 768),
        (1280, 960),
        (1600, 1200),
        (full_height, h),
    ] {
        if width <= w && height <= h && height >= 600 && height.is_multiple_of(6) {
            add(width, height);
        }
    }
    modes
}

/// Fallbacks after the requested mode, so a topology change still finds a mode.
/// Include 1440p even when a client requests 4K, allowing games to render at a
/// lower desktop resolution while the negotiated stream stays at 4K.
const FALLBACK_SIZES: [(u32, u32); 3] = [(2560, 1440), (1920, 1080), (1280, 720)];

/// The numbers of a `DISPLAYCONFIG_VIDEO_SIGNAL_INFO` without the OS struct. Total size
/// equals active size (no invented blanking), so the driver stamps one region into both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignalInfo {
    /// Pixels per second. u64 because 8K at 240 Hz alone is 7.96e9.
    pub pixel_rate: u64,
    /// `hSyncFreq` as `(numerator, denominator)`, saturated into u32.
    pub h_sync: (u32, u32),
    /// `vSyncFreq`: the refresh rate as a reduced fraction of hertz.
    pub v_sync: (u32, u32),
    /// `AdditionalSignalInfo` read as `videoStandard`: 255 (other), with the vSync
    /// frequency divider in bits 16..21.
    pub video_standard: u32,
}

const fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

/// `refresh_mhz` as a reduced fraction of hertz: 60000 is `60/1`, 59940 is `2997/50`.
#[must_use]
pub const fn refresh_rational(refresh_mhz: u32) -> (u32, u32) {
    let g = gcd(refresh_mhz, 1000);
    if g == 0 {
        return (0, 1);
    }
    (refresh_mhz / g, 1000 / g)
}

/// The signal description both mode DDI families report (IddSampleDriver's shape): pixel
/// rate = refresh · width · height and total == active. Monitor modes pass divider 0 and
/// target modes 1, the only difference between the two.
#[must_use]
pub fn signal_info(
    width: u32,
    height: u32,
    refresh_mhz: u32,
    v_sync_freq_divider: u32,
) -> SignalInfo {
    let (num, den) = refresh_rational(refresh_mhz);
    SignalInfo {
        pixel_rate: u64::from(refresh_mhz) * u64::from(width) * u64::from(height) / 1000,
        h_sync: (
            u32::try_from(u64::from(num) * u64::from(height)).unwrap_or(u32::MAX),
            den,
        ),
        v_sync: (num, den),
        video_standard: 255 | (v_sync_freq_divider << 16),
    }
}

/// Bounds for a mode the host asks for: generous, but no zero or absurd value reaches the
/// EDID and [`signal_info`] arithmetic.
#[must_use]
pub fn valid_mode(width: u32, height: u32, refresh_mhz: u32) -> bool {
    (1..=MAX_DIMENSION).contains(&width)
        && (1..=MAX_DIMENSION).contains(&height)
        && (MIN_REFRESH_MHZ..=MAX_REFRESH_MHZ).contains(&refresh_mhz)
}

/// Why no monitor id was chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdError {
    /// The exact id asked for is held by another process; retry once it departs.
    Busy,
    /// Every id is taken.
    Full,
}

/// Pick the id for a new monitor. `live` lists the ids on the device and whether the caller
/// owns each. A free `preferred` id in `1..=MAX_MONITOR_ID` wins, so a client keeps a stable
/// identity and Windows reapplies its saved per-monitor settings. A live holder is never
/// displaced: with `exact` and another process holding the id the answer is
/// [`IdError::Busy`], otherwise the lowest free id. Reusing freed ids keeps the connector
/// index bounded, so a new monitor reuses a departed one's OS target slot instead of
/// leaving a ghost behind.
pub fn choose_id(live: &[(u32, bool)], preferred: u32, exact: bool) -> Result<u32, IdError> {
    let taken = |id: u32| live.iter().find(|(l, _)| *l == id);
    if (1..=MAX_MONITOR_ID).contains(&preferred) {
        match taken(preferred) {
            None => return Ok(preferred),
            Some((_, false)) if exact => return Err(IdError::Busy),
            Some(_) => {}
        }
    }
    (1..=MAX_MONITOR_ID)
        .find(|&id| taken(id).is_none())
        .ok_or(IdError::Full)
}

/// The id `stable` (the host's per-client 64-bit display id) prefers: stable for a client,
/// spread over `1..=MAX_MONITOR_ID`.
#[must_use]
pub const fn preferred_id(stable: u64) -> u32 {
    1 + (stable % MAX_MONITOR_ID as u64) as u32
}

/// Base of the container GUIDs, `{d8031c89-ba11-4ec5-8104-9b390fa0xxxx}`.
const CONTAINER_BASE: u128 = 0xd803_1c89_ba11_4ec5_8104_9b39_0fa0_0000;

/// A deterministic container GUID per monitor id (it groups a monitor's targets into one
/// device), as `(Data1, Data2, Data3, Data4)`.
#[must_use]
pub const fn container_guid(id: u32) -> (u32, u16, u16, [u8; 8]) {
    let (d1, d2, d3, mut d4) = crate::guid_fields(CONTAINER_BASE);
    d4[6] = (id >> 8) as u8;
    d4[7] = id as u8;
    (d1.wrapping_add(id), d2, d3, d4)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(width: u32, height: u32, refresh_mhz: &[u32]) -> Mode {
        Mode {
            width,
            height,
            refresh_mhz: refresh_mhz.to_vec(),
        }
    }

    #[test]
    fn the_requested_mode_leads_then_fallbacks_then_history() {
        let history = [mode(3840, 2160, &[60_000]), mode(1920, 1080, &[144_000])];
        let list = advertised_modes(mode(2560, 1440, &[240_000]), &history);
        // History adds 4K without duplicating 1080p, and no size keeps a rate of its own.
        assert_eq!(
            list,
            [(2560, 1440), (1920, 1080), (1280, 720), (3840, 2160)].map(|(w, h)| mode(
                w,
                h,
                &[240_000]
            ))
        );
        let flat: Vec<_> = flatten(&list[..2])
            .map(|i| (i.width, i.height, i.refresh_mhz))
            .collect();
        assert_eq!(flat, [(2560, 1440, 240_000), (1920, 1080, 240_000)]);
    }

    #[test]
    fn a_game_finds_no_rate_below_the_displays_at_any_size() {
        // Issue #460: a 60 fps game took the display from 120 or 240 Hz to the stream's 60 Hz.
        for size in [(3840, 2160), (2560, 1440), (2400, 1080), (3024, 1964)] {
            for rate in [60_000, 119_880, 120_000, 144_000, 240_000, 480_000] {
                let slow = advertised_modes(mode(1280, 720, &[60_000]), &[]);
                let list = with_game_sizes(advertised_modes(mode(size.0, size.1, &[rate]), &slow));
                assert!(
                    flatten(&list).all(|m| m.refresh_mhz == rate),
                    "{size:?}@{rate}: {list:?}"
                );
            }
        }
    }

    #[test]
    fn a_remembered_rate_next_to_the_asked_one_does_not_come_back() {
        for (asked, stale) in [
            (60_000, 59_997),
            (60_000, 59_500),
            (59_951, 60_000),
            (120_000, 119_880),
        ] {
            let history = [
                mode(2560, 1440, &[stale]),
                mode(2560, 1080, &[stale, asked]),
            ];
            let list = advertised_modes(mode(2560, 1440, &[asked]), &history);
            assert!(flatten(&list).all(|m| m.refresh_mhz == asked), "{list:?}");
            assert!(list.contains(&mode(2560, 1080, &[asked])));
        }
    }

    #[test]
    fn fullscreen_sizes_keep_the_native_desktop_first_and_follow_its_refresh() {
        let history = advertised_modes(mode(3024, 1964, &[119_880]), &[]);
        let list = with_game_sizes(history.clone());
        assert_eq!(list[0], mode(3024, 1964, &[119_880]));
        for (w, h) in [(2268, 1472), (1512, 982), (1512, 945)] {
            assert!(list.contains(&mode(w, h, &[119_880])));
        }
        let slower = with_game_sizes(advertised_modes(mode(3024, 1964, &[60_000]), &history));
        assert_eq!(slower.len(), list.len());
        assert!(flatten(&slower).all(|m| m.refresh_mhz == 60_000));
    }

    #[test]
    fn scaled_sizes_skip_small_modes_and_list_a_standard_size_once() {
        let list = with_game_sizes(advertised_modes(mode(1920, 1080, &[144_000]), &[]));
        assert!(list.contains(&mode(1440, 810, &[144_000])));
        assert!(!list.iter().any(|m| m.width == 960));
        let list = with_game_sizes(advertised_modes(mode(3840, 2160, &[240_000]), &[]));
        assert_eq!(list.iter().filter(|m| m.width == 1920).count(), 1);
        assert_eq!(list[2], mode(1920, 1080, &[240_000]));
    }

    #[test]
    fn classic_modes_fit_once_after_existing_modes_without_changing_the_preference() {
        for (w, h) in [
            (1920, 1080),
            (2560, 1440),
            (3840, 2160),
            (1600, 1200),
            (1280, 720),
        ] {
            let original = advertised_modes(mode(w, h, &[120_000]), &[]);
            let list = with_game_sizes(original.clone());
            assert!(list.starts_with(&original));
            for size in [
                (800, 600),
                (1024, 768),
                (1280, 960),
                (1600, 1200),
                (h / 3 * 4, h),
            ] {
                let found = list.iter().filter(|m| (m.width, m.height) == size).count();
                assert_eq!(
                    found,
                    usize::from(size.0 <= w && size.1 <= h),
                    "{w}x{h}: {size:?}"
                );
            }
            assert_eq!(with_game_sizes(list.clone()), list);
        }
    }

    #[test]
    fn proportional_sizes_round_down_on_both_axes_in_either_orientation() {
        for (w, h) in [(3026, 1962), (1962, 3026)] {
            let list = with_game_sizes(advertised_modes(mode(w, h, &[60_000]), &[]));
            for (x, y) in [(2268, 1470), (1512, 980)] {
                let (x, y) = if w > h { (x, y) } else { (y, x) };
                assert!(list.contains(&mode(x, y, &[60_000])));
            }
        }
    }

    #[test]
    fn game_sizes_leave_all_nine_custom_history_slots_for_resizes_and_both_screens() {
        let screens = [(1972, 1248), (2448, 1848)];
        let mut history = Vec::new();
        let mut expected = screens.to_vec();
        for (w, h) in screens
            .into_iter()
            .chain((0..7).map(|i| (3024 - i * 32, 1964 - i * 24)))
        {
            history = advertised_screens(Some(&screens), mode(w, h, &[60_000]), &history);
            let reported = with_game_sizes(history.clone());
            expected.push((w, h));
            for size in &expected {
                assert!(reported.iter().any(|m| (m.width, m.height) == *size));
            }
        }
        assert_eq!(history.len(), MODE_LIST_CAP);
        assert!(with_game_sizes(history).len() > MODE_LIST_CAP);
    }

    #[test]
    fn a_4k_stream_offers_1440p_without_prior_mode_history() {
        for rate in [60_000, 119_880, 120_000, 240_000] {
            let list = advertised_modes(mode(3840, 2160, &[rate]), &[]);
            assert_eq!(
                list,
                [(3840, 2160), (2560, 1440), (1920, 1080), (1280, 720)].map(|(w, h)| mode(
                    w,
                    h,
                    &[rate]
                ))
            );
        }
    }

    #[test]
    fn a_20by9_resolution_is_offered_at_the_streams_rate() {
        // A 2400x1080 client at 120 fps: the host creates the display at the
        // stream's rate even when its fixed refresh is slower, so the table
        // offers the client's own mode at 120 and Windows can list it (#197).
        let list = advertised_modes(mode(2400, 1080, &[120_000]), &[]);
        assert_eq!(list[0], mode(2400, 1080, &[120_000]));
        // Without the stream's rate (a 60 Hz display), nothing is offered above it.
        let quiet = advertised_modes(mode(2400, 1080, &[60_000]), &[]);
        assert!(
            flatten(&quiet).all(|m| m.refresh_mhz <= 60_000),
            "{quiet:?}"
        );
    }

    #[test]
    fn a_rate_above_the_request_is_not_advertised_from_history() {
        // Issue #119: an earlier stream left the display at 1000 Hz; a 288 Hz request must
        // not offer it again, at any resolution.
        let history = [
            mode(2560, 1440, &[1_000_000, 144_000]),
            mode(3440, 1440, &[1_000_000]),
        ];
        let list = advertised_modes(mode(2560, 1440, &[288_000]), &history);
        assert!(flatten(&list).all(|m| m.refresh_mhz == 288_000), "{list:?}");
        assert!(list.contains(&mode(3440, 1440, &[288_000])));
    }

    #[test]
    fn a_requested_fallback_resolution_is_not_listed_twice() {
        let list = advertised_modes(mode(1920, 1080, &[480_000]), &[]);
        assert_eq!(list[0], mode(1920, 1080, &[480_000]));
        assert_eq!(list.iter().filter(|m| m.width == 1920).count(), 1);
    }

    #[test]
    fn a_monitor_says_faster_rates_from_the_start_that_no_game_finds() {
        let listed = with_game_sizes(advertised_modes(mode(2560, 1440, &[120_000]), &[]));
        let described = described_modes(listed.clone());
        // A 60 fps stream that comes back at 120 fps takes its display from 120 to 240 Hz.
        assert_eq!(described[0].refresh_mhz[..2], [120_000, 144_000]);
        assert!(described[0].refresh_mhz.contains(&240_000));
        // The preferred mode stays first, and nothing slower or nearly the same joins it.
        assert!(
            described[0].refresh_mhz[1..]
                .iter()
                .all(|&rate| rate > 121_000)
        );
        assert_eq!(described[1..], listed[1..]);
        let fractional = described_modes(Vec::from([mode(1280, 720, &[119_880])]));
        assert!(!fractional[0].refresh_mhz.contains(&120_000));
        let fastest = Vec::from([mode(1280, 720, &[1_000_000, 480_000, 240_000])]);
        assert_eq!(described_modes(fastest.clone()), fastest);
        assert!(described_modes(Vec::new()).is_empty());
    }

    #[test]
    fn a_rate_windows_may_refuse_still_leaves_every_size_settable() {
        // Issue #40: Windows 11 23H2 refused 4K at 1000 Hz, and with no other 4K rate the
        // display fell back to 1440p.
        let rates = [1_000_000, 480_000, 240_000];
        let list = with_game_sizes(advertised_modes(mode(3840, 2160, &[1_000_000]), &[]));
        assert!(list.iter().all(|m| m.refresh_mhz == rates), "{list:?}");
        // Up to 480 Hz no PC is known to refuse the rate, and no game gets a slower one.
        for asked in [480_000, 240_000, 120_000] {
            let list = advertised_modes(mode(7680, 4320, &[asked]), &[]);
            assert!(list.iter().all(|m| m.refresh_mhz == [asked]), "{list:?}");
        }
    }

    #[test]
    fn both_screens_of_a_foldable_lead_at_the_same_rates() {
        let (cover, inner) = ((1972, 1248), (2448, 1848));
        for (first, other) in [(cover, inner), (inner, cover)] {
            let asked = mode(first.0, first.1, &[480_000]);
            let list = advertised_screens(Some(&[cover, inner]), asked.clone(), &[]);
            let rates = [480_000];
            assert_eq!(list[0], mode(first.0, first.1, &rates));
            assert_eq!(list[1], mode(other.0, other.1, &rates));
            // Apart from the other screen it is the list a plain request gets.
            let mut without = list;
            without.remove(1);
            assert_eq!(without, advertised_modes(asked, &[]));
        }
    }

    #[test]
    fn the_other_screen_can_be_a_standard_size() {
        // 1080p is a fallback too: listed once, and no faster than the stream asked for.
        let list = advertised_screens(
            Some(&[(2448, 1848), (1920, 1080)]),
            mode(2448, 1848, &[60_000]),
            &[],
        );
        assert_eq!(list[1], mode(1920, 1080, &[60_000]));
        assert_eq!(list.iter().filter(|m| m.width == 1920).count(), 1);
    }

    #[test]
    fn a_rate_change_keeps_both_screens_and_brings_no_faster_rate_back() {
        let screens = [(1972, 1248), (2448, 1848)];
        let first = advertised_screens(Some(&screens), mode(1972, 1248, &[480_000]), &[]);
        let slower = advertised_screens(Some(&screens), mode(1972, 1248, &[119_880]), &first);
        for (at, size) in [(0, (1972, 1248)), (1, (2448, 1848))] {
            assert_eq!((slower[at].width, slower[at].height), size);
            assert_eq!(slower[at].refresh_mhz, [119_880]);
        }
        assert!(flatten(&slower).all(|m| m.refresh_mhz == 119_880));
        // Leading with the other screen keeps the first one listed.
        let turned = advertised_screens(Some(&screens), mode(2448, 1848, &[119_880]), &slower);
        assert_eq!((turned[0].width, turned[1].width), (2448, 1972));
        assert!(turned[1].refresh_mhz.contains(&119_880));
        // A size that is neither screen leads alone, and both stay listed behind it.
        let own = advertised_screens(Some(&screens), mode(3440, 1440, &[119_880]), &turned);
        assert_eq!(own[0].width, 3440);
        assert!(
            screens
                .iter()
                .all(|s| own.iter().any(|m| (m.width, m.height) == *s))
        );
    }

    #[test]
    fn the_history_stops_at_the_cap() {
        let history: Vec<_> = (0..MODE_LIST_CAP as u32)
            .map(|i| mode(1640 + i, 1480, &[60_000]))
            .collect();
        let full = advertised_modes(mode(3840, 2160, &[60_000]), &history);
        assert_eq!(full.len(), MODE_LIST_CAP);
        assert_eq!(full[0], mode(3840, 2160, &[60_000]));
        assert!(!full.contains(&history[MODE_LIST_CAP - 1]));
    }

    #[test]
    fn refresh_rates_become_reduced_fractions() {
        assert_eq!(refresh_rational(60_000), (60, 1));
        assert_eq!(refresh_rational(480_000), (480, 1));
        assert_eq!(refresh_rational(59_940), (2997, 50));
        assert_eq!(refresh_rational(119_880), (2997, 25));
        assert_eq!(refresh_rational(0), (0, 1));
    }

    #[test]
    fn signal_info_matches_the_ddi_formula() {
        let m = signal_info(1920, 1080, 60_000, 0);
        assert_eq!(m.pixel_rate, 60 * 1920 * 1080);
        assert_eq!(m.h_sync, (60 * 1080, 1));
        assert_eq!(m.v_sync, (60, 1));
        assert_eq!(m.video_standard, 255);
        assert_eq!(
            signal_info(1920, 1080, 60_000, 1).video_standard,
            255 | (1 << 16)
        );
        let ntsc = signal_info(3840, 2160, 59_940, 1);
        assert_eq!(ntsc.v_sync, (2997, 50));
        assert_eq!(ntsc.h_sync, (2997 * 2160, 50));
        assert_eq!(ntsc.pixel_rate, 3840 * 2160 * 59_940 / 1000);
        let fast = signal_info(7680, 4320, 480_000, 1);
        assert_eq!(fast.pixel_rate, 7680 * 4320 * 480);
        assert!(fast.pixel_rate > u64::from(u32::MAX));
        // Saturates instead of overflowing inside an extern "C" mode DDI.
        assert_eq!(signal_info(1, u32::MAX, 1_000_000, 0).h_sync.0, u32::MAX);
    }

    #[test]
    fn valid_mode_takes_the_edges_and_rejects_the_rest() {
        assert!(valid_mode(1, 1, 1_000));
        assert!(valid_mode(16384, 16384, 1_000_000));
        assert!(valid_mode(1920, 1080, 480_000));
        for (w, h, r) in [
            (0, 1080, 60_000),
            (1920, 0, 60_000),
            (16385, 1080, 60_000),
            (1920, 1080, 999),
            (1920, 1080, 1_000_001),
        ] {
            assert!(!valid_mode(w, h, r), "{w}x{h}@{r}");
        }
    }

    #[test]
    fn ids_honour_the_preference_without_displacing_anyone() {
        // Free preferred id wins.
        assert_eq!(choose_id(&[(1, true), (2, false)], 7, false), Ok(7));
        // Held by the caller: next free, never the holder's id.
        assert_eq!(choose_id(&[(1, true), (2, true)], 2, true), Ok(3));
        // Held by another process: auto without `exact`, busy with it.
        assert_eq!(choose_id(&[(1, true), (2, false)], 2, false), Ok(3));
        assert_eq!(
            choose_id(&[(1, true), (2, false)], 2, true),
            Err(IdError::Busy)
        );
        // 0 and out-of-range preferences take the lowest free id, refilling gaps.
        assert_eq!(choose_id(&[(1, true), (3, true)], 0, true), Ok(2));
        assert_eq!(choose_id(&[], 16, false), Ok(1));
        let all: Vec<(u32, bool)> = (1..=15).map(|i| (i, true)).collect();
        assert_eq!(choose_id(&all, 0, false), Err(IdError::Full));
    }

    #[test]
    fn preferred_ids_stay_in_the_connector_range() {
        for stable in [0, 1, 14, 15, 0x6000_0000_0000_0000, u64::MAX] {
            let id = preferred_id(stable);
            assert!((1..=MAX_MONITOR_ID).contains(&id), "{stable:#x} -> {id}");
        }
        assert_eq!(preferred_id(15), 1);
    }

    #[test]
    fn container_guids_are_unique_and_ours() {
        let all: Vec<_> = (1u32..=16).map(container_guid).collect();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a, b);
            }
        }
        assert_eq!(
            container_guid(1),
            (
                0xd803_1c8a,
                0xba11,
                0x4ec5,
                [0x81, 0x04, 0x9b, 0x39, 0x0f, 0xa0, 0x00, 0x01]
            )
        );
    }
}
