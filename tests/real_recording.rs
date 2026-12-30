//! Key setup on a recording from a real Azoth 96 HE.
//! Each line: usage page:usage, report length, bytes without trailing zeros.

use azoth_pad::decode::{learn, Frame, Kind};
use azoth_pad::tracker::held_keys;

#[test]
fn learns_the_real_keyboard() {
    let mut keys: [Vec<Frame>; 4] = Default::default();
    let mut k = 0;
    for (n, line) in include_str!("azoth-96-he.txt").lines().enumerate() {
        if line.starts_with('#') {
            k = if n == 0 { 0 } else { k + 1 };
            continue;
        }
        let mut parts = line.split(' ');
        let (page, usage) = parts.next().unwrap().split_once(':').unwrap();
        let len = parts.next().unwrap().parse().unwrap();
        let mut data: Vec<u8> = parts.map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
        data.resize(len, 0);
        let hex = |s| u16::from_str_radix(s, 16).unwrap();
        keys[k].push(Frame { usage_page: hex(page), usage: hex(usage), data });
    }
    // The keyboard's own key list names exactly the key being pressed.
    for (k, frames) in keys.iter().enumerate() {
        let lists: Vec<_> = frames.iter().filter_map(held_keys).collect();
        assert_eq!(lists.len(), 2);
        assert_eq!(lists[0], std::array::from_fn(|i| i == k));
        assert_eq!(lists[1], [false; 4]);
    }
    let rules = learn(&keys).unwrap();
    for (rule, id) in rules.iter().zip([0x12, 0x1F, 0x20, 0x21]) {
        assert_eq!(rule.header, [(0, 3), (2, id)]);
        assert_eq!((rule.usage_page, rule.offset, rule.kind, rule.full), (0xFFC0, 4, Kind::U16le, 350));
    }
}
