//! How far above plain white each display can go. Only AppKit knows, and only in a program with a
//! main loop does it notice a changed display, so the menu bar app tells the host.

use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
};

static TOLD: Mutex<BTreeMap<u32, f32>> = Mutex::new(BTreeMap::new());

/// Takes `1=2.0 5=1.0`: every display's id and the brightest it can ever show, in times white.
pub fn told(displays: &str) {
    *TOLD.lock().unwrap_or_else(PoisonError::into_inner) = parsed(displays);
}

fn parsed(displays: &str) -> BTreeMap<u32, f32> {
    displays
        .split_whitespace()
        .filter_map(|display| {
            let (id, times) = display.split_once('=')?;
            Some((id.parse().ok()?, times.parse().ok()?))
        })
        .collect()
}

/// Whether the display shows anything brighter than white; `None` for one nobody told of.
pub fn shows_hdr(display: u32) -> Option<bool> {
    let told = TOLD.lock().unwrap_or_else(PoisonError::into_inner);
    told.get(&display).map(|times| *times > 1.0)
}

#[test]
fn only_a_display_that_goes_beyond_white_shows_hdr() {
    told("1=2.0 5=1.0 x=3 7=");
    assert_eq!(
        [1, 5, 7, 9].map(shows_hdr),
        [Some(true), Some(false), None, None]
    );
    told("5=16");
    assert_eq!([1, 5].map(shows_hdr), [None, Some(true)]);
}
