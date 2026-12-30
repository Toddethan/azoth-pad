//! Asks the keyboard to send key depth.
//!
//! `51 61 00 00 <key, 16-bit>` starts the depth reports for a while; Gear Link
//! repeats it every 30 seconds. Key 0 means "whichever key was pressed last",
//! any other number means that key only. Either way one key is reported at a
//! time, so with several keys down this asks for each of them in turn.

use crate::config::Command;
use crate::decode::{Rule, KEYS};
use std::time::{Duration, Instant};

const RENEW: Duration = Duration::from_secs(10);
/// Reports come every 10 ms. Give up on a key after this long without one.
const PATIENCE: Duration = Duration::from_millis(45);
/// Unanswered requests in a row after which a key counts as released.
const MAX_MISSES: u8 = 3;

fn request(key: u8) -> Command {
    vec![0x00, 0x51, 0x61, 0x00, 0x00, key, 0x00]
}

pub fn any_key() -> Command {
    request(0)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    AnyKey,
    Key(usize),
}

pub struct Stream {
    /// The keyboard's numbers for W, A, S, D.
    ids: Option<[u8; 4]>,
    /// Keys being asked about in turn.
    active: [bool; 4],
    misses: [u8; 4],
    target: Option<Target>,
    asked: Instant,
    answered: bool,
    /// The key "last pressed" is reporting, which may be too lightly touched
    /// for Windows to know about.
    light: Option<(usize, Instant)>,
}

impl Stream {
    pub fn new(rules: &[Rule], now: Instant) -> Self {
        let id = |key: char| {
            let r = rules.iter().find(|r| r.key == key && r.usage_page == 0xFFC0 && r.len == 21)?;
            r.header.iter().find(|h| h.0 == 2).map(|h| h.1)
        };
        let ids = KEYS.map(id);
        let ids = ids.iter().all(Option::is_some).then(|| ids.map(Option::unwrap_or_default));
        Self { ids, active: [false; 4], misses: [0; 4], target: None, asked: now, answered: false, light: None }
    }

    /// Keys known to be touched, even if Windows was told they are up. Rapid
    /// Trigger says "up" as soon as a key rises a little.
    pub fn active(&self) -> [bool; 4] {
        self.active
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
    pub fn next(&mut self, down: [bool; 4], now: Instant) -> Option<Command> {
        let ids = self.ids?;
        let waited = now.duration_since(self.asked);
        if let Some(Target::Key(k)) = self.target {
            if !self.answered && waited < PATIENCE {
                return None;
            }
            if !self.answered {
                self.misses[k] = self.misses[k].saturating_add(1);
                if self.misses[k] >= MAX_MISSES && !down[k] {
                    self.active[k] = false;
                }
            }
        }
        let light = self.light.filter(|l| now.duration_since(l.1) < PATIENCE).map(|l| l.0);
        let touched: [bool; 4] = std::array::from_fn(|i| down[i] || light == Some(i));
        for i in 0..4 {
            if touched[i] && !self.active[i] {
                (self.active[i], self.misses[i]) = (true, 0);
            }
        }
        let count = self.active.iter().filter(|a| **a).count();
        let target = if count >= 2 {
            let from = if let Some(Target::Key(k)) = self.target { k + 1 } else { 0 };
            Target::Key((from..from + 4).map(|k| k % 4).find(|&k| self.active[k])?)
        } else {
            // One key: "last pressed" reports it, light touches included.
            self.active = touched;
            if self.target == Some(Target::AnyKey) && waited < RENEW {
                return None;
            }
            Target::AnyKey
        };
        (self.target, self.asked, self.answered) = (Some(target), now, false);
        Some(match target {
            Target::AnyKey => any_key(),
            Target::Key(k) => request(ids[k]),
        })
    }
}
