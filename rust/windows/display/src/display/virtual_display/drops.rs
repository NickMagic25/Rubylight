//! How often Windows switched a leased virtual display off, and how long to leave it off then.
use super::Monitor;
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// How long one stream wants the display left off. It goes with the stream.
#[derive(Clone, Default)]
pub(in crate::display) struct Wait(Arc<AtomicU64>);

/// The streams on the display decide how long it stays off ([`Self::tell`]); each of them sees a
/// recovery by [`Self::count`].
#[derive(Default)]
pub(in crate::display) struct Drops {
    pub(in crate::display) count: u64,
    /// A monitor that was not connected at an earlier drop is: somebody plugged it in.
    pub(in crate::display) arrived: bool,
    /// A stream resumes and needs the display now, whatever [`Self::wait`] says.
    pub(in crate::display) at_once: bool,
    /// What each stream asked for, in milliseconds.
    waits: Vec<Weak<AtomicU64>>,
    off_since: Option<Instant>,
    /// The monitors that were connected at a drop so far.
    known: Option<BTreeSet<String>>,
}

impl Drops {
    pub(in crate::display) fn tell(&mut self, own: &Wait, wait: Duration) {
        own.0.store(wait.as_millis() as u64, Ordering::Relaxed);
        self.waits.retain(|other| other.strong_count() != 0);
        if !self.waits.iter().any(|w| w.as_ptr() == Arc::as_ptr(&own.0)) {
            self.waits.push(Arc::downgrade(&own.0));
        }
    }
    /// The longest wait a stream on the display asks for.
    pub(super) fn wait(&self) -> Duration {
        if self.at_once {
            return Duration::ZERO;
        }
        let told = self.waits.iter().filter_map(Weak::upgrade);
        let longest = told.map(|wait| wait.load(Ordering::Relaxed)).max();
        Duration::from_millis(longest.unwrap_or(0))
    }
    /// The display is off while `monitors` are connected. Whether to switch it on now.
    pub(super) fn due(&mut self, now: Instant, monitors: Option<&[Monitor]>) -> bool {
        let since = match self.off_since {
            Some(since) => since,
            None => {
                self.arrived = false;
                *self.off_since.insert(now)
            }
        };
        if let Some(monitors) = monitors {
            let physical = monitors.iter().filter(|m| m.is_known_physical());
            let connected: Vec<_> = physical.map(|m| m.device_id.clone()).collect();
            match &mut self.known {
                Some(known) => {
                    for id in connected {
                        self.arrived |= known.insert(id);
                    }
                }
                None => self.known = Some(connected.into_iter().collect()),
            }
        }
        self.arrived || now.saturating_duration_since(since) >= self.wait()
    }
    pub(super) fn switched_on(&mut self) {
        self.count = self.count.wrapping_add(1);
        self.off_since = None;
    }
    pub(super) fn present(&mut self) {
        self.off_since = None;
    }
    pub(in crate::display) fn off(&self) -> bool {
        self.off_since.is_some()
    }
}

/// The displays that are on, as (physical, virtual or not told).
pub(super) fn shown_kinds(monitors: &[Monitor]) -> (usize, usize) {
    let on = monitors.iter().filter(|m| !m.display_name.is_empty());
    let (physical, other): (Vec<_>, Vec<_>) = on.partition(|m| m.is_known_physical());
    (physical.len(), other.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A physical monitor, on.
    fn physical(id: &str) -> Monitor {
        let mut monitor = crate::display::monitor(id, 4, false);
        monitor.monitor_device_path =
            format!(r"\\?\DISPLAY#{id}#5&1234&0&UID1#{{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}}");
        monitor
    }

    #[test]
    fn a_dropped_display_waits_as_told_unless_a_monitor_was_plugged_in() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let desk = [physical("desk")];
        let mut drops = Drops::default();
        // As ever: at once.
        assert!(drops.due(at(0), Some(&desk)));
        assert!(drops.off());
        drops.switched_on();
        assert!(!drops.off());
        assert_eq!(drops.count, 1);

        let stream = Wait::default();
        drops.tell(&stream, Duration::from_secs(3));
        assert!(!drops.due(at(10), Some(&desk)));
        assert!(!drops.due(at(12), None));
        assert!(drops.due(at(13), Some(&desk)));
        assert!(!drops.arrived);
        drops.switched_on();

        // Someone else switched it on: the next drop starts anew.
        assert!(!drops.due(at(20), Some(&desk)));
        drops.present();
        assert!(!drops.due(at(30), Some(&desk)));
        drops.present();

        // A monitor that was never there needs the display at once, one that returns does not.
        let both = [physical("desk"), physical("tv")];
        assert!(drops.due(at(40), Some(&both)));
        assert!(drops.arrived);
        drops.switched_on();
        assert!(!drops.due(at(50), Some(&desk)));
        assert!(!drops.due(at(51), Some(&both)));
        assert!(!drops.arrived);
    }

    #[test]
    fn a_stream_that_ends_takes_its_wait_with_it() {
        let start = Instant::now();
        let mut drops = Drops::default();
        let (one, other) = (Wait::default(), Wait::default());
        drops.tell(&one, Duration::from_secs(5));
        drops.tell(&other, Duration::from_secs(2));
        drops.tell(&other, Duration::from_secs(3));
        assert_eq!(drops.wait(), Duration::from_secs(5));
        assert!(!drops.due(start, None));
        // A resume does not wait.
        drops.at_once = true;
        assert!(drops.due(start, None));
        drops.at_once = false;
        drop(one);
        assert_eq!(drops.wait(), Duration::from_secs(3));
        drop(other);
        assert_eq!(drops.wait(), Duration::ZERO);
        assert!(drops.due(start, None));
    }

    #[test]
    fn the_log_counts_the_displays_that_are_on() {
        let mut off = physical("off");
        off.display_name = String::new();
        let other = crate::display::monitor("other", 4, false);
        assert_eq!(shown_kinds(&[off, physical("on"), other]), (1, 1));
    }
}
