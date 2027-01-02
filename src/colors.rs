//! Colours the user can change.

use crate::binding::Action;
use serde::{Deserialize, Serialize};

/// A colour, written as "#RRGGBB" in the settings file.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Rgb(pub [u8; 3]);

impl From<Rgb> for String {
    fn from(Rgb([r, g, b]): Rgb) -> Self {
        format!("#{r:02X}{g:02X}{b:02X}")
    }
}

impl TryFrom<String> for Rgb {
    type Error = String;
    fn try_from(text: String) -> Result<Self, String> {
        let wrong = || format!("{text:?} is not a colour like #C6FF3D");
        let hex = text.strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii()).ok_or_else(wrong)?;
        let byte = |i| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| wrong());
        Ok(Rgb([byte(0)?, byte(2)?, byte(4)?]))
    }
}

const fn rgb(hex: u32) -> Rgb {
    Rgb([(hex >> 16) as u8, (hex >> 8) as u8, hex as u8])
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Colors {
    pub accent: Rgb,
    pub background: Rgb,
    pub panels: Rgb,
    pub text: Rgb,
    /// The keyboard and driver lights when all is well.
    pub lights: Rgb,
    /// Up, left, down, right.
    pub left_stick: [Rgb; 4],
    pub right_stick: [Rgb; 4],
    pub triggers: [Rgb; 2],
    /// A, B, X, Y.
    pub face: [Rgb; 4],
    pub buttons: Rgb,
}

impl Default for Colors {
    fn default() -> Self {
        PRESETS[0].1
    }
}

const LIME: Colors = Colors {
    accent: rgb(0xC6FF3D),
    background: rgb(0x0B0C0F),
    panels: rgb(0x14161B),
    text: rgb(0xEEF0EA),
    lights: rgb(0x3DDC6A),
    left_stick: [rgb(0xC6FF3D), rgb(0x46D0FF), rgb(0xFFAB40), rgb(0xFF5E9C)],
    right_stick: [rgb(0xFFE25C), rgb(0x48E8BE), rgb(0xFF7A5C), rgb(0xC48CFF)],
    triggers: [rgb(0x78A0FF), rgb(0xF0F0F5)],
    face: [rgb(0x6EDC6E), rgb(0xFF6464), rgb(0x5AA0FF), rgb(0xFFD250)],
    buttons: rgb(0xC6FF3D),
};

/// Ready-made sets to start from.
pub const PRESETS: [(&str, Colors); 5] = [
    ("Lime", LIME),
    ("Red", Colors {
        accent: rgb(0xFF3B4E), background: rgb(0x0A0A0B), panels: rgb(0x161517), text: rgb(0xF2EEEE),
        left_stick: [rgb(0xFF3B4E), rgb(0xFF9F45), rgb(0xF2EEEE), rgb(0xFF7FA8)],
        buttons: rgb(0xFF3B4E), ..LIME
    }),
    ("Ice", Colors {
        accent: rgb(0x5CE1FF), background: rgb(0x08101A), panels: rgb(0x101B29), text: rgb(0xE6F2FA),
        left_stick: [rgb(0x5CE1FF), rgb(0x7C9BFF), rgb(0xB8F5E6), rgb(0xFFFFFF)],
        buttons: rgb(0x5CE1FF), ..LIME
    }),
    ("Mono", Colors {
        accent: rgb(0xF4F4F4), background: rgb(0x0C0C0C), panels: rgb(0x181818), text: rgb(0xEDEDED),
        lights: rgb(0x3DDC6A),
        left_stick: [rgb(0xFFFFFF), rgb(0xD0D0D0), rgb(0xA6A6A6), rgb(0xE6E6E6)],
        right_stick: [rgb(0xFFFFFF), rgb(0xD0D0D0), rgb(0xA6A6A6), rgb(0xE6E6E6)],
        triggers: [rgb(0xBDBDBD), rgb(0xF4F4F4)], face: [rgb(0xF4F4F4); 4], buttons: rgb(0xF4F4F4),
    }),
    ("Light", Colors {
        accent: rgb(0x0B7A53), background: rgb(0xE9ECF0), panels: rgb(0xFFFFFF), text: rgb(0x171A1F),
        lights: rgb(0x1E9E4A),
        left_stick: [rgb(0x0B7A53), rgb(0x1475C4), rgb(0xC76A00), rgb(0xC2327A)],
        right_stick: [rgb(0x9A7A00), rgb(0x0A8F7A), rgb(0xCC4A2C), rgb(0x7A48C8)],
        triggers: [rgb(0x3D63D1), rgb(0x4A5160)], face: [rgb(0x2C8F2C), rgb(0xCC3A3A), rgb(0x2C6FD1), rgb(0xA87F00)],
        buttons: rgb(0x0B7A53),
    }),
];

impl Colors {
    pub fn of(&self, action: Action) -> Rgb {
        let i = action as usize;
        match i {
            0..4 => self.left_stick[i],
            4..8 => self.right_stick[i - 4],
            8..10 => self.triggers[i - 8],
            10..14 => self.face[i - 10],
            _ => self.buttons,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_survive_the_settings_file() {
        for (_, c) in PRESETS {
            assert_eq!(toml::from_str::<Colors>(&toml::to_string(&c).unwrap()).unwrap(), c);
        }
        for bad in ["C6FF3D", "#C6FF3", "#C6FF3G", "#ÄÖÜ"] {
            assert!(Rgb::try_from(bad.to_string()).is_err(), "{bad}");
        }
        assert_eq!(LIME.of(Action::RightTrigger), LIME.triggers[1]);
        assert_eq!(LIME.of(Action::A), LIME.face[0]);
        assert_eq!(LIME.of(Action::PadRight), LIME.buttons);
    }
}
