//! Key depths to stick position.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StickConfig {
    pub side: Side,
    /// Travel ignored at the top of a key, as a fraction of full travel.
    pub deadzone: f32,
    /// Travel at which a key already counts as fully pressed.
    pub saturation: f32,
    /// 1.0 is linear; higher gives finer control of light presses.
    pub curve: f32,
    /// Smallest stick output, to jump over a game's own deadzone.
    pub anti_deadzone: f32,
}

impl Default for StickConfig {
    fn default() -> Self {
        Self { side: Side::Left, deadzone: 0.05, saturation: 0.95, curve: 1.0, anti_deadzone: 0.0 }
    }
}

impl StickConfig {
    pub fn validate(&self) -> Result<(), String> {
        let ok = self.deadzone >= 0.0
            && self.deadzone < self.saturation
            && self.saturation <= 1.0
            && self.curve > 0.0
            && self.curve.is_finite()
            && (0.0..1.0).contains(&self.anti_deadzone);
        ok.then_some(()).ok_or_else(|| {
            "[stick] needs 0 <= deadzone < saturation <= 1, curve > 0 and 0 <= anti_deadzone < 1"
                .into()
        })
    }

    /// `depth` is W, A, S, D from 0 to 1. Returns (x, y), up and right positive.
    pub fn position(&self, depth: [f32; 4]) -> (f32, f32) {
        let [w, a, s, d] = depth
            .map(|v| ((v - self.deadzone) / (self.saturation - self.deadzone)).clamp(0.0, 1.0));
        let (x, y) = (d - a, w - s);
        let len = x.hypot(y);
        if len == 0.0 {
            return (0.0, 0.0);
        }
        // Shape the length, not each axis, so the direction stays true.
        let out = self.anti_deadzone + (1.0 - self.anti_deadzone) * len.min(1.0).powf(self.curve);
        (x / len * out, y / len * out)
    }
}

pub fn to_axis(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: (f32, f32), b: (f32, f32)) {
        assert!((a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3, "{a:?} != {b:?}");
    }

    #[test]
    fn positions() {
        let c = StickConfig::default();
        near(c.position([0.0; 4]), (0.0, 0.0));
        near(c.position([0.04, 0.0, 0.0, 0.0]), (0.0, 0.0));
        near(c.position([1.0, 0.0, 0.0, 0.0]), (0.0, 1.0));
        near(c.position([0.0, 0.5, 0.0, 0.0]), (-0.5, 0.0));
        near(c.position([1.0, 0.0, 0.0, 1.0]), (0.7071, 0.7071));
        near(c.position([1.0, 0.0, 1.0, 0.0]), (0.0, 0.0));
        let c = StickConfig { curve: 2.0, anti_deadzone: 0.2, ..c };
        near(c.position([0.5, 0.0, 0.0, 0.0]), (0.0, 0.4));
        near(c.position([0.0, 0.0, 1.0, 0.0]), (0.0, -1.0));
        assert_eq!((to_axis(1.0), to_axis(-1.0), to_axis(0.0)), (32767, -32767, 0));
    }
}
