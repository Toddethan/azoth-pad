//! Turning raw HID reports into key depth, and working out how to do that
//! from recordings of single key presses.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// The four stick keys, in the order used by every `[_; 4]` in this program.
pub const KEYS: [char; 4] = ['W', 'A', 'S', 'D'];

/// One input report. `data` has no report-ID byte when the device uses none.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub usage_page: u16,
    pub usage: u16,
    pub data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    U8,
    U16le,
    U16be,
}

impl Kind {
    fn width(self) -> usize {
        if self == Kind::U8 { 1 } else { 2 }
    }

    fn read(self, d: &[u8], at: usize) -> Option<i32> {
        let a = *d.get(at)? as i32;
        Some(match self {
            Kind::U8 => a,
            Kind::U16le => a | (*d.get(at + 1)? as i32) << 8,
            Kind::U16be => a << 8 | *d.get(at + 1)? as i32,
        })
    }
}

/// Where one key's depth lives: in reports from this HID collection, of this
/// length, whose bytes equal `header`, read `kind` at `offset`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub key: char,
    pub usage_page: u16,
    pub usage: u16,
    pub len: usize,
    /// `[byte offset, expected value]` pairs.
    pub header: Vec<(usize, u8)>,
    pub offset: usize,
    pub kind: Kind,
    /// Value with the key up, and with it fully pressed. May be descending.
    pub rest: i32,
    pub full: i32,
}

impl Rule {
    /// Key depth from 0.0 to 1.0, or `None` if the report is about something else.
    pub fn depth(&self, f: &Frame) -> Option<f32> {
        let ours = f.usage_page == self.usage_page
            && f.usage == self.usage
            && f.data.len() == self.len
            && self.header.iter().all(|&(i, v)| f.data.get(i) == Some(&v));
        if !ours || self.full == self.rest {
            return None;
        }
        let v = self.kind.read(&f.data, self.offset)?;
        Some(((v - self.rest) as f32 / (self.full - self.rest) as f32).clamp(0.0, 1.0))
    }
}

/// Byte positions that may identify what a report contains (opcode, key id, row).
const HEADERS: &[&[usize]] = &[
    &[0], &[], &[0, 1], &[0, 2], &[0, 3], &[0, 4], &[0, 5], &[0, 6], &[0, 7],
    &[0, 1, 2], &[0, 1, 3], &[0, 2, 3], &[0, 1, 2, 3],
];

const MIN_FRAMES: usize = 10;
const MIN_LEVELS: usize = 8;

/// An 8-bit value with this many levels is precise enough for a stick.
const PLENTY: usize = 32;

type GroupId = (u16, u16, usize, Vec<(usize, u8)>);

/// Work out each key's rule. `recordings[i]` holds the reports captured while
/// only `KEYS[i]` was pressed slowly to the bottom and released.
///
/// A key's depth is the field that rises and falls once, smoothly, during its
/// own recording and stays still during the other three.
pub fn learn(recordings: &[Vec<Frame>; 4]) -> Result<Vec<Rule>, String> {
    let mut rules = Vec::new();
    let mut missing = Vec::new();
    for (k, &key) in KEYS.iter().enumerate() {
        match learn_key(recordings, k) {
            Some(r) => rules.push(r),
            None => missing.push(format!("{key} ({} reports)", recordings[k].len())),
        }
    }
    if missing.is_empty() {
        Ok(rules)
    } else {
        Err(format!("no depth-like value found for: {}", missing.join(", ")))
    }
}

