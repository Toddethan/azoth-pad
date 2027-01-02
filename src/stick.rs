//! Key depths to controller positions.

use crate::binding::{Action, ACTIONS};
use serde::{Deserialize, Serialize};

/// How key travel becomes stick tilt or trigger pull.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Response {
    /// Travel ignored at the top of a key, as a fraction of full travel.
    pub deadzone: f32,
    /// Travel at which a key already counts as fully pressed.
    pub saturation: f32,
    /// 1.0 is linear; higher gives finer control of light presses.
    pub curve: f32,
    /// Smallest output, to jump over a game's own deadzone.
    pub anti_deadzone: f32,
}

impl Default for Response {
    fn default() -> Self {
        Self { deadzone: 0.05, saturation: 0.95, curve: 1.0, anti_deadzone: 0.0 }
    }
}

/// Everything the keys (or a real controller) say about sticks and triggers.
/// Sticks are (x, y) with up and right positive; triggers go from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Output {
    pub left: (f32, f32),
    pub right: (f32, f32),
    pub triggers: (f32, f32),
    /// XInput button bits.
    pub buttons: u16,
}

impl Response {
    pub fn validate(&self) -> Result<(), String> {
        let ok = self.deadzone >= 0.0
            && self.deadzone < self.saturation
            && self.saturation <= 1.0
            && self.curve > 0.0
            && self.curve.is_finite()
            && (0.0..1.0).contains(&self.anti_deadzone);
        ok.then_some(()).ok_or_else(|| {
            "each [response] needs 0 <= deadzone < saturation <= 1, curve > 0 and 0 <= anti_deadzone < 1".into()
        })
    }

    fn travel(&self, depth: f32) -> f32 {
        ((depth - self.deadzone) / (self.saturation - self.deadzone)).clamp(0.0, 1.0)
    }

    fn shape(&self, amount: f32) -> f32 {
        if amount <= 0.0 {
            return 0.0;
        }
        self.anti_deadzone + (1.0 - self.anti_deadzone) * amount.min(1.0).powf(self.curve)
    }

    /// Output for a single key, from 0 to 1.
    pub fn single(&self, depth: f32) -> f32 {
        self.shape(self.travel(depth))
    }

    fn stick(&self, [up, left, down, right]: [f32; 4]) -> (f32, f32) {
        let (x, y) = (self.travel(right) - self.travel(left), self.travel(up) - self.travel(down));
        let len = x.hypot(y);
        if len == 0.0 {
            return (0.0, 0.0);
        }
        // Shape the length, not each axis, so the direction stays true.
        let out = self.shape(len);
        (x / len * out, y / len * out)
    }
}

/// The parts of the controller that can respond differently.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Responses {
    pub left_stick: Response,
    pub right_stick: Response,
    pub left_trigger: Response,
    pub right_trigger: Response,
}

impl Responses {
    pub fn all(r: &Response) -> Self {
        let r = || r.clone();
        Self { left_stick: r(), right_stick: r(), left_trigger: r(), right_trigger: r() }
    }

    pub fn each(&self) -> [&Response; 4] {
        [&self.left_stick, &self.right_stick, &self.left_trigger, &self.right_trigger]
    }

    pub fn each_mut(&mut self) -> [&mut Response; 4] {
        [&mut self.left_stick, &mut self.right_stick, &mut self.left_trigger, &mut self.right_trigger]
    }

    /// Which of `each` an action belongs to. Buttons have no response.
    pub fn part(action: Action) -> Option<usize> {
        [0, 0, 0, 0, 1, 1, 1, 1, 2, 3].get(action as usize).copied()
    }

    /// `depth` is indexed by `Action`.
    pub fn output(&self, depth: &[f32; ACTIONS]) -> Output {
        let at = |a: Action| depth[a as usize];
        Output {
            left: self.left_stick.stick([Action::LeftUp, Action::LeftLeft, Action::LeftDown, Action::LeftRight].map(at)),
            right: self.right_stick.stick([Action::RightUp, Action::RightLeft, Action::RightDown, Action::RightRight].map(at)),
            triggers: (self.left_trigger.single(at(Action::LeftTrigger)), self.right_trigger.single(at(Action::RightTrigger))),
            buttons: Action::ALL.iter().filter(|a| at(**a) > 0.5).filter_map(|a| a.button()).fold(0, |all, b| all | b),
        }
    }
}

