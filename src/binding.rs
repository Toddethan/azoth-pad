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
}

/// Number of actions. Arrays of this size are indexed by `action as usize`.
pub const ACTIONS: usize = 10;

impl Action {
    pub const ALL: [Action; ACTIONS] = [
        Action::LeftUp, Action::LeftLeft, Action::LeftDown, Action::LeftRight,
        Action::RightUp, Action::RightLeft, Action::RightDown, Action::RightRight,
        Action::LeftTrigger, Action::RightTrigger,
    ];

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
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub action: Action,
    /// The keyboard's own number for the key, used in depth reports.
    pub key: u16,
    /// Windows scan code, plus 0x100 for extended keys.
    pub scan: u16,
    /// What to show on the key.
    pub name: String,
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
    let before = list.iter().find(|b| b.key == new.key && b.action != new.action).map(|b| b.action);
    list.retain(|b| b.key != new.key && b.action != new.action);
    list.push(new);
    before
}

#[cfg(test)]
mod tests {
    use super::*;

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