fn learn_key(recordings: &[Vec<Frame>; 4], k: usize) -> Option<Rule> {
    let mut best: Option<(f32, Rule)> = None;
    for positions in HEADERS {
        let grouped: Vec<_> = recordings.iter().map(|r| group(r, positions)).collect();
        for (id, frames) in &grouped[k] {
            if frames.len() < MIN_FRAMES {
                continue;
            }
            for offset in 0..id.2 {
                for kind in [Kind::U8, Kind::U16le, Kind::U16be] {
                    if offset + kind.width() > id.2 {
                        continue;
                    }
                    let Some((rest, full, levels)) = press_shape(&series(frames, kind, offset))
                    else {
                        continue;
                    };
                    // Prefer a good 8-bit value: a 16-bit one that contains it only
                    // adds a neighbouring byte, which may be unrelated noise.
                    let score = match kind {
                        Kind::U8 if levels >= PLENTY => 1e6 + levels as f32,
                        Kind::U8 => levels as f32,
                        _ => levels as f32 / 1.5,
                    };
                    if best.as_ref().is_some_and(|(s, _)| score <= *s) {
                        continue;
                    }
                    let limit = (full - rest).abs() / 6;
                    let exclusive = (0..4).filter(|&o| o != k).all(|o| {
                        grouped[o].get(id).is_none_or(|fs| {
                            let v = series(fs, kind, offset);
                            v.iter().max().unwrap() - v.iter().min().unwrap() <= limit
                        })
                    });
                    if exclusive {
                        best = Some((score, Rule {
                            key: KEYS[k],
                            usage_page: id.0,
                            usage: id.1,
                            len: id.2,
                            header: id.3.clone(),
                            offset,
                            kind,
                            rest,
                            full,
                        }));
                    }
                }
            }
        }
    }
    best.map(|(_, r)| r)
}

fn group<'a>(frames: &'a [Frame], positions: &[usize]) -> BTreeMap<GroupId, Vec<&'a Frame>> {
    // Reports of one type: same collection, length and first byte.
    let mut types: BTreeMap<_, usize> = BTreeMap::new();
    let mut groups: BTreeMap<GroupId, Vec<(usize, &Frame)>> = BTreeMap::new();
    for f in frames {
        let source = (f.usage_page, f.usage, f.data.len());
        let seen = types.entry((source, f.data.first())).or_default();
        *seen += 1;
        let header: Option<Vec<_>> =
            positions.iter().map(|&p| f.data.get(p).map(|&v| (p, v))).collect();
        if let Some(h) = header {
            groups.entry((source.0, source.1, source.2, h)).or_default().push((*seen, f));
        }
    }
    // Drop groups that miss a stretch of the recording. There the "header" is
    // part of the depth itself, such as the high byte of a 16-bit value.
    groups.retain(|id, fs| {
        if positions.len() < 2 {
            return true;
        }
        let total = types[&((id.0, id.1, id.2), fs[0].1.data.first())];
        let mut last = 0;
        let mut gap = 0;
        for &(i, _) in fs.iter() {
            gap = gap.max(i - last);
            last = i;
        }
        gap.max(total + 1 - last) * 100 <= total * 15 + 100
    });
    groups.into_iter().map(|(id, fs)| (id, fs.into_iter().map(|(_, f)| f).collect())).collect()
}

fn series(frames: &[&Frame], kind: Kind, offset: usize) -> Vec<i32> {
    frames.iter().filter_map(|f| kind.read(&f.data, offset)).collect()
}

/// If the values look like one press and release, return (rest, full, levels).
fn press_shape(v: &[i32]) -> Option<(i32, i32, usize)> {
    let (min, max) = (*v.iter().min()?, *v.iter().max()?);
    let range = max - min;
    let levels = v.iter().collect::<HashSet<_>>().len();
    if levels < MIN_LEVELS {
        return None;
    }
    let first = median(&v[..3]);
    let rest = median(&v[v.len() - 3..]);
    if (first - rest).abs() * 10 > range * 3 {
        return None; // did not come back: a counter, or the key was still held
    }
    let full = if max - rest >= rest - min { max } else { min };

    // One press travels the range twice. Wrapping low bytes, checksums and
    // noise travel much further. Thin the data so sensor jitter does not add up.
    let n = v.len().min(64);
    let thin: Vec<i32> = (0..n).map(|i| v[i * (v.len() - 1) / (n - 1)]).collect();
    let travel: i32 = thin.windows(2).map(|w| (w[1] - w[0]).abs()).sum();
    let ratio = travel as f32 / (2 * range) as f32;
    (0.7..=1.6).contains(&ratio).then_some((rest, full, levels))
}

