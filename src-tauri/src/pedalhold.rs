//! 29 Dec (Tsa: "if holding the pedal down, cycle through the clients"): keep the pedal (or any
//! cycle key) down and it goes on to the next client by itself, at the pace set in Peepshow.
//!
//! It only does what tapping the pedal does: bring the next window forward. Nothing is sent to
//! EVE. It waits while any other key or a mouse button is down: a held F1 must never run through
//! the clients one after another. 29 Dec (Tsa: "Don't let it change the real time rythm, I want to
//! hold the pedal to cycle, then just enough time to do a task on each client"): the beat runs from
//! the press at the pace set, whatever is clicked or pressed. Only a key or button still down at
//! the beat holds that one switch back, until it's let go; the beats after it stay where they were.

use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::AppHandle;

const MIN_MS: u64 = 150;
const MAX_MS: u64 = 3000;
/// A tap never turns into a hold.
const FIRST: Duration = Duration::from_millis(400);
/// The pedal counts as let go after this many looks (20 ms each) in a row without it.
const LET_GO: u32 = 3;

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

/// Only for a key we can't look at ourselves (see `key_code`): one empty look ends those.
#[cfg(desktop)]
pub fn released(shortcut: &tauri_plugin_global_shortcut::Shortcut) {
    if key_code(&shortcut.key.to_string()).is_some() {
        return;
    }
    let mut held = HELD.lock().unwrap();
    if held.is_some_and(|(id, _)| id == shortcut.id()) {
        *held = None;
    }
}

/// Before the press's own switch: that is when Windows lets us ask (see `FreeToSwitch`).
#[cfg(desktop)]
pub fn pressed(shortcut: &tauri_plugin_global_shortcut::Shortcut) {
    if !crate::launch::shortcut_cycles(shortcut) {
        return;
    }
    let mine = (shortcut.id(), Instant::now());
    *HELD.lock().unwrap() = Some(mine);
    let (shortcut, with_modifiers, pedal) = (*shortcut, !shortcut.mods.is_empty(), key_code(&shortcut.key.to_string()));
    let free = FreeToSwitch::ask();
    std::thread::spawn(move || {
        let _free = free;
        // Read here: the press itself never waits for the disk.
        let Some(hold) = crate::mainthread::app().map(load).filter(|h| h.on) else { return };
        let step = Duration::from_millis(hold.ms.clamp(MIN_MS, MAX_MS));
        let mut next = mine.1 + step.max(FIRST);
        let (mut ups, mut steps) = (0u32, 0u32);
        loop {
            std::thread::sleep(Duration::from_millis(20));
            if *HELD.lock().unwrap() != Some(mine) {
                return;
            }
            let looks = state(&keys_down(), pedal, with_modifiers);
            ups = if looks == Keys::PedalUp { ups + 1 } else { 0 };
            match looks {
                Keys::PedalUp if ups >= LET_GO => {
                    if steps > 0 {
                        log::info!("holding the pedal: let go after {steps} step(s), {} ms", mine.1.elapsed().as_millis());
                    }
                    return;
                }
                Keys::PedalOnly if Instant::now() >= next => {
                    steps += 1;
                    // Still loading or a busy PC: the same client is tried again, none is skipped.
                    let started = Instant::now();
                    if let Some(Some(window)) = crate::mainthread::run(move |app| crate::launch::cycle_shortcut_fired(app, &shortcut)) {
                        make_sure(window);
                    }
                    if started.elapsed() > Duration::from_millis(400) {
                        log::info!("holding the pedal: that step took {} ms", started.elapsed().as_millis());
                    }
                    next = next_beat(next, started, step);
                }
                _ => {}
            }
        }
    });
}

