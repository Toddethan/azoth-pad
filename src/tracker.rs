//! Combines streamed depths with plain key presses.
//!
//! The Azoth 96 HE streams the depth of one key per report, about every 10 ms
//! while it is touched, and sends a zero when that key's stream ends. With two
//! keys held, one can stop being reported although it is still down. The normal
//! key presses tell us which keys those are.

use crate::decode::Frame;
use std::time::{Duration, Instant};

/// Reports repeat every 10 ms, so a longer silence means the stream ended.
const FRESH: Duration = Duration::from_millis(50);
const NO_STREAM: Duration = Duration::from_millis(300);
/// Seconds for a key of unknown depth to count as fully pressed.
const UNKNOWN_RAMP: f32 = 0.25;

/// The keyboard also sends `03 71 00 <bits>` whenever a key goes down or up.
/// Returns W, A, S, D from such a report. Bit numbers come from a recording.
pub fn held_keys(f: &Frame) -> Option<[bool; 4]> {
    let ours = f.usage_page == 0xFFC0 && f.data.len() == 21 && f.data[..2] == [0x03, 0x71];
    ours.then(|| [12, 4, 13, 22].map(|bit: usize| f.data[3 + bit / 8] >> (bit % 8) & 1 == 1))
}

#[derive(Clone, Copy, Default)]
struct Key {
    depth: f32,
    seen: Option<Instant>,
    unknown_since: Option<Instant>,
}

#[derive(Clone, Copy, Default)]
pub struct Tracker {
    keys: [Key; 4],
    last_report: Option<Instant>,
    down_since: Option<Instant>,
    held: [bool; 4],
}

impl Tracker {
    pub fn report(&mut self, key: usize, depth: f32, now: Instant) {
        self.last_report = Some(now);
        let k = &mut self.keys[key];
        if depth > 0.0 {
            *k = Key { depth, seen: Some(now), unknown_since: None };
        } else {
            k.seen = None; // end of stream; keep the depth in case it is held
        }
    }

    /// The keyboard's own word on which keys are held.
    pub fn held(&mut self, keys: [bool; 4]) {
        self.held = keys;
    }

    /// Keys that are down according to Windows or the keyboard's own list.
    pub fn down(&self, mut windows: [bool; 4], now: Instant) -> [bool; 4] {
        // Only trust the keyboard's list while it is talking, so a key cannot
        // stick if the stream is switched off in the middle of a press.
        if self.last_report.is_some_and(|t| now.duration_since(t) < NO_STREAM) {
            for (d, h) in windows.iter_mut().zip(self.held) {
                *d |= h;
            }
        }
        windows
    }

    /// Current depths, given which keys are down.
    pub fn depths(&mut self, down: [bool; 4], now: Instant) -> [f32; 4] {
        if !down.contains(&true) {
            self.down_since = None;
        } else if self.down_since.is_none() {
            self.down_since = Some(now);
        }
        std::array::from_fn(|i| {
            let k = &mut self.keys[i];
            let fresh = k.seen.is_some_and(|t| now.duration_since(t) < FRESH);
            match (fresh, down[i]) {
                (true, _) => k.depth,
                (false, true) if k.depth > 0.0 => k.depth,
                (false, true) => {
                    // Pressed, but its depth hasn't arrived: glide, don't jump.
                    let since = *k.unknown_since.get_or_insert(now);
                    (now.duration_since(since).as_secs_f32() / UNKNOWN_RAMP).min(1.0)
                }
                (false, false) => {
                    *k = Key::default();
                    0.0
                }
            }
        })
    }

    /// Keys are being pressed but the keyboard reports no depth at all.
    pub fn silent(&self, now: Instant) -> bool {
        let long = |t: Option<Instant>| t.is_none_or(|t| now.duration_since(t) > NO_STREAM);
        self.down_since.is_some() && long(self.down_since) && long(self.last_report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_key_survives_another_key_taking_over_the_stream() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut t = Tracker::default();
        // Light press, too shallow for Windows to see it.
        t.report(0, 0.1, at(0));
        assert_eq!(t.depths([false; 4], at(1)), [0.1, 0.0, 0.0, 0.0]);
        // W held at 60%, then D takes over with W still down.
        t.report(0, 0.6, at(10));
        t.report(0, 0.0, at(20));
        t.report(3, 0.3, at(20));
        assert_eq!(t.depths([true, false, false, true], at(21)), [0.6, 0.0, 0.0, 0.3]);
        // Same if W's reports just stop.
        t.report(3, 0.9, at(500));
        assert_eq!(t.depths([true, false, false, true], at(501)), [0.6, 0.0, 0.0, 0.9]);
        // W released while D is still the one being reported.
        assert_eq!(t.depths([false, false, false, true], at(502)), [0.0, 0.0, 0.0, 0.9]);
        // A key that is down but never reported glides to fully pressed.
        assert_eq!(t.depths([false, true, false, true], at(503))[1], 0.0);
        assert_eq!(t.depths([false, true, false, true], at(628))[1], 0.5);
        assert_eq!(t.depths([false, true, false, true], at(900))[1], 1.0);
        // Everything released.
        t.report(3, 0.0, at(910));
        assert_eq!(t.depths([false; 4], at(911)), [0.0; 4]);
    }

    #[test]
    fn the_keyboards_own_list_is_enough_but_cannot_stick() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut t = Tracker::default();
        t.report(0, 1.0, at(0));
        t.report(0, 0.0, at(10));
        t.held([true, false, false, true]);
        t.report(3, 0.5, at(100));
        let down = t.down([false; 4], at(101));
        assert_eq!(t.depths(down, at(101)), [1.0, 0.0, 0.0, 0.5]);
        let down = t.down([false; 4], at(900));
        assert_eq!(t.depths(down, at(900)), [0.0; 4]);
    }

    #[test]
    fn notices_a_missing_stream() {
        let t0 = Instant::now();
        let mut t = Tracker::default();
        t.depths([true, false, false, false], t0);
        assert!(!t.silent(t0 + Duration::from_millis(100)));
        assert!(t.silent(t0 + Duration::from_millis(400)));
        t.depths([false; 4], t0 + Duration::from_millis(500));
        assert!(!t.silent(t0 + Duration::from_millis(900)));
    }
}
