//! Keyboard shortcuts on Windows (`RegisterHotKey`).

use super::{ACTIONS, Keys};
use std::sync::mpsc::channel;
use std::thread::{self, JoinHandle};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MAPVK_VK_TO_CHAR, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MapVirtualKeyW, RegisterHotKey,
    UnregisterHotKey, VkKeyScanW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, PostThreadMessageW, WM_HOTKEY, WM_QUIT};

pub fn possible() -> bool {
    true
}

/// Lower half: key code. Upper half: which modifier keys the character needs, 2 is Ctrl and 4 is Alt.
fn scan(c: char) -> i16 {
    // SAFETY: a pure query of the keyboard layout.
    unsafe { VkKeyScanW(c as u16) }
}

pub fn key_of(c: char) -> Option<u16> {
    Some(scan(c)).filter(|s| *s != -1).map(|s| s as u16 & 0xFF)
}

/// Is this character only produced with Ctrl and Alt?
pub fn types(c: char) -> bool {
    let scan = scan(c);
    scan != -1 && (scan >> 8) & 6 == 6
}

pub fn char_of(key: u16) -> Option<char> {
    // SAFETY: a pure query of the keyboard layout.
    let c = unsafe { MapVirtualKeyW(key.into(), MAPVK_VK_TO_CHAR) } & 0xFFFF;
    char::from_u32(c).filter(|c| !c.is_control())
}

fn modifiers(k: &Keys, repeat: bool) -> HOT_KEY_MODIFIERS {
    let all = [(k.ctrl, MOD_CONTROL), (k.alt, MOD_ALT), (k.shift, MOD_SHIFT), (!repeat, MOD_NOREPEAT)];
    all.into_iter().filter(|m| m.0).fold(HOT_KEY_MODIFIERS(0), |sum, m| sum | m.1)
}

/// Registered shortcuts. Without shortcuts no thread runs.
#[derive(Default)]
pub struct Hotkeys(Option<(u32, JoinHandle<()>)>);

impl Hotkeys {
    /// Replaces all shortcuts and names the actions whose keys another program already has.
    pub fn set(&mut self, keys: Vec<(usize, Keys)>, pressed: fn(usize)) -> Vec<usize> {
        self.stop();
        if keys.is_empty() {
            return Vec::new();
        }
        let (tell, told) = channel();
        let spawned = thread::Builder::new().name("hotkeys".into()).stack_size(256 * 1024).spawn(move || {
            // SAFETY: registering, waiting and unregistering happen on the same thread, as Windows requires.
            unsafe {
                let register = |(i, k): &(usize, Keys)| {
                    let repeat = matches!(ACTIONS.get(*i), Some(&("louder" | "quieter")));
                    RegisterHotKey(None, *i as i32, modifiers(k, repeat), k.key.into()).is_err().then_some(*i)
                };
                let taken: Vec<usize> = keys.iter().filter_map(register).collect();
                let _ = tell.send((GetCurrentThreadId(), taken));
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    if msg.message == WM_HOTKEY {
                        pressed(msg.wParam.0);
                    }
                }
                for (i, _) in &keys {
                    let _ = UnregisterHotKey(None, *i as i32);
                }
            }
        });
        let (Ok(handle), Ok((id, taken))) = (spawned, told.recv()) else { return Vec::new() };
        self.0 = Some((id, handle));
        taken
    }

    fn stop(&mut self) {
        let Some((id, handle)) = self.0.take() else { return };
        // SAFETY: The thread is still running, otherwise it would already have been collected here.
        // Right after start its queue may not exist yet, then it works the next time.
        while unsafe { PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_err() && !handle.is_finished() {
            thread::yield_now();
        }
        let _ = handle.join();
    }
}

#[cfg(test)]
mod tests {
    use super::super::F24;
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn windows_reports_presses_and_taken_keys() {
        static LAST: AtomicUsize = AtomicUsize::new(99);
        // No keyboard has such a combination, so it gets in nobody's way.
        let keys = Keys { ctrl: true, alt: true, shift: true, key: F24 };
        let (mut one, mut two) = (Hotkeys::default(), Hotkeys::default());
        assert!(one.set(vec![(1, keys)], |i| LAST.store(i, Ordering::SeqCst)).is_empty());
        assert_eq!(two.set(vec![(4, keys)], |_| {}), [4]);
        // Pretends Windows had reported the key press.
        let id = one.0.as_ref().unwrap().0;
        // SAFETY: The thread is waiting for messages.
        unsafe { PostThreadMessageW(id, WM_HOTKEY, WPARAM(1), LPARAM(0)) }.unwrap();
        thread::sleep(Duration::from_millis(100));
        assert_eq!(LAST.load(Ordering::SeqCst), 1);
        one.set(Vec::new(), |_| {});
        assert!(two.set(vec![(4, keys)], |_| {}).is_empty(), "free again after unregistering");
        two.stop();
    }
}
