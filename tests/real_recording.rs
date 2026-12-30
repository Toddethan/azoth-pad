//! Depth reports from a real Azoth 96 HE, with W, A, S and D pressed in turn.
//! Each line: usage page:usage, report length, bytes without trailing zeros.

use azoth_pad::binding::wasd;
use azoth_pad::report::{key_depth, Frame};

#[test]
fn reads_the_real_keyboard() {
    let mut keys = wasd(false).into_iter();
    for part in include_str!("azoth-96-he.txt").split("# ").skip(1) {
        let key = keys.next().unwrap();
        let mut lines = part.lines();
        assert_eq!(lines.next(), Some(key.name.as_str()));
        let depths: Vec<f32> = lines.filter_map(|line| {
            let mut words = line.split(' ');
            let (page, usage) = words.next().unwrap().split_once(':').unwrap();
            let len = words.next().unwrap().parse().unwrap();
            let mut data: Vec<u8> = words.map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
            data.resize(len, 0);
            let hex = |s| u16::from_str_radix(s, 16).unwrap();
            key_depth(&Frame { usage_page: hex(page), usage: hex(usage), data })
        }).map(|(id, depth)| {
            assert_eq!(id, key.key);
            depth
        }).collect();
        assert!(depths.len() > 200 && depths[0] < 0.05 && depths.last() == Some(&0.0));
        assert!(depths.contains(&1.0));
        assert!(depths.iter().filter(|d| (0.1..0.9).contains(*d)).count() > 20);
    }
    assert!(keys.next().is_none());
}
