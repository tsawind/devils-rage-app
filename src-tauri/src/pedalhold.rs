//! 29 Dec (Tsa: "if holding the pedal down, cycle through the clients"): keep the pedal (or any
//! cycle key) down and it goes on to the next client by itself, at the pace set in Peepshow.
//!
//! It only does what tapping the pedal does: bring the next window forward. Nothing is sent to
//! EVE. It waits while any other key or a mouse button is down: a held F1 must never run through
//! the clients one after another.

use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::AppHandle;

const MIN_MS: u64 = 150;
const MAX_MS: u64 = 3000;
/// A tap never turns into a hold.
const FIRST: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Hold {
    pub on: bool,
    /// Time on each client.
    pub ms: u64,
}

impl Default for Hold {
    fn default() -> Self {
        Self { on: true, ms: 500 }
    }
}

fn load(app: &AppHandle) -> Hold {
    crate::launch::hold_file(app).and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

#[tauri::command]
pub fn pedal_hold_get(app: AppHandle) -> Hold {
    load(&app)
}

#[tauri::command]
pub fn pedal_hold_set(app: AppHandle, hold: Hold) -> Result<(), String> {
    let hold = Hold { ms: hold.ms.clamp(MIN_MS, MAX_MS), ..hold };
    let path = crate::launch::hold_file(&app).ok_or("no config folder")?;
    std::fs::write(path, serde_json::to_string(&hold).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

/// The cycle key that is down now, and when it went down.
static HELD: Mutex<Option<(u32, Instant)>> = Mutex::new(None);

#[cfg(desktop)]
pub fn released(shortcut: &tauri_plugin_global_shortcut::Shortcut) {
    let mut held = HELD.lock().unwrap();
    if held.is_some_and(|(id, _)| id == shortcut.id()) {
        *held = None;
    }
}

#[cfg(desktop)]
pub fn pressed(app: &AppHandle, shortcut: &tauri_plugin_global_shortcut::Shortcut) {
    let hold = load(app);
    if !hold.on || !crate::launch::shortcut_cycles(shortcut) {
        return;
    }
    let mine = (shortcut.id(), Instant::now());
    *HELD.lock().unwrap() = Some(mine);
    let (shortcut, with_modifiers) = (*shortcut, !shortcut.mods.is_empty());
    std::thread::spawn(move || {
        let step = Duration::from_millis(hold.ms.clamp(MIN_MS, MAX_MS));
        let mut next = mine.1 + step.max(FIRST);
        loop {
            std::thread::sleep(Duration::from_millis(20));
            if *HELD.lock().unwrap() != Some(mine) {
                return;
            }
            match state(&keys_down(), with_modifiers) {
                Keys::PedalUp => return,
                Keys::Others => next = Instant::now() + step,
                Keys::PedalOnly if Instant::now() >= next => {
                    // Still loading or a busy PC: the same client is tried again, none is skipped.
                    if let Some(Some(window)) = crate::mainthread::run(move |app| crate::launch::cycle_shortcut_fired(app, &shortcut)) {
                        make_sure(window);
                    }
                    next = Instant::now() + step;
                }
                Keys::PedalOnly => {}
            }
        }
    });
}

#[derive(Debug, PartialEq)]
enum Keys {
    PedalUp,
    PedalOnly,
    Others,
}

/// Ctrl, Shift, Alt and the Windows keys, with their left and right ones.
fn is_modifier(key: u8) -> bool {
    matches!(key, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

/// What the keys (and mouse buttons) that are down mean while a cycle key is held. The modifiers
/// of a key like Ctrl+F13 are part of it.
fn state(down: &[u8], with_modifiers: bool) -> Keys {
    match down.iter().filter(|key| !(with_modifiers && is_modifier(**key))).count() {
        0 => Keys::PedalUp,
        1 => Keys::PedalOnly,
        _ => Keys::Others,
    }
}

#[cfg(windows)]
fn keys_down() -> Vec<u8> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    // SAFETY: a plain query for each virtual key.
    (0x01..=0xFEu8).filter(|key| unsafe { GetAsyncKeyState(i32::from(*key)) } < 0).collect()
}

#[cfg(not(windows))]
fn keys_down() -> Vec<u8> {
    Vec::new()
}

/// Windows lets a program bring a window forward right after its hotkey; later in a hold it may
/// only blink on the taskbar. Then our thread joins the front window's input queue for that one
/// call, as window switchers do. Never with a window that isn't answering.
#[cfg(windows)]
fn make_sure(window: isize) {
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsHungAppWindow, SetForegroundWindow};
    std::thread::sleep(Duration::from_millis(30));
    let front = crate::clipboard::foreground_handle();
    if front == window || front == 0 {
        return;
    }
    // SAFETY: plain window calls; a stale handle makes them fail. The queues are always parted again.
    unsafe {
        if IsHungAppWindow(front as _) != 0 || IsHungAppWindow(window as _) != 0 {
            return;
        }
        let (ours, theirs) = (GetCurrentThreadId(), GetWindowThreadProcessId(front as _, std::ptr::null_mut()));
        if theirs != 0 && AttachThreadInput(ours, theirs, 1) != 0 {
            SetForegroundWindow(window as _);
            AttachThreadInput(ours, theirs, 0);
        }
    }
}

#[cfg(not(windows))]
fn make_sure(_window: isize) {}

#[cfg(test)]
mod tests {
    use super::*;

    const F13: u8 = 0x7C;
    const F1: u8 = 0x70;

    #[test]
    fn only_the_pedal_alone_keeps_going() {
        assert_eq!(state(&[F13], false), Keys::PedalOnly);
        assert_eq!(state(&[], false), Keys::PedalUp);
        // A module key or a mouse button held down: wait.
        assert_eq!(state(&[F13, F1], false), Keys::Others);
        assert_eq!(state(&[0x01, F13], false), Keys::Others);
        // Shift is another key for F13, but part of Shift+F13.
        assert_eq!(state(&[0x10, 0xA0, F13], false), Keys::Others);
        assert_eq!(state(&[0x10, 0xA0, F13], true), Keys::PedalOnly);
        assert_eq!(state(&[0x10, 0xA0], true), Keys::PedalUp);
    }

    #[test]
    fn a_half_second_each_unless_set() {
        assert_eq!(Hold::default(), Hold { on: true, ms: 500 });
    }
}
