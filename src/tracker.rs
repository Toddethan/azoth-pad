//! Combines streamed depths with plain key presses.
//!
//! The Azoth 96 HE streams the depth of one key per report, about every 10 ms,
//! and sends a zero when that key's stream ends. A key can still be down after
//! that, because the keyboard moved on to another one.

use std::time::{Duration, Instant};

/// Reports repeat every 10 ms, so a longer silence means the stream ended.
const FRESH: Duration = Duration::from_millis(50);
const NO_STREAM: Duration = Duration::from_millis(300);
/// Seconds for a key of unknown depth to count as fully pressed.
const UNKNOWN_RAMP: f32 = 0.25;

#[derive(Clone, Copy, Default)]
struct Key {
    depth: f32,
    seen: Option<Instant>,
    unknown_since: Option<Instant>,
}

pub struct Tracker {
    keys: Vec<Key>,
    last_report: Option<Instant>,
    down_since: Option<Instant>,
}

impl Tracker {
    pub fn new(keys: usize) -> Self {
        Self { keys: vec![Key::default(); keys], last_report: None, down_since: None }
    }

    pub fn report(&mut self, key: usize, depth: f32, now: Instant) {
        self.last_report = Some(now);
        let k = &mut self.keys[key];
        if depth > 0.0 {
            *k = Key { depth, seen: Some(now), unknown_since: None };
        } else {
            k.seen = None; // end of stream; keep the depth in case it is held
        }
    }

    /// Current depths, given which keys are down.
    pub fn depths(&mut self, down: &[bool], now: Instant) -> Vec<f32> {
        if !down.contains(&true) {
            self.down_since = None;
        } else if self.down_since.is_none() {
            self.down_since = Some(now);
        }
        self.keys.iter_mut().zip(down).map(|(k, &down)| {
            let fresh = k.seen.is_some_and(|t| now.duration_since(t) < FRESH);
            match (fresh, down) {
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
        }).collect()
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
        let mut t = Tracker::new(3);
        // Light press, too shallow for Windows to see it.
        t.report(0, 0.1, at(0));
        assert_eq!(t.depths(&[false; 3], at(1)), [0.1, 0.0, 0.0]);
        // First key held at 60%, then the second takes over.
        t.report(0, 0.6, at(10));
        t.report(0, 0.0, at(20));
        t.report(1, 0.3, at(20));
        assert_eq!(t.depths(&[true, true, false], at(21)), [0.6, 0.3, 0.0]);
        // Released while the other is still the one being reported.
        assert_eq!(t.depths(&[false, true, false], at(22)), [0.0, 0.3, 0.0]);
        // A key that is down but never reported glides to fully pressed.
        assert_eq!(t.depths(&[false, true, true], at(100))[2], 0.0);
        assert_eq!(t.depths(&[false, true, true], at(225))[2], 0.5);
        assert_eq!(t.depths(&[false, true, true], at(900))[2], 1.0);
        t.report(1, 0.0, at(910));
        assert_eq!(t.depths(&[false; 3], at(911)), [0.0; 3]);
    }

    #[test]
    fn notices_a_missing_stream() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut t = Tracker::new(1);
        t.depths(&[true], at(0));
        assert!(!t.silent(at(100)));
        assert!(t.silent(at(400)));
        t.depths(&[false], at(500));
        assert!(!t.silent(at(900)));
    }
}
