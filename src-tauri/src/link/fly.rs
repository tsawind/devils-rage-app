//! Flying a client on this PC from another one of yours (link/mod.rs): your keys and mouse, one
//! press here for one press there, into the one client you're looking at and only while it's the
//! window in front. Off unless switched on on this PC.

/// A key by its place on the keyboard (the browser's `code`): its scan code, and whether it's one of
/// the extended ones.
pub fn scan_code(code: &str) -> Option<(u16, bool)> {
    const LETTERS: &[(u8, u16)] = &[
        (b'A', 0x1E), (b'B', 0x30), (b'C', 0x2E), (b'D', 0x20), (b'E', 0x12), (b'F', 0x21), (b'G', 0x22), (b'H', 0x23), (b'I', 0x17), (b'J', 0x24), (b'K', 0x25), (b'L', 0x26), (b'M', 0x32),
        (b'N', 0x31), (b'O', 0x18), (b'P', 0x19), (b'Q', 0x10), (b'R', 0x13), (b'S', 0x1F), (b'T', 0x14), (b'U', 0x16), (b'V', 0x2F), (b'W', 0x11), (b'X', 0x2D), (b'Y', 0x15), (b'Z', 0x2C),
    ];
    if let Some(letter) = code.strip_prefix("Key").filter(|l| l.len() == 1) {
        return LETTERS.iter().find(|(l, _)| *l == letter.as_bytes()[0]).map(|(_, s)| (*s, false));
    }
    if let Some(n) = code.strip_prefix("Digit").and_then(|d| d.parse::<u16>().ok()) {
        return (n <= 9).then_some((if n == 0 { 0x0B } else { n + 1 }, false));
    }
    if let Some(n) = code.strip_prefix('F').and_then(|d| d.parse::<u16>().ok()) {
        return match n {
            1..=10 => Some((0x3A + n, false)),
            11 | 12 => Some((0x57 + n - 11, false)),
            _ => None,
        };
    }
    Some(match code {
        "Escape" => (0x01, false),
        "Minus" => (0x0C, false),
        "Equal" => (0x0D, false),
        "Backspace" => (0x0E, false),
        "Tab" => (0x0F, false),
        "BracketLeft" => (0x1A, false),
        "BracketRight" => (0x1B, false),
        "Enter" => (0x1C, false),
        "ControlLeft" => (0x1D, false),
        "Semicolon" => (0x27, false),
        "Quote" => (0x28, false),
        "Backquote" => (0x29, false),
        "ShiftLeft" => (0x2A, false),
        "Backslash" => (0x2B, false),
        "Comma" => (0x33, false),
        "Period" => (0x34, false),
        "Slash" => (0x35, false),
        "ShiftRight" => (0x36, false),
        "NumpadMultiply" => (0x37, false),
        "AltLeft" => (0x38, false),
        "Space" => (0x39, false),
        "CapsLock" => (0x3A, false),
        "Numpad7" => (0x47, false),
        "Numpad8" => (0x48, false),
        "Numpad9" => (0x49, false),
        "NumpadSubtract" => (0x4A, false),
        "Numpad4" => (0x4B, false),
        "Numpad5" => (0x4C, false),
        "Numpad6" => (0x4D, false),
        "NumpadAdd" => (0x4E, false),
        "Numpad1" => (0x4F, false),
        "Numpad2" => (0x50, false),
        "Numpad3" => (0x51, false),
        "Numpad0" => (0x52, false),
        "NumpadDecimal" => (0x53, false),
        "IntlBackslash" => (0x56, false),
        "NumpadEnter" => (0x1C, true),
        "ControlRight" => (0x1D, true),
        "NumpadDivide" => (0x35, true),
        "AltRight" => (0x38, true),
        "Home" => (0x47, true),
        "ArrowUp" => (0x48, true),
        "PageUp" => (0x49, true),
        "ArrowLeft" => (0x4B, true),
        "ArrowRight" => (0x4D, true),
        "End" => (0x4F, true),
        "ArrowDown" => (0x50, true),
        "PageDown" => (0x51, true),
        "Insert" => (0x52, true),
        "Delete" => (0x53, true),
        // Not the Windows keys, nor Print Screen: those are Windows', not EVE's.
        _ => return None,
    })
}

