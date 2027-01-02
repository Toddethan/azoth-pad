//! Decides which key to ask the keyboard about.
//!
//! Only one key's depth is reported at a time. With one key down, "last
//! pressed" follows it, light touches included. With several, this asks for
//! each of them in turn. Gear Link repeats its request every 30 seconds.

use crate::report::request;
use std::time::{Duration, Instant};

const RENEW: Duration = Duration::from_secs(10);
/// Unanswered requests in a row after which a key counts as released.
const MAX_MISSES: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    AnyKey,
    Key(usize),
}

pub struct Stream {
    /// The keyboard's numbers for the bound keys.
    ids: Vec<u16>,
    /// Keys being asked about in turn.
    active: Vec<bool>,
    misses: Vec<u8>,
    target: Option<Target>,
    asked: Instant,
    answered: bool,
    /// The key "last pressed" is reporting, which may be too lightly touched
    /// for Windows to know about.
    light: Option<(usize, Instant)>,
    /// How long to wait for a key's report before asking about the next one.
    patience: Duration,
}

impl Stream {
    pub fn new(ids: Vec<u16>, now: Instant, patience: Duration) -> Self {
        let n = ids.len();
        Self { ids, active: vec![false; n], misses: vec![0; n], target: None, asked: now, answered: false, light: None, patience }
    }

    /// Keys known to be touched, even if Windows was told they are up. Rapid
    /// Trigger says "up" as soon as a key rises a little.
    pub fn active(&self) -> &[bool] {
        &self.active
    }

    pub fn report(&mut self, key: usize, depth: f32, now: Instant) {
        if self.target == Some(Target::AnyKey) {
            self.light = (depth > 0.0).then_some((key, now));
        }
        if self.target == Some(Target::Key(key)) {
            self.answered = true;
            self.misses[key] = 0;
            // The last report of a stream is zero. For the key being asked
            // about, that means it was let go.
            if depth <= 0.0 {
                self.active[key] = false;
            }
        }
    }

    /// The command to send now, if any.
    pub fn next(&mut self, down: &[bool], now: Instant) -> Option<Vec<u8>> {
        let waited = now.duration_since(self.asked);
        if let Some(Target::Key(k)) = self.target {
            if !self.answered && waited < self.patience {
                return None;
            }
            if !self.answered {
                self.misses[k] = self.misses[k].saturating_add(1);
                if self.misses[k] >= MAX_MISSES && !down[k] {
                    self.active[k] = false;
                }
            }
        }
        let light = self.light.filter(|l| now.duration_since(l.1) < self.patience).map(|l| l.0);
        let touched: Vec<bool> = (0..down.len()).map(|i| down[i] || light == Some(i)).collect();
        for (i, touched) in touched.iter().enumerate() {
            if *touched && !self.active[i] {
                (self.active[i], self.misses[i]) = (true, 0);
            }
        }
        let n = self.active.len();
        let target = if self.active.iter().filter(|a| **a).count() >= 2 {
            let from = if let Some(Target::Key(k)) = self.target { k + 1 } else { 0 };
            Target::Key((from..from + n).map(|k| k % n).find(|&k| self.active[k])?)
        } else {
            self.active = touched;
            if self.target == Some(Target::AnyKey) && waited < RENEW {
                return None;
            }
            Target::AnyKey
        };
        (self.target, self.asked, self.answered) = (Some(target), now, false);
        Some(request(match target {
            Target::AnyKey => 0,
            Target::Key(k) => self.ids[k],
        }))
    }
}
