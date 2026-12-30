//! What each key does on the controller.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    LeftUp,
    LeftLeft,
    LeftDown,
    LeftRight,
    RightUp,
    RightLeft,
    RightDown,
    RightRight,
    LeftTrigger,
    RightTrigger,
    // From here on: buttons, which are only ever on or off.
    A,
    B,
    X,
    Y,
    LeftBumper,
    RightBumper,
    View,
    Menu,
    Xbox,
    LeftStick,
    RightStick,
    PadUp,
    PadLeft,
    PadDown,
    PadRight,
}

/// Number of actions. Arrays of this size are indexed by `action as usize`.
pub const ACTIONS: usize = 25;

impl Action {
    pub const ALL: [Action; ACTIONS] = [
        Action::LeftUp, Action::LeftLeft, Action::LeftDown, Action::LeftRight,
        Action::RightUp, Action::RightLeft, Action::RightDown, Action::RightRight,
        Action::LeftTrigger, Action::RightTrigger,
        Action::A, Action::B, Action::X, Action::Y,
        Action::LeftBumper, Action::RightBumper, Action::View, Action::Menu, Action::Xbox,
        Action::LeftStick, Action::RightStick,
        Action::PadUp, Action::PadLeft, Action::PadDown, Action::PadRight,
    ];

    /// The button's bit in an XInput report, or `None` for sticks and triggers.
    pub fn button(self) -> Option<u16> {
        Some(match self {
            Action::PadUp => 0x0001,
            Action::PadDown => 0x0002,
            Action::PadLeft => 0x0004,
            Action::PadRight => 0x0008,
            Action::Menu => 0x0010,
            Action::View => 0x0020,
            Action::LeftStick => 0x0040,
            Action::RightStick => 0x0080,
            Action::LeftBumper => 0x0100,
            Action::RightBumper => 0x0200,
            Action::Xbox => 0x0400,
            Action::A => 0x1000,
            Action::B => 0x2000,
            Action::X => 0x4000,
            Action::Y => 0x8000,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Action::LeftUp => "left stick up",
            Action::LeftLeft => "left stick left",
            Action::LeftDown => "left stick down",
            Action::LeftRight => "left stick right",
            Action::RightUp => "right stick up",
            Action::RightLeft => "right stick left",
            Action::RightDown => "right stick down",
            Action::RightRight => "right stick right",
            Action::LeftTrigger => "left trigger",
            Action::RightTrigger => "right trigger",
            Action::A => "A",
            Action::B => "B",
            Action::X => "X",
            Action::Y => "Y",
            Action::LeftBumper => "left bumper",
            Action::RightBumper => "right bumper",
            Action::View => "View",
            Action::Menu => "Menu",
            Action::Xbox => "Xbox button",
            Action::LeftStick => "left stick press",
            Action::RightStick => "right stick press",
            Action::PadUp => "D-pad up",
            Action::PadLeft => "D-pad left",
            Action::PadDown => "D-pad down",
            Action::PadRight => "D-pad right",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub action: Action,
    /// The keyboard's own number for the key, used in depth reports. 0 when
    /// depth isn't used: for buttons, and for the mouse.
    pub key: u16,
    /// Windows scan code, plus 0x100 for extended keys. Mouse buttons follow
    /// from `MOUSE`.
    pub scan: u16,
    /// What to show on the key.
    pub name: String,
}

/// Mouse buttons are numbered from here, in the order of `MOUSE_NAMES`.
pub const MOUSE: u16 = 0x200;
pub const MOUSE_NAMES: [&str; 5] = ["Left click", "Right click", "Middle click", "Mouse 4", "Mouse 5"];

/// Give mouse button `button` (an index into `MOUSE_NAMES`) this job.
pub fn mouse(action: Action, button: usize) -> Binding {
    Binding { action, key: 0, scan: MOUSE + button as u16, name: MOUSE_NAMES[button].into() }
}

/// W, A, S and D on the left or right stick.
pub fn wasd(right: bool) -> Vec<Binding> {
    let first = if right { 4 } else { 0 };
    [(0x12, 0x11, "W"), (0x1F, 0x1E, "A"), (0x20, 0x1F, "S"), (0x21, 0x20, "D")]
        .into_iter()
        .enumerate()
        .map(|(i, (key, scan, name))| Binding { action: Action::ALL[first + i], key, scan, name: name.into() })
        .collect()
}

/// Add a binding. A key does one thing, and an action has one key. Returns what
/// the key did before, if that was something else.
pub fn bind(list: &mut Vec<Binding>, new: Binding) -> Option<Action> {
    let before = list.iter().find(|b| b.scan == new.scan && b.action != new.action).map(|b| b.action);
    list.retain(|b| b.scan != new.scan && b.action != new.action);
    list.push(new);
    before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_are_listed_in_order_and_buttons_are_distinct() {
        assert!(Action::ALL.iter().enumerate().all(|(i, a)| *a as usize == i));
        let bits: Vec<u16> = Action::ALL.iter().filter_map(|a| a.button()).collect();
        assert_eq!(bits.len(), 15);
        assert_eq!(bits.iter().fold(0, |all, b| all | b).count_ones(), 15);
    }

    #[test]
    fn a_key_moves_and_an_action_is_replaced() {
        let mut list = wasd(false);
        let w = list[0].clone();
        let new = Binding { action: Action::RightTrigger, ..w.clone() };
        assert_eq!(bind(&mut list, new.clone()), Some(Action::LeftUp));
        assert_eq!(list.len(), 4);
        let space = Binding { action: Action::RightTrigger, key: 99, scan: 0x39, name: "Space".into() };
        assert_eq!(bind(&mut list, space.clone()), None);
        assert!(list.contains(&space) && !list.contains(&new));
        assert_eq!(bind(&mut list, space), None);
        assert_eq!(list.len(), 4);
    }
}
