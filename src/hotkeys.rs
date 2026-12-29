//! Keyboard shortcuts that work everywhere, even while a game is open.
//! The system reports them itself, Neverhush doesn't listen in on keyboard input for this.

use crate::lang::tr;
use serde::{Deserialize, Serialize};
use slint::platform::Key;
use std::collections::BTreeMap;

#[cfg_attr(windows, path = "hotkeys/windows.rs")]
#[cfg_attr(unix, path = "hotkeys/unix.rs")]
mod system;
pub use system::{Hotkeys, possible};

/// What can be triggered, in the order used in the settings.
pub const ACTIONS: [&str; 6] = ["play", "next", "previous", "heart", "louder", "quieter"];

pub fn title(action: &str) -> &'static str {
    match action {
        "play" => tr("Play and pause"),
        "next" => tr("Next song"),
        "previous" => tr("Previous song"),
        "heart" => tr("Add to Liked Songs"),
        "louder" => tr("Louder"),
        _ => tr("Quieter"),
    }
}

/// Key combination with the Windows key code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keys {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: u16,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// Only Ctrl, Alt or Shift, the actual key is still to come.
    Incomplete,
    /// Would get in the way while typing or in other programs.
    TooCommon,
    /// On this keyboard Ctrl and Alt produce a character such as @.
    Types,
}

const SPACE: u16 = 0x20;
const F1: u16 = 0x70;
const F4: u16 = 0x73;
const F24: u16 = 0x87;

/// Keys without a character: how Slint reports them, their code and their name.
fn special() -> [(Key, u16, &'static str); 11] {
    [
        (Key::LeftArrow, 0x25, "←"),
        (Key::UpArrow, 0x26, "↑"),
        (Key::RightArrow, 0x27, "→"),
        (Key::DownArrow, 0x28, "↓"),
        (Key::PageUp, 0x21, tr("Page Up")),
        (Key::PageDown, 0x22, tr("Page Down")),
        (Key::End, 0x23, tr("End")),
        (Key::Home, 0x24, tr("Home key")),
        (Key::Insert, 0x2D, tr("Insert")),
        (Key::Pause, 0x13, "Pause"),
        (Key::Return, 0x0D, "Enter"),
    ]
}

const F_KEYS: [Key; 24] = [
    Key::F1, Key::F2, Key::F3, Key::F4, Key::F5, Key::F6, Key::F7, Key::F8, Key::F9, Key::F10, Key::F11, Key::F12,
    Key::F13, Key::F14, Key::F15, Key::F16, Key::F17, Key::F18, Key::F19, Key::F20, Key::F21, Key::F22, Key::F23, Key::F24,
];

impl Keys {
    /// Turns a key press in the settings into a shortcut.
    pub fn pressed(text: &str, ctrl: bool, alt: bool, shift: bool) -> Result<Self, Refused> {
        let c = text.chars().next().ok_or(Refused::Incomplete)?;
        let same = |k: Key| char::from(k) == c;
        let f = F_KEYS.into_iter().position(same);
        let key = if let Some(i) = f {
            F1 + i as u16
        } else if let Some(s) = special().into_iter().find(|s| same(s.0)) {
            s.1
        } else if c.is_control() || ('\u{E000}'..='\u{F8FF}').contains(&c) {
            return Err(Refused::Incomplete);
        } else if system::types(c) {
            return Err(Refused::Types);
        } else {
            system::key_of(c).ok_or(Refused::Incomplete)?
        };
        let enough = f.is_some() || [ctrl, alt, shift].into_iter().filter(|on| *on).count() >= 2;
        let closes = alt && key == F4;
        if enough && !closes { Ok(Self { ctrl, alt, shift, key }) } else { Err(Refused::TooCommon) }
    }

    pub fn label(&self) -> String {
        let key = match self.key {
            SPACE => tr("Space").to_string(),
            F1..=F24 => format!("F{}", self.key - F1 + 1),
            key => special().iter().find(|s| s.1 == key).map(|s| s.2.to_string()).unwrap_or_else(|| {
                system::char_of(key).map_or_else(|| format!("{key:#x}"), String::from)
            }),
        };
        let mac = cfg!(target_os = "macos");
        let ctrl = if mac { "⌘" } else { tr("Ctrl") };
        let held = [(self.ctrl, ctrl), (self.alt, if mac { "⌥" } else { "Alt" }), (self.shift, tr("Shift"))];
        let mut parts: Vec<&str> = held.iter().filter(|h| h.0).map(|h| h.1).collect();
        parts.push(&key);
        parts.join(" + ")
    }
}

pub fn defaults() -> BTreeMap<String, Keys> {
    // P instead of the space bar: other programs often already have Ctrl + Alt + Space taken.
    let keys = [0x50, 0x27, 0x25, 0x0D, 0x26, 0x28];
    let with = |key| Keys { ctrl: true, alt: true, shift: false, key };
    ACTIONS.iter().zip(keys).map(|(a, key)| (a.to_string(), with(key))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: Key, ctrl: bool, alt: bool) -> Result<Keys, Refused> {
        Keys::pressed(&String::from(char::from(key)), ctrl, alt, false)
    }

    #[test]
    fn only_harmless_combinations_are_accepted() {
        assert_eq!(press(Key::RightArrow, true, true), Ok(Keys { ctrl: true, alt: true, shift: false, key: 0x27 }));
        assert_eq!(press(Key::RightArrow, true, false), Err(Refused::TooCommon));
        assert_eq!(press(Key::F9, false, false).map(|k| k.label()), Ok("F9".into()));
        assert_eq!(press(Key::F4, false, true), Err(Refused::TooCommon));
        assert_eq!(press(Key::Control, true, false), Err(Refused::Incomplete));
        assert_eq!(Keys::pressed("c", true, false, false), Err(Refused::TooCommon));
        assert_eq!(Keys::pressed(" ", true, true, false).map(|k| k.key), Ok(SPACE));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn labels_read_like_a_keyboard() {
        let all = defaults();
        assert_eq!(all["next"].label(), "Ctrl + Alt + →");
        assert_eq!(all["play"].label(), "Ctrl + Alt + P");
        assert_eq!(Keys { key: SPACE, ..all["play"] }.label(), "Ctrl + Alt + Space");
        assert_eq!(Keys { ctrl: true, alt: false, shift: true, key: 0x4B }.label(), "Ctrl + Shift + K");
    }
}