/// One thing your hand did.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(tag = "k", rename_all = "lowercase")]
pub enum Hand {
    Key { code: String, down: bool },
    /// Where on the picture, 0..1.
    Move { x: f64, y: f64 },
    /// 0 left, 1 middle, 2 right, 3 and 4 the side buttons.
    Button { b: u8, down: bool, x: f64, y: f64 },
    /// In wheel notches, up is positive.
    Wheel { n: f64 },
}

/// What's held down, so nothing stays pressed when the connection goes.
#[derive(Default)]
pub struct Held {
    keys: Vec<String>,
    buttons: Vec<u8>,
}

impl Held {
    /// Notes it; false when it makes no sense (a second "down", an "up" of something not held).
    pub fn note(&mut self, hand: &Hand) -> bool {
        match hand {
            Hand::Key { code, down: true } => {
                // EVE has no use for a held key's repeats; a press is one press.
                if self.keys.contains(code) || self.keys.len() >= 8 || scan_code(code).is_none() {
                    return false;
                }
                self.keys.push(code.clone());
                true
            }
            Hand::Key { code, down: false } => {
                let had = self.keys.len();
                self.keys.retain(|k| k != code);
                had != self.keys.len()
            }
            Hand::Button { b, down: true, .. } => {
                if *b > 4 || self.buttons.contains(b) {
                    return false;
                }
                self.buttons.push(*b);
                true
            }
            Hand::Button { b, down: false, .. } => {
                let had = self.buttons.len();
                self.buttons.retain(|k| k != b);
                had != self.buttons.len()
            }
            _ => true,
        }
    }

    /// Everything still held, as letting go.
    pub fn let_go(&mut self) -> Vec<Hand> {
        let mut out: Vec<Hand> = self.keys.drain(..).map(|code| Hand::Key { code, down: false }).collect();
        out.extend(self.buttons.drain(..).map(|b| Hand::Button { b, down: false, x: -1.0, y: -1.0 }));
        out
    }
}

/// A spot on the client's picture as Windows' own 0..65535 over all screens.
pub fn on_desktop(x: f64, y: f64, client: (i32, i32, i32, i32), desktop: (i32, i32, i32, i32)) -> (i32, i32) {
    let px = client.0 as f64 + x.clamp(0.0, 1.0) * (client.2 - 1).max(0) as f64;
    let py = client.1 as f64 + y.clamp(0.0, 1.0) * (client.3 - 1).max(0) as f64;
    let part = |p: f64, from: i32, size: i32| (((p - from as f64) * 65536.0 + 32768.0) / size.max(1) as f64).round().clamp(0.0, 65535.0) as i32;
    (part(px, desktop.0, desktop.2), part(py, desktop.1, desktop.3))
}

/// Does it in the client with this window. Presses only go in while it's the window in front.
#[cfg(windows)]
pub fn act(handle: isize, hand: &Hand) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};
    // SAFETY: plain queries.
    let front = unsafe { GetForegroundWindow() } as isize == handle;
    let letting_go = matches!(hand, Hand::Key { down: false, .. } | Hand::Button { down: false, .. });
    if !front && !letting_go {
        return false;
    }
    let mouse = |flags: u32, x: f64, y: f64, data: i32| -> Option<INPUT> {
        let (mut dx, mut dy, mut flags) = (0, 0, flags);
        if x >= 0.0 {
            let c = crate::clientbar::picture_on_screen(handle)?;
            // SAFETY: plain queries.
            let d = unsafe { (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN)) };
            (dx, dy) = on_desktop(x, y, (c.x, c.y, c.w, c.h), d);
            flags |= MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK | MOUSEEVENTF_MOVE;
        }
        Some(INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 } } })
    };
    let input = match hand {
        Hand::Key { code, down } => scan_code(code).map(|(scan, extended)| {
            let flags = KEYEVENTF_SCANCODE | if extended { KEYEVENTF_EXTENDEDKEY } else { 0 } | if *down { 0 } else { KEYEVENTF_KEYUP };
            INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: 0, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
        }),
        Hand::Move { x, y } => mouse(0, *x, *y, 0),
        Hand::Button { b, down, x, y } => {
            let (flags, data) = match (b, down) {
                (0, true) => (MOUSEEVENTF_LEFTDOWN, 0),
                (0, false) => (MOUSEEVENTF_LEFTUP, 0),
                (1, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
                (1, false) => (MOUSEEVENTF_MIDDLEUP, 0),
                (2, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
                (2, false) => (MOUSEEVENTF_RIGHTUP, 0),
                (n, true) => (MOUSEEVENTF_XDOWN, *n as i32 - 2),
                (n, false) => (MOUSEEVENTF_XUP, *n as i32 - 2),
            };
            mouse(flags, *x, *y, data)
        }
        Hand::Wheel { n } => mouse(MOUSEEVENTF_WHEEL, -1.0, -1.0, (n.clamp(-10.0, 10.0) * 120.0) as i32),
    };
    let Some(input) = input else { return false };
    // SAFETY: one INPUT of the size given.
    unsafe { SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) == 1 }
}