/// The beat after `beat`, whose switch really came at `now` (later when a key was still down): on
/// the same rhythm, and never so soon that the client just brought up gets less than half its time.
fn next_beat(beat: Instant, now: Instant, step: Duration) -> Instant {
    let mut next = beat + step;
    while next < now + step / 2 {
        next += step;
    }
    next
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

/// The Windows key code of a cycle key ("F13", "KeyA", "Digit1", "Numpad1"), when it's one of
/// these.
fn key_code(name: &str) -> Option<u8> {
    let number = |s: &str| s.parse::<u8>().ok();
    if let Some(letter) = name.strip_prefix("Key") {
        return letter.bytes().next().filter(|b| letter.len() == 1 && b.is_ascii_uppercase());
    }
    if let Some(n) = name.strip_prefix("Digit").and_then(number) {
        return (n <= 9).then(|| 0x30 + n);
    }
    if let Some(n) = name.strip_prefix("Numpad").and_then(number) {
        return (n <= 9).then(|| 0x60 + n);
    }
    name.strip_prefix('F').and_then(number).filter(|n| (1..=24).contains(n)).map(|n| 0x6F + n)
}

/// What the keys (and mouse buttons) that are down mean while a cycle key is held. The modifiers
/// of a key like Ctrl+F13 are part of it. `pedal`: the cycle key's own code; without it, one key
/// down is taken for the pedal.
fn state(down: &[u8], pedal: Option<u8>, with_modifiers: bool) -> Keys {
    let others = down.iter().filter(|key| Some(**key) != pedal && !(with_modifiers && is_modifier(**key))).count();
    match (pedal, others) {
        (Some(p), _) if !down.contains(&p) => Keys::PedalUp,
        (Some(_), 0) | (None, 1) => Keys::PedalOnly,
        (None, 0) => Keys::PedalUp,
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

/// Windows lets a program bring a window forward right after its hotkey; later in a hold (and after
/// a click in a client) it may only blink on the taskbar. So Windows' wait for that is set to 0
/// while the key is down and put back as it's let go. Asked at the key press itself, the moment
/// Windows allows it.
/// 29 Dec (Tsa: "mass undocks, while holding the pedal, it seemed to have froze"): this used to
/// join the front client's input queue instead, which waits for a client that is busy undocking.
/// Nothing here waits for a client.
#[cfg(windows)]
struct FreeToSwitch;

/// Holds going on (a quick second press can overlap the first), and the setting to put back.
#[cfg(windows)]
static SWITCHING: Mutex<(u32, Option<u32>)> = Mutex::new((0, None));

#[cfg(windows)]
impl FreeToSwitch {
    fn ask() -> Self {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETFOREGROUNDLOCKTIMEOUT, SPI_SETFOREGROUNDLOCKTIMEOUT};
        let mut now = SWITCHING.lock().unwrap();
        now.0 += 1;
        if now.1.is_none() {
            let mut before = 0u32;
            // SAFETY: reads the setting into our own number, then sets it for now (not saved: no
            // update flag); the new value goes in the pointer argument itself, as documented.
            unsafe {
                if SystemParametersInfoW(SPI_GETFOREGROUNDLOCKTIMEOUT, 0, (&mut before as *mut u32).cast(), 0) != 0 && before != 0 && SystemParametersInfoW(SPI_SETFOREGROUNDLOCKTIMEOUT, 0, std::ptr::null_mut(), 0) != 0 {
                    now.1 = Some(before);
                }
            }
        }
        Self
    }
}

#[cfg(windows)]
impl Drop for FreeToSwitch {
    fn drop(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_SETFOREGROUNDLOCKTIMEOUT};
        let mut now = SWITCHING.lock().unwrap();
        now.0 -= 1;
        if now.0 == 0 {
            if let Some(before) = now.1.take() {
                // SAFETY: the value it had, in the pointer argument itself, as documented.
                unsafe { SystemParametersInfoW(SPI_SETFOREGROUNDLOCKTIMEOUT, 0, before as usize as *mut _, 0) };
            }
        }
    }
}

#[cfg(not(windows))]
struct FreeToSwitch;

#[cfg(not(windows))]
impl FreeToSwitch {
    fn ask() -> Self {
        Self
    }
}

/// The client asked for is in front, or is asked once more; the next step tries it again.
fn make_sure(window: isize) {
    for wait in [30, 120] {
        std::thread::sleep(Duration::from_millis(wait));
        if crate::clipboard::foreground_handle() == window {
            return;
        }
        crate::capture::focus_handle(window);
    }
    std::thread::sleep(Duration::from_millis(30));
    if crate::clipboard::foreground_handle() != window {
        log::info!("holding the pedal: Windows hasn't brought the next client forward yet");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const F13: u8 = 0x7C;
    const F1: u8 = 0x70;

    #[test]
    fn only_the_pedal_alone_keeps_going() {
        for pedal in [Some(F13), None] {
            assert_eq!(state(&[F13], pedal, false), Keys::PedalOnly);
            assert_eq!(state(&[], pedal, false), Keys::PedalUp);
            // A module key or a mouse button held down: wait.
            assert_eq!(state(&[F13, F1], pedal, false), Keys::Others);
            assert_eq!(state(&[0x01, F13], pedal, false), Keys::Others);
            // Shift is another key for F13, but part of Shift+F13.
            assert_eq!(state(&[0x10, 0xA0, F13], pedal, false), Keys::Others);
            assert_eq!(state(&[0x10, 0xA0, F13], pedal, true), Keys::PedalOnly);
            assert_eq!(state(&[0x10, 0xA0], pedal, true), Keys::PedalUp);
        }
        // The pedal let go with a module key still down: never goes on.
        assert_eq!(state(&[F1], Some(F13), false), Keys::PedalUp);
    }

    #[test]
    fn clicks_never_change_the_beat() {
        let (start, step) = (Instant::now(), Duration::from_millis(500));
        let at = |ms: u64| start + Duration::from_millis(ms);
        // On time, or held back a little by a key still down: the next beat stays on the half second.
        assert_eq!(next_beat(at(500), at(500), step), at(1000));
        assert_eq!(next_beat(at(500), at(740), step), at(1000));
        // Held back most of a beat, or several: the client gets its time, back on the same rhythm.
        assert_eq!(next_beat(at(500), at(900), step), at(1500));
        assert_eq!(next_beat(at(500), at(2600), step), at(3000));
        // Ten looks a little late each don't add up.
        let mut beat = at(500);
        for _ in 0..10 {
            beat = next_beat(beat, beat + Duration::from_millis(19), step);
        }
        assert_eq!(beat, at(5500));
    }

    #[test]
    fn cycle_keys_have_their_windows_code() {
        let codes = ["F13", "F14", "F1", "F24", "KeyA", "Digit0", "Numpad9"].map(key_code);
        assert_eq!(codes, [Some(F13), Some(0x7D), Some(F1), Some(0x87), Some(b'A'), Some(0x30), Some(0x69)]);
        assert_eq!(["PageDown", "F25", "NumpadAdd", "Fn", "F0"].map(key_code), [None; 5]);
    }

    /// A real window on a thread of its own; `stuck` = it stops answering once shown.
    #[cfg(windows)]
    fn window(stuck: bool) -> isize {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DispatchMessageW, PeekMessageW, MSG, PM_REMOVE, WS_OVERLAPPEDWINDOW, WS_VISIBLE};
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
            // SAFETY: a plain window of a class Windows has, pumped on the thread that made it.
            unsafe {
                let hwnd = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 50, 50, 300, 200, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
                tx.send(hwnd as isize).unwrap();
                let began = Instant::now();
                let mut msg: MSG = std::mem::zeroed();
                while began.elapsed() < Duration::from_secs(20) {
                    if stuck && began.elapsed() > Duration::from_millis(1500) {
                        std::thread::sleep(Duration::from_secs(12));
                        return;
                    }
                    while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        });
        rx.recv().unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn a_client_busy_undocking_never_holds_up_the_next() {
        let _free = FreeToSwitch::ask();
        let next = window(false);
        let undocking = window(true);
        std::thread::sleep(Duration::from_millis(500));
        crate::capture::focus_handle(undocking);
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(crate::clipboard::foreground_handle(), undocking, "the busy window isn't in front: nothing tested");
        let began = Instant::now();
        crate::capture::focus_handle(next);
        make_sure(next);
        assert!(began.elapsed() < Duration::from_millis(700), "took {:?}", began.elapsed());
        assert_eq!(crate::clipboard::foreground_handle(), next);
    }

    #[test]
    fn a_half_second_each_unless_set() {
        assert_eq!(Hold::default(), Hold { on: true, ms: 500 });
    }
}
