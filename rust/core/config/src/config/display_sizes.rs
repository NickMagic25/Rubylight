//! The player's own sizes for the virtual display (`virtual_display_sizes`): `1280x1024`, or
//! `1280x1024@75` with a refresh rate. The console checks the same rules (`display-sizes.ts`).

use super::{invalid, parse_resolution};
use anyhow::{Result, bail, ensure};

/// How many the setting and the display driver take.
const MAX_DISPLAY_SIZES: usize = 8;

/// A size without a rate. The driver brings it down to the display's own refresh: at 60 Hz a
/// 60 fps stream would lose pictures every few seconds (issue #460).
const AS_THE_DISPLAY: &str = "1000";

/// One size at a refresh rate in millihertz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplaySize {
    pub width: u32,
    pub height: u32,
    pub refresh_mhz: u32,
}

/// What a save has to pass.
pub fn parse_display_sizes(entries: &[String]) -> Result<Vec<DisplaySize>> {
    ensure!(
        entries.len() <= MAX_DISPLAY_SIZES,
        "virtual_display_sizes takes up to {MAX_DISPLAY_SIZES} sizes"
    );
    let mut sizes: Vec<DisplaySize> = Vec::new();
    for entry in entries {
        let size = parse(entry)?;
        if sizes.iter().any(|known| same(known, &size)) {
            bail!("virtual_display_sizes lists {entry} twice");
        }
        sizes.push(size);
    }
    Ok(sizes)
}

/// What a stream uses of a list edited by hand.
pub(super) fn readable(entries: &[String]) -> Vec<DisplaySize> {
    let mut sizes: Vec<DisplaySize> = Vec::new();
    for entry in entries {
        match parse(entry) {
            Ok(size) if sizes.len() < MAX_DISPLAY_SIZES => {
                if !sizes.iter().any(|known| same(known, &size)) {
                    sizes.push(size);
                }
            }
            _ => invalid("virtual_display_sizes", entry),
        }
    }
    sizes
}

fn same(a: &DisplaySize, b: &DisplaySize) -> bool {
    (a.width, a.height) == (b.width, b.height)
}

fn parse(entry: &str) -> Result<DisplaySize> {
    let (size, rate) = entry.split_once('@').unwrap_or((entry, AS_THE_DISPLAY));
    let refresh = rate.trim().parse::<f64>().ok();
    match (parse_resolution(size), refresh) {
        (Some((width, height)), Some(refresh))
            if (320..=7680).contains(&width)
                && (200..=4320).contains(&height)
                && width.is_multiple_of(2)
                && height.is_multiple_of(2)
                && (24. ..=1000.).contains(&refresh) =>
        {
            Ok(DisplaySize {
                width,
                height,
                refresh_mhz: (refresh * 1000.).round() as u32,
            })
        }
        _ => bail!(
            "virtual_display_sizes: {entry} is no size. Write 1280x1024 or 1280x1024@75, with even numbers from 320x200 to 7680x4320 and 24 to 1000 Hz"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn save(config: &mut Config, sizes: serde_json::Value) -> Result<()> {
        let saved = serde_json::json!({ "virtual_display_sizes": sizes });
        config.update(saved.as_object().unwrap()).map(|_| ())
    }
    fn read(config: &Config) -> Vec<(u32, u32, u32)> {
        let sizes = config.virtual_display_sizes().into_iter();
        sizes
            .map(|size| (size.width, size.height, size.refresh_mhz))
            .collect()
    }

    #[test]
    fn own_sizes_are_saved_as_typed_and_nonsense_is_refused() {
        let mut config = Config::default();
        assert_eq!(read(&config), []);
        save(
            &mut config,
            serde_json::json!(["1280x1024", "640x480@59.94"]),
        )
        .unwrap();
        let saved = [(1280, 1024, 1_000_000), (640, 480, 59_940)];
        assert_eq!(read(&config), saved);
        for refused in [
            serde_json::json!(["1281x1024"]),
            serde_json::json!(["1280x1023"]),
            serde_json::json!(["1280"]),
            serde_json::json!(["100x100"]),
            serde_json::json!(["8000x1024"]),
            serde_json::json!(["1280x1024@0"]),
            serde_json::json!(["1280x1024@nan"]),
            serde_json::json!(["1280x1024@2000"]),
            serde_json::json!(["1280x1024", "1280x1024@75"]),
            serde_json::json!(
                (0..9)
                    .map(|n| format!("{}x480", 640 + n * 2))
                    .collect::<Vec<_>>()
            ),
        ] {
            assert!(save(&mut config, refused.clone()).is_err(), "{refused}");
            assert_eq!(read(&config), saved);
        }
        save(&mut config, serde_json::json!([])).unwrap();
        assert_eq!(read(&config), []);
    }

    #[test]
    fn a_wrong_line_in_a_hand_edited_list_costs_only_itself() {
        let entries = ["1280x1024", "big", "1280x1024@75", "720x576@50"].map(str::to_owned);
        let sizes = readable(&entries);
        assert_eq!(sizes.len(), 2);
        assert_eq!(sizes[1].refresh_mhz, 50_000);
    }
}
