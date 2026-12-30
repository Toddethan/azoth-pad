//! The keyboard's key-depth reports: `03 7E <key, 16-bit> <depth, 16-bit>`.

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
    if f.usage_page != 0xFFC0 || f.data.len() < 6 || f.data[..2] != [0x03, 0x7E] {
        return None;
    }
    let word = |i: usize| u16::from_le_bytes([f.data[i], f.data[i + 1]]);
    Some((word(2), ((word(4) as f32 - TOP) / (BOTTOM - TOP)).clamp(0.0, 1.0)))
}

/// `51 61 00 00 <key>` starts depth reports for a while. Key 0 means "whichever
/// key was pressed last". Starts with the report ID, which is 0.
pub fn request(key: u16) -> Vec<u8> {
    let [low, high] = key.to_le_bytes();
    vec![0x00, 0x51, 0x61, 0x00, 0x00, low, high]
}