impl Output {
    /// Combine keys with a real controller. A stick or trigger the keys don't
    /// touch passes through unchanged.
    pub fn plus(self, real: Output) -> Output {
        let stick = |keys: (f32, f32), real: (f32, f32)| {
            if keys == (0.0, 0.0) {
                return real;
            }
            let (x, y) = (keys.0 + real.0, keys.1 + real.1);
            let over = x.hypot(y).max(1.0);
            (x / over, y / over)
        };
        Output {
            left: stick(self.left, real.left),
            right: stick(self.right, real.right),
            triggers: (self.triggers.0.max(real.triggers.0), self.triggers.1.max(real.triggers.1)),
            buttons: self.buttons | real.buttons,
        }
    }
}

pub fn to_axis(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16
}

pub fn from_axis(v: i16) -> f32 {
    (v as f32 / i16::MAX as f32).max(-1.0)
}

pub fn to_trigger(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: (f32, f32), b: (f32, f32)) {
        assert!((a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3, "{a:?} != {b:?}");
    }

    fn keys(list: &[(Action, f32)]) -> [f32; ACTIONS] {
        let mut d = [0.0; ACTIONS];
        list.iter().for_each(|(a, v)| d[*a as usize] = *v);
        d
    }

    #[test]
    fn sticks_and_triggers() {
        use Action::*;
        let c = Responses::default();
        assert_eq!(c.output(&[0.0; ACTIONS]), Output::default());
        near(c.output(&keys(&[(LeftUp, 0.04)])).left, (0.0, 0.0));
        near(c.output(&keys(&[(LeftUp, 1.0)])).left, (0.0, 1.0));
        near(c.output(&keys(&[(LeftUp, 1.0), (LeftRight, 1.0)])).left, (0.7071, 0.7071));
        near(c.output(&keys(&[(LeftUp, 1.0), (LeftDown, 1.0)])).left, (0.0, 0.0));
        let o = c.output(&keys(&[(RightLeft, 0.5), (RightTrigger, 0.5)]));
        near(o.right, (-0.5, 0.0));
        near(o.triggers, (0.0, 0.5));
        assert_eq!((o.left, o.buttons), ((0.0, 0.0), 0));
        assert_eq!(c.output(&keys(&[(A, 1.0), (PadUp, 1.0)])).buttons, 0x1001);
        // Changing one part leaves the others alone.
        let soft = Response { curve: 2.0, anti_deadzone: 0.2, ..Response::default() };
        near((soft.single(0.5), soft.single(0.0)), (0.4, 0.0));
        let c = Responses { left_stick: soft, ..c };
        let o = c.output(&keys(&[(LeftUp, 0.5), (RightUp, 0.5), (LeftTrigger, 0.5)]));
        near(o.left, (0.0, 0.4));
        near(o.right, (0.0, 0.5));
        near(o.triggers, (0.5, 0.0));
    }

    #[test]
    fn combining_with_a_real_controller() {
        let real = Output { left: (0.9, 0.8), right: (0.01, 0.0), triggers: (0.3, 0.9), buttons: 0x10 };
        // Untouched: exactly what the real controller says, even past the circle.
        assert_eq!(Output::default().plus(real), real);
        let keys = Output { left: (-0.5, 0.0), right: (0.0, 1.0), triggers: (0.6, 0.1), buttons: 0x1000 };
        let both = keys.plus(real);
        near(both.left, (0.4, 0.8));
        near(both.right, (0.01, 1.0));
        near(both.triggers, (0.6, 0.9));
        assert_eq!(both.buttons, 0x1010);
        assert!(both.right.0.hypot(both.right.1) <= 1.0001);
    }

    #[test]
    fn numbers_for_the_driver() {
        assert_eq!((to_axis(1.0), to_axis(-1.0), to_axis(0.0)), (32767, -32767, 0));
        assert_eq!((from_axis(i16::MAX), from_axis(i16::MIN), from_axis(0)), (1.0, -1.0, 0.0));
        assert_eq!((to_trigger(1.0), to_trigger(0.0)), (255, 0));
    }
}