#[cfg(not(windows))]
pub fn act(_handle: isize, _hand: &Hand) -> bool {
    false
}

/// Brings the client to the front, also from a program that isn't in front itself.
#[cfg(windows)]
pub fn bring_forward(handle: isize) -> bool {
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::WindowsAndMessaging::{BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE};
    let hwnd = handle as _;
    // SAFETY: plain window calls; the two threads are joined only for the moment of the switch.
    unsafe {
        if GetForegroundWindow() == hwnd {
            return true;
        }
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        if SetForegroundWindow(hwnd) != 0 && GetForegroundWindow() == hwnd {
            return true;
        }
        let (me, front) = (GetCurrentThreadId(), GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut()));
        if front != 0 && front != me && AttachThreadInput(me, front, 1) != 0 {
            BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd);
            AttachThreadInput(me, front, 0);
        }
        GetForegroundWindow() == hwnd
    }
}

#[cfg(not(windows))]
pub fn bring_forward(_handle: isize) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_the_right_places() {
        assert_eq!(scan_code("KeyA"), Some((0x1E, false)));
        assert_eq!(scan_code("Digit0"), Some((0x0B, false)));
        assert_eq!(scan_code("Digit1"), Some((0x02, false)));
        assert_eq!(scan_code("F1"), Some((0x3B, false)));
        assert_eq!(scan_code("F10"), Some((0x44, false)));
        assert_eq!(scan_code("F12"), Some((0x58, false)));
        assert_eq!(scan_code("ArrowUp"), Some((0x48, true)));
        for not_ours in ["MetaLeft", "MetaRight", "PrintScreen", "F13", "Key", "KeyAA", "Digit12", ""] {
            assert_eq!(scan_code(not_ours), None, "{not_ours}");
        }
    }

    #[test]
    fn a_press_is_one_press_and_nothing_stays_down() {
        let key = |code: &str, down| Hand::Key { code: code.into(), down };
        let button = |b, down| Hand::Button { b, down, x: 0.5, y: 0.5 };
        let mut held = Held::default();
        assert!(held.note(&key("F1", true)));
        assert!(!held.note(&key("F1", true)), "a repeat isn't another press");
        assert!(!held.note(&key("F2", false)), "never was down");
        assert!(held.note(&button(0, true)) && !held.note(&button(0, true)) && !held.note(&button(9, true)));
        assert_eq!(held.let_go(), vec![key("F1", false), Hand::Button { b: 0, down: false, x: -1.0, y: -1.0 }]);
        assert!(held.let_go().is_empty());
    }

    #[test]
    fn spots_land_where_they_were_pointed_at() {
        // Two screens side by side, the client on the right one.
        let (client, desktop) = ((1920, 0, 1918, 1024), (0, 0, 3840, 2160));
        let back = |(x, y): (i32, i32)| ((x as f64 * 3840.0 / 65536.0) as i32, (y as f64 * 2160.0 / 65536.0) as i32);
        assert_eq!(back(on_desktop(0.0, 0.0, client, desktop)), (1920, 0));
        assert_eq!(back(on_desktop(1.0, 1.0, client, desktop)), (1920 + 1917, 1023));
        assert_eq!(back(on_desktop(0.5, 0.5, client, desktop)), (1920 + 959, 511));
        // A screen to the left of the main one has negative spots.
        let back = |(x, _): (i32, i32)| (x as f64 * 3840.0 / 65536.0) as i32 - 1920;
        assert_eq!(back(on_desktop(0.0, 0.0, (-1920, 0, 1000, 500), (-1920, 0, 3840, 1080))), -1920);
    }
}
