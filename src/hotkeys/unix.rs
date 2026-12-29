//! Keyboard shortcuts on Mac and Linux.

use super::Keys;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::{Mutex, Once};

/// Under Wayland a program may not register keys on behalf of all others.
pub fn possible() -> bool {
    !cfg!(target_os = "linux") || std::env::var_os("WAYLAND_DISPLAY").is_none()
}

/// Key code for a character, as on Windows: uppercase letters and digits stand for themselves.
pub fn key_of(c: char) -> Option<u16> {
    let c = c.to_ascii_uppercase();
    (c.is_ascii_alphanumeric() || c == ' ').then_some(c as u16)
}

/// With the Option key held, the Mac types special characters from which the key can no longer be read.
pub fn types(c: char) -> bool {
    key_of(c).is_none()
}

pub fn char_of(key: u16) -> Option<char> {
    char::from_u32(key.into()).filter(char::is_ascii_alphanumeric)
}

fn code(key: u16) -> Option<Code> {
    let name = match key {
        0x20 => "Space".into(),
        0x25 => "ArrowLeft".into(),
        0x26 => "ArrowUp".into(),
        0x27 => "ArrowRight".into(),
        0x28 => "ArrowDown".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x2D => "Insert".into(),
        0x13 => "Pause".into(),
        0x0D => "Enter".into(),
        0x70..=0x87 => format!("F{}", key - 0x6F),
        key => match char_of(key)? {
            c @ '0'..='9' => format!("Digit{c}"),
            c => format!("Key{c}"),
        },
    };
    name.parse().ok()
}

fn hotkey(k: &Keys) -> Option<HotKey> {
    // Slint calls the Command key on the Mac "control".
    let ctrl = if cfg!(target_os = "macos") { Modifiers::SUPER } else { Modifiers::CONTROL };
    let held = [(k.ctrl, ctrl), (k.alt, Modifiers::ALT), (k.shift, Modifiers::SHIFT)];
    let held = held.into_iter().filter(|m| m.0).fold(Modifiers::empty(), |sum, m| sum | m.1);
    Some(HotKey::new(Some(held), code(k.key)?))
}

type Watch = (Vec<(u32, usize)>, fn(usize));
/// Which registered key belongs to which action.
static WATCH: Mutex<Option<Watch>> = Mutex::new(None);

/// Registered shortcuts. The Mac requires this to happen on the UI thread.
#[derive(Default)]
pub struct Hotkeys {
    manager: Option<GlobalHotKeyManager>,
    on: Vec<HotKey>,
}

impl Hotkeys {
    /// Replaces all shortcuts and names the actions whose keys another program already has.
    pub fn set(&mut self, keys: Vec<(usize, Keys)>, pressed: fn(usize)) -> Vec<usize> {
        if let Some(manager) = &self.manager {
            for key in self.on.drain(..) {
                let _ = manager.unregister(key);
            }
        }
        *WATCH.lock().unwrap() = None;
        if keys.is_empty() || !possible() {
            return Vec::new();
        }
        static LISTEN: Once = Once::new();
        LISTEN.call_once(|| {
            GlobalHotKeyEvent::set_event_handler(Some(|e: GlobalHotKeyEvent| {
                if e.state == HotKeyState::Pressed
                    && let Some((all, pressed)) = &*WATCH.lock().unwrap()
                    && let Some((_, action)) = all.iter().find(|k| k.0 == e.id)
                {
                    pressed(*action);
                }
            }));
        });
        if self.manager.is_none() {
            self.manager = GlobalHotKeyManager::new().ok();
        }
        let (mut known, mut taken) = (Vec::new(), Vec::new());
        for (action, k) in &keys {
            match hotkey(k).filter(|h| self.manager.as_ref().is_some_and(|m| m.register(*h).is_ok())) {
                Some(h) => {
                    known.push((h.id(), *action));
                    self.on.push(h);
                }
                None => taken.push(*action),
            }
        }
        *WATCH.lock().unwrap() = Some((known, pressed));
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_default_key_exists_here_too() {
        assert!(super::super::defaults().values().all(|k| hotkey(k).is_some()));
        assert_eq!((code(0x50), code(0x35), code(0x7B)), (Some(Code::KeyP), Some(Code::Digit5), Some(Code::F12)));
        assert_eq!(code(0xE7), None);
    }
}