fn median(v: &[i32]) -> i32 {
    let mut v = v.to_vec();
    v.sort_unstable();
    v[v.len() / 2]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Depth 0..=1 of a slow press, hold and release, sampled `n` times.
    fn press(n: usize) -> impl Iterator<Item = f32> {
        (0..n).map(move |i| {
            let t = i as f32 / (n - 1) as f32;
            ((t.min(1.0 - t) - 0.08) * 4.0).clamp(0.0, 1.0)
        })
    }

    fn frame(data: Vec<u8>) -> Frame {
        Frame { usage_page: 0xFF00, usage: 1, data }
    }

    fn record(n: usize, f: impl Fn(usize, usize, f32) -> Vec<u8>) -> [Vec<Frame>; 4] {
        std::array::from_fn(|k| {
            press(n).enumerate().map(|(i, d)| frame(f(k, i, d))).collect()
        })
    }

    /// Every learned rule must track its own key and ignore the others.
    fn check(rec: &[Vec<Frame>; 4]) -> Vec<Rule> {
        let rules = learn(rec).unwrap();
        for (k, rule) in rules.iter().enumerate() {
            let own: Vec<f32> = rec[k].iter().filter_map(|f| rule.depth(f)).collect();
            assert!(own.iter().cloned().fold(0.0, f32::max) > 0.97);
            assert!(*own.last().unwrap() < 0.05);
            for o in (0..4).filter(|&o| o != k) {
                assert!(rec[o].iter().filter_map(|f| rule.depth(f)).all(|d| d < 0.2));
            }
        }
        rules
    }

    #[test]
    fn event_reports_with_key_id_and_16_bit_depth() {
        for big in [false, true] {
            let rec = record(400, |k, i, d| {
                let mut v = vec![0u8; 64];
                let raw = ((d * 350.0) as u16 + (i % 3) as u16).min(350);
                v[0] = 0xA0;
                v[3] = [0x1A, 0x04, 0x16, 0x07][k];
                let b = if big { raw.to_be_bytes() } else { raw.to_le_bytes() };
                v[4..6].copy_from_slice(&b);
                v[63] = v[..63].iter().fold(0, |a: u8, b| a.wrapping_add(*b));
                v
            });
            let r = &check(&rec)[0];
            assert_eq!((r.offset, r.kind), (4, if big { Kind::U16be } else { Kind::U16le }));
        }
    }

    #[test]
    fn whole_matrix_reports_with_8_bit_depth_counter_and_jitter() {
        let rec = record(6000, |k, i, d| {
            let mut v: Vec<u8> = (0..64).map(|b| ((i * 7 + b * 5) % 3) as u8).collect();
            v[0] = 0x10;
            v[1] = i as u8; // frame counter
            v[20 + k] = 2 + (d * 200.0) as u8 + (i % 3) as u8;
            v
        });
        for (k, r) in check(&rec).iter().enumerate() {
            assert_eq!((r.offset, r.kind), (20 + k, Kind::U8));
        }
    }

    #[test]
    fn sixteen_bit_matrix_starting_right_after_the_opcode() {
        let rec = record(2000, |k, i, d| {
            let mut v = vec![0u8; 64];
            v[0] = 0x44;
            let raw = ((d * 340.0) as u16 + (i % 3) as u16).to_le_bytes();
            v[2 + 2 * k..4 + 2 * k].copy_from_slice(&raw);
            v
        });
        for (k, r) in check(&rec).iter().enumerate() {
            assert_eq!((r.offset, r.kind), (2 + 2 * k, Kind::U16le));
        }
    }

    #[test]
    fn matrix_split_into_rows_with_falling_values() {
        let rec = record(3000, |k, i, d| {
            let row = i % 6;
            let mut v = vec![0u8; 64];
            v[0] = 0x33;
            v[2] = row as u8;
            for c in 0..16 {
                let hit = (row, c) == ([2, 3, 3, 3][k], [2, 1, 2, 3][k]);
                let raw = 3000 - if hit { (d * 1200.0) as u16 } else { 0 } - row as u16 * 50;
                v[8 + 2 * c..10 + 2 * c].copy_from_slice(&raw.to_le_bytes());
            }
            v
        });
        assert!(check(&rec).iter().all(|r| r.full < r.rest));
    }

    #[test]
    fn press_and_release_flags_are_not_mistaken_for_depth() {
        let rec = record(300, |k, i, d| {
            let mut v = vec![0u8; 21];
            v[0] = 3;
            v[1] = i as u8;
            v[2 + k] = (d > 0.5) as u8;
            v
        });
        assert!(learn(&rec).is_err());
        assert!(learn(&Default::default()).is_err());
    }
}
