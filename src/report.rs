//! The keyboard's key-depth reports: `03 7E <key, 16-bit> <depth, 16-bit>`. Over
//! the wireless receiver the first byte is 04.

/// One input report from a vendor-specific HID collection.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub usage_page: u16,
    pub usage: u16,
    pub data: Vec<u8>,
}

/// Depth, in 0.01 mm, that a resting or just released key can report.
const TOP: f32 = 36.0;
/// Full travel.
const BOTTOM: f32 = 350.0;

/// The keyboard's number for a key and how far it is pressed, from 0 to 1.
pub fn key_depth(f: &Frame) -> Option<(u16, f32)> {
    if f.usage_page != 0xFFC0 || f.data.len() < 6 || f.data[1] != 0x7E {
        return None;
    }
    let word = |i: usize| u16::from_le_bytes([f.data[i], f.data[i + 1]]);
    Some((word(2), ((word(4) as f32 - TOP) / (BOTTOM - TOP)).clamp(0.0, 1.0)))
}

/// How far down a key is, in millimetres. The inverse of `key_depth`.
pub fn millimetres(depth: f32) -> f32 {
    if depth <= 0.0 { 0.0 } else { (TOP + depth * (BOTTOM - TOP)) / 100.0 }
}

/// The report ID of the first output report in a HID report descriptor: 0 on
/// the cable, where there are none, and the keyboard's slot on the receiver.
pub fn output_report_id(descriptor: &[u8]) -> u8 {
    let (mut i, mut id) = (0, 0);
    while i < descriptor.len() {
        let item = descriptor[i];
        let size = [0, 1, 2, 4][(item & 3) as usize];
        match item & 0xFC {
            0x84 => id = descriptor.get(i + 1).copied().unwrap_or(0),
            0x90 => return id,
            _ => {}
        }
        i += 1 + size;
    }
    0
}

/// `51 61 00 00 <key>` starts depth reports for a while. Key 0 means "whichever
/// key was pressed last". Starts with the report ID, which is filled in later.
pub fn request(key: u16) -> Vec<u8> {
    let [low, high] = key.to_le_bytes();
    vec![0x00, 0x51, 0x61, 0x00, 0x00, low, high]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_reports_from_cable_and_receiver() {
        for id in [3, 4] {
            let f = Frame { usage_page: 0xFFC0, usage: 1, data: vec![id, 0x7E, 0x12, 0, 0x5E, 1] };
            assert_eq!(key_depth(&f), Some((0x12, 1.0)));
        }
        assert_eq!((millimetres(0.0), millimetres(1.0)), (0.0, 3.5));
    }

    #[test]
    fn finds_the_output_report_id() {
        let receiver = [0x06, 0x00, 0xFF, 0x09, 0x01, 0xA1, 0x01, 0x85, 0x02, 0x75, 0x08, 0x95, 0x14,
            0x09, 0x02, 0x81, 0x02, 0x09, 0x03, 0x91, 0x02, 0xC0];
        assert_eq!(output_report_id(&receiver), 2);
        let cable = [0x06, 0x00, 0xFF, 0x09, 0x01, 0xA1, 0x01, 0x95, 0x40, 0x81, 0x02, 0x91, 0x02, 0xC0];
        assert_eq!(output_report_id(&cable), 0);
        assert_eq!(output_report_id(&[0x85]), 0);
    }
}
