//! 7 Dec (Tsa: "make them drawn natively ... WebView2 is too weak to handle what we are trying to
//! do"): the client bars drawn by Peepshow itself, one plain Windows window per client, instead of
//! a web page each. Launching 15 clients made 15 web pages at once; with the memory full they
//! failed ("Class not registered", "Access is denied") and some bars never came.
//!
//! All the bars live on one thread of their own with its own message loop, so they draw and take
//! clicks even while the app's main thread is busy. What a click does runs on a short-lived thread
//! (never on the bars' thread, never waiting for the main thread). The bigger menus (⚙ and the
//! camera's) are one web page shared by every bar, made when first opened (clientbar.rs,
//! `open_bar_menu`).
//!
//! Where a bar goes and how big it is stays in clientbar.rs (`native_tick`); this file draws,
//! lays out the buttons and turns clicks into actions.

#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What a bar shows, set by clientbar.rs every look.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct View {
    /// Our title bar and a 1 px edge round the client (true), or the small bar (false).
    pub frame: bool,
    /// The title bar's height (physical px) in frame mode.
    pub top: i32,
    /// The ⋮⋮ grip (Floating clients only).
    pub grip: bool,
    /// "left", "center" or "right".
    pub corner: String,
    /// Shrunk to ›, ⚙ and ✕.
    pub mini: bool,
    /// Buttons shown besides ⚙: lock, move, camera, popout, minimize, close.
    pub buttons: Vec<String>,
    pub locked: bool,
    pub title: String,
    /// "spy", "ally", "public" or "".
    pub mark: String,
    /// The physical px per CSS px of the client's screen.
    pub scale: f64,
}

/// The things on a bar a click can hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Btn {
    Grip,
    Fold,
    Lock,
    Move,
    Cam,
    Watch,
    Pop,
    Gear,
    Min,
    Close,
    Title,
}

/// One laid-out thing: what, and its left edge and width (physical px).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    pub btn: Btn,
    pub x: i32,
    pub w: i32,
}

/// Sizes in CSS px, as the web bar had them (clientbar.html).
const PAD: f64 = 4.0;
const GAP: f64 = 2.0;
const MARK_W: f64 = 23.0;

fn px(css: f64, scale: f64) -> i32 {
    (css * scale).round() as i32
}

/// Where everything goes on a bar `width` px wide. The small bar's content is pushed to its
/// corner; in frame mode the title fills what the buttons leave.
pub fn layout(view: &View, width: i32, close_armed: bool) -> (Vec<Slot>, i32, i32) {
    let s = if view.scale > 0.0 { view.scale } else { 1.0 };
    let has = |b: &str| view.buttons.iter().any(|x| x == b);
    let close_w = if close_armed { 58.0 } else { 30.0 };
    let mut items: Vec<(Btn, f64)> = Vec::new();
    if view.frame {
        if has("lock") {
            items.push((Btn::Lock, 30.0));
        }
        if has("camera") {
            items.push((Btn::Cam, 30.0));
            items.push((Btn::Watch, 30.0));
        }
        if has("popout") {
            items.push((Btn::Pop, 30.0));
        }
        items.push((Btn::Gear, 30.0));
        if has("minimize") {
            items.push((Btn::Min, 30.0));
        }
        if has("close") {
            items.push((Btn::Close, close_w));
        }
        // Right-aligned with 2 px to spare; the title from 10 px (after the mark) to the buttons.
        let mut right = width - px(2.0, s);
        let mut out: Vec<Slot> = Vec::new();
        for (btn, w) in items.iter().rev() {
            let w = px(*w, s);
            right -= w;
            out.push(Slot { btn: *btn, x: right, w });
            right -= px(GAP, s);
        }
        out.reverse();
        let title_x = px(10.0, s) + if view.mark.is_empty() { 0 } else { px(MARK_W, s) };
        out.insert(0, Slot { btn: Btn::Title, x: title_x, w: (right - title_x).max(0) });
        return (out, 0, width);
    }
    if view.grip {
        items.push((Btn::Grip, 16.0));
    }
    items.push((Btn::Fold, 20.0));
    if !view.mini {
        if has("lock") {
            items.push((Btn::Lock, 30.0));
        }
        if has("move") {
            items.push((Btn::Move, 46.0));
        }
        if has("camera") {
            items.push((Btn::Cam, 30.0));
            items.push((Btn::Watch, 30.0));
        }
        if has("popout") {
            items.push((Btn::Pop, 30.0));
        }
    }
    items.push((Btn::Gear, 30.0));
    if !view.mini && has("minimize") {
        items.push((Btn::Min, 30.0));
    }
    if view.mini || has("close") {
        items.push((Btn::Close, close_w));
    }
    let mark = if view.mark.is_empty() { 0.0 } else { MARK_W };
    let total_css = PAD * 2.0 + mark + items.iter().map(|(_, w)| *w).sum::<f64>() + GAP * (items.len().saturating_sub(1)) as f64;
    let total = px(total_css, s).min(width.max(1));
    let left = match view.corner.as_str() {
        "left" => 0,
        "center" => ((width - total) / 2).max(0),
        _ => (width - total).max(0),
    };
    let mut x = left + px(PAD + mark, s);
    let mut out = Vec::new();
    for (btn, w) in items {
        let w = px(w, s);
        out.push(Slot { btn, x, w });
        x += w + px(GAP, s);
    }
    (out, left, total)
}

/// Which thing is under (x, y), if any.
pub fn hit(slots: &[Slot], x: i32, y: i32, bar_h: i32) -> Option<Btn> {
    if y < 0 || y >= bar_h {
        return None;
    }
    slots.iter().find(|s| x >= s.x && x < s.x + s.w).map(|s| s.btn)
}

/// A bar's live state on top of its view.
#[derive(Debug, Clone, Default)]
struct Bar {
    hwnd: isize,
    view: View,
    hover: Option<Btn>,
    close_armed: Option<Instant>,
    cam_armed: Option<Instant>,
    /// Recording (📹 red) and the cameras on (👁 white with a red pupil).
    rec: bool,
    watching: bool,
    /// The title flashes "locked" for a moment when it's clicked on a locked client.
    nudge_until: Option<Instant>,
    /// What the window's shape was last set for (content left, width, frame, height).
    shaped: Option<(i32, i32, bool, i32, i32)>,
    /// When Windows last refused to make this bar's window (tried again after a while, not on
    /// every look).
    failed: Option<Instant>,
}

/// How many times Windows refused to make a bar's window. After a few, clientbar.rs goes back
/// to the web bars by itself (8 Dec: on Tsa's PC every bar failed and was retried many times a
/// second, each retry also moving the login screens).
static FAILS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const GIVE_UP_AFTER: u32 = 3;
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// Whether the native bars can't be made on this PC (go back to the web bars).
pub fn broken() -> bool {
    FAILS.load(std::sync::atomic::Ordering::SeqCst) >= GIVE_UP_AFTER
}

/// Turned back on by hand (⚙): try making the bars again.
pub fn reset() {
    FAILS.store(0, std::sync::atomic::Ordering::SeqCst);
}

fn note_failed(name: &str) {
    FAILS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    with_bars(|b| {
        if let Some(bar) = b.get_mut(name) {
            bar.failed = Some(Instant::now());
        }
    });
}

static BARS: Mutex<Option<HashMap<String, Bar>>> = Mutex::new(None);

fn with_bars<T>(f: impl FnOnce(&mut HashMap<String, Bar>) -> T) -> T {
    let mut guard = BARS.lock().unwrap();
    f(guard.get_or_insert_with(HashMap::new))
}

/// The native bar of a client, once made.
pub fn hwnd_of(name: &str) -> Option<isize> {
    with_bars(|b| b.get(name).map(|bar| bar.hwnd).filter(|h| *h != 0))
}

/// One of our bars' windows, without waiting when the list is busy (freeze-watch: a main thread
/// that's stuck may be holding it): the last one seen then.
pub fn any_window() -> Option<isize> {
    static LAST: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
    if let Ok(guard) = BARS.try_lock() {
        let now = guard.as_ref().and_then(|b| b.values().map(|bar| bar.hwnd).find(|h| *h != 0)).unwrap_or(0);
        LAST.store(now, std::sync::atomic::Ordering::SeqCst);
    }
    Some(LAST.load(std::sync::atomic::Ordering::SeqCst)).filter(|h| *h != 0)
}

/// The clients with a native bar (made or on its way).
pub fn names() -> Vec<String> {
    with_bars(|b| b.keys().cloned().collect())
}

/// Ask for a bar for this client (made on the bars' thread; `hwnd_of` has it a moment later).
pub fn ensure(name: &str) {
    // (new, try making the window again)
    let (new, retry) = with_bars(|b| {
        if let Some(bar) = b.get_mut(name) {
            if bar.hwnd == 0 && bar.failed.is_some_and(|t| t.elapsed() >= RETRY_AFTER) && !broken() {
                bar.failed = None;
                return (false, true);
            }
            return (false, false);
        }
        b.insert(name.to_string(), Bar::default());
        (true, false)
    });
    if retry {
        imp::request(Cmd::Create(name.to_string()));
    }
    if new {
        imp::request(Cmd::Create(name.to_string()));
        let name = name.to_string();
        // The title (account, profile) and the Spy / Ally / Public mark come from slow reads
        // (a client's start-up line): found off every UI thread.
        std::thread::spawn(move || crate::clientbar::fill_native_title(&name));
    }
}

/// Close the bars of clients no longer wanted.
pub fn keep_only(wanted: &[String]) {
    let gone: Vec<(String, isize)> = with_bars(|b| {
        let gone: Vec<(String, isize)> = b.iter().filter(|(n, _)| !wanted.contains(n)).map(|(n, bar)| (n.clone(), bar.hwnd)).collect();
        for (n, _) in &gone {
            b.remove(n);
        }
        gone
    });
    for (_, hwnd) in gone {
        if hwnd != 0 {
            imp::request(Cmd::Destroy(hwnd));
        }
    }
}

/// Every native bar closed (switched back to the web bars).
pub fn close_all() {
    keep_only(&[]);
}

/// A new view from clientbar.rs: redrawn when it changed.
pub fn set_view(name: &str, view: View) {
    let changed = with_bars(|b| match b.get_mut(name) {
        Some(bar) if bar.view != view => {
            bar.view = view;
            Some(bar.hwnd)
        }
        _ => None,
    });
    if let Some(hwnd) = changed.filter(|h| *h != 0) {
        imp::redraw(hwnd, true);
    }
}

/// The title and mark found by `fill_native_title` (kept over later views from the tick).
static TITLES: Mutex<Option<HashMap<String, (String, String)>>> = Mutex::new(None);

pub fn set_title(name: &str, title: String, mark: String) {
    TITLES.lock().unwrap().get_or_insert_with(HashMap::new).insert(name.to_string(), (title, mark));
}

pub fn title_of(name: &str) -> Option<(String, String)> {
    TITLES.lock().unwrap().as_ref().and_then(|m| m.get(name).cloned())
}

/// Recording / cameras-on flags, every second or so from clientbar.rs's thread.
pub fn set_recording(recording: &[String], watching: &[String]) {
    let changed: Vec<isize> = with_bars(|b| {
        b.iter_mut()
            .filter_map(|(name, bar)| {
                let rec = recording.contains(name);
                let watching = watching.contains(name);
                (bar.rec != rec || bar.watching != watching).then(|| {
                    bar.rec = rec;
                    bar.watching = watching;
                    bar.hwnd
                })
            })
            .collect()
    });
    for hwnd in changed.into_iter().filter(|h| *h != 0) {
        imp::redraw(hwnd, false);
    }
}

enum Cmd {
    Create(String),
    Destroy(isize),
}

/// What a click asks for; run on a thread of its own by clientbar.rs.
#[derive(Debug, Clone)]
pub enum Action {
    Drag,
    MoveBar,
    Fold(bool),
    Lock(bool),
    CamToggle,
    CamMenu,
    Watch(i32, i32),
    Pop,
    Gear,
    Minimize,
    Close,
}

fn act(name: String, hwnd: isize, action: Action) {
    std::thread::spawn(move || crate::clientbar::native_action(&name, hwnd, action));
}

const ARMED_FOR: Duration = Duration::from_millis(2500);

#[cfg(windows)]
// A message name that isn't imported turns into a catch-all in a match: make that a build error.
#[deny(unreachable_patterns, unused_variables, non_snake_case)]
mod imp {
    use super::{act, hit, layout, with_bars, Action, Bar, Btn, Cmd, View, ARMED_FOR};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    static THREAD: AtomicU32 = AtomicU32::new(0);
    static QUEUE: Mutex<Vec<Cmd>> = Mutex::new(Vec::new());
    const WAKE: u32 = WM_APP + 41;
    /// Not in windows-sys' WindowsAndMessaging (it's in UI::Controls). 8 Dec: without this the
    /// match arm caught every message, WM_NCCREATE too, so Windows refused to make any bar.
    const WM_MOUSELEAVE: u32 = 0x02A3;
    const TICK: usize = 7;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    const fn rgb(r: u8, g: u8, b: u8) -> u32 {
        r as u32 | (g as u32) << 8 | (b as u32) << 16
    }

    pub fn request(cmd: Cmd) {
        QUEUE.lock().unwrap().push(cmd);
        start();
        let tid = THREAD.load(Ordering::SeqCst);
        if tid != 0 {
            // SAFETY: posts a message to our own bars thread's queue.
            unsafe { PostThreadMessageW(tid, WAKE, 0, 0) };
        }
    }

    pub fn redraw(hwnd: isize, reshape: bool) {
        let _ = reshape;
        // SAFETY: asks our own window to repaint (no wait).
        unsafe { InvalidateRect(hwnd as HWND, std::ptr::null(), 0) };
    }

    fn start() {
        static STARTED: std::sync::Once = std::sync::Once::new();
        STARTED.call_once(|| {
            let (tx, rx) = std::sync::mpsc::channel();
            let _ = std::thread::Builder::new().name("native-bars".into()).spawn(move || run(tx));
            let _ = rx.recv_timeout(Duration::from_secs(5));
        });
    }

    fn run(ready: std::sync::mpsc::Sender<()>) {
        let class = wide("DevilsPeepshowBar");
        // SAFETY: registers our window class and runs this thread's message loop for as long as
        // the program runs; the window procedure only touches our own windows.
        unsafe {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(proc_),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: GetModuleHandleW(std::ptr::null()),
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
                hIconSm: std::ptr::null_mut(),
            };
            if RegisterClassExW(&wc) == 0 {
                log::warn!("client bars: Windows wouldn't take the bar's window class (error {})", GetLastError());
            }
            // Make sure the thread has a message queue before anyone posts to it.
            let mut msg: MSG = std::mem::zeroed();
            PeekMessageW(&mut msg, std::ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
            THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
            let _ = ready.send(());
            drain(&class);
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                if msg.hwnd.is_null() && msg.message == WAKE {
                    drain(&class);
                    continue;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    fn drain(class: &[u16]) {
        let cmds: Vec<Cmd> = std::mem::take(&mut *QUEUE.lock().unwrap());
        for cmd in cmds {
            match cmd {
                Cmd::Create(name) => {
                    // Still wanted? (it may have been taken off while queued)
                    if !with_bars(|b| b.get(&name).is_some_and(|bar| bar.hwnd == 0 && bar.failed.is_none())) {
                        continue;
                    }
                    let title = wide(&format!("{name} · bar"));
                    // SAFETY: creates a hidden, never-activated tool window of our class.
                    let hwnd = unsafe {
                        CreateWindowExW(
                            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                            class.as_ptr(),
                            title.as_ptr(),
                            WS_POPUP,
                            0,
                            0,
                            300,
                            34,
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            GetModuleHandleW(std::ptr::null()),
                            std::ptr::null(),
                        )
                    } as isize;
                    if hwnd == 0 {
                        // SAFETY: reads this thread's last error, right after the failed call.
                        let error = unsafe { GetLastError() };
                        log::warn!("client bar for {name}: Windows wouldn't make its window (error {error})");
                        super::note_failed(&name);
                        continue;
                    }
                    // SAFETY: a repeating timer on our own new window.
                    unsafe { SetTimer(hwnd as HWND, TICK, 250, None) };
                    let kept = with_bars(|b| match b.get_mut(&name) {
                        Some(bar) => {
                            bar.hwnd = hwnd;
                            true
                        }
                        None => false,
                    });
                    if !kept {
                        // SAFETY: our own window, not wanted any more.
                        unsafe { DestroyWindow(hwnd as HWND) };
                    }
                }
                Cmd::Destroy(hwnd) => {
                    // SAFETY: our own window (made on this thread).
                    unsafe { DestroyWindow(hwnd as HWND) };
                }
            }
        }
    }

    fn name_of(hwnd: isize) -> Option<String> {
        with_bars(|b| b.iter().find(|(_, bar)| bar.hwnd == hwnd).map(|(n, _)| n.clone()))
    }

    fn bar_of(hwnd: isize) -> Option<(String, Bar)> {
        with_bars(|b| b.iter().find(|(_, bar)| bar.hwnd == hwnd).map(|(n, bar)| (n.clone(), bar.clone())))
    }

    fn size_of(hwnd: isize) -> (i32, i32) {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: fills a RECT for our own window.
        unsafe { GetClientRect(hwnd as HWND, &mut r) };
        (r.right - r.left, r.bottom - r.top)
    }

    fn bar_height(view: &View, h: i32) -> i32 {
        if view.frame {
            view.top
        } else {
            h
        }
    }

    unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let h = hwnd as isize;
        match msg {
            WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
            WM_ERASEBKGND => return 1,
            WM_PAINT => {
                paint(h);
                return 0;
            }
            WM_MOUSEMOVE => {
                let (x, y) = ((lparam & 0xffff) as i16 as i32, ((lparam >> 16) & 0xffff) as i16 as i32);
                let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                TrackMouseEvent(&mut tme);
                if let Some((name, bar)) = bar_of(h) {
                    let (w, hh) = size_of(h);
                    let (slots, _, _) = layout(&bar.view, w, bar.close_armed.is_some());
                    let over = hit(&slots, x, y, bar_height(&bar.view, hh));
                    if over != bar.hover {
                        with_bars(|b| {
                            if let Some(bar) = b.get_mut(&name) {
                                bar.hover = over;
                            }
                        });
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                }
                return 0;
            }
            WM_MOUSELEAVE => {
                if let Some(name) = name_of(h) {
                    with_bars(|b| {
                        if let Some(bar) = b.get_mut(&name) {
                            bar.hover = None;
                        }
                    });
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                return 0;
            }
            WM_SETCURSOR => {
                let cursor = match bar_of(h) {
                    Some((_, bar)) if matches!(bar.hover, Some(Btn::Move) | Some(Btn::Grip)) && !bar.view.locked => IDC_SIZEALL,
                    Some((_, bar)) if bar.hover.is_some() && bar.hover != Some(Btn::Title) => IDC_HAND,
                    _ => IDC_ARROW,
                };
                SetCursor(LoadCursorW(std::ptr::null_mut(), cursor));
                return 1;
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                let (x, y) = ((lparam & 0xffff) as i16 as i32, ((lparam >> 16) & 0xffff) as i16 as i32);
                click(h, x, y, msg == WM_RBUTTONDOWN);
                return 0;
            }
            WM_TIMER if wparam == TICK => {
                tick(h);
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    /// Armed ✕ / 📹 run out, the locked nudge ends, a recording blinks.
    fn tick(h: isize) {
        let Some((name, bar)) = bar_of(h) else { return };
        let now = Instant::now();
        let close_out = bar.close_armed.is_some_and(|t| now.duration_since(t) > ARMED_FOR);
        let cam_out = bar.cam_armed.is_some_and(|t| now.duration_since(t) > ARMED_FOR);
        let nudge_out = bar.nudge_until.is_some_and(|t| now > t);
        if close_out || cam_out || nudge_out {
            with_bars(|b| {
                if let Some(bar) = b.get_mut(&name) {
                    if close_out {
                        bar.close_armed = None;
                    }
                    if cam_out {
                        bar.cam_armed = None;
                    }
                    if nudge_out {
                        bar.nudge_until = None;
                    }
                }
            });
        }
        if close_out || cam_out || nudge_out || bar.rec || bar.watching {
            // SAFETY: our own window.
            unsafe { InvalidateRect(h as HWND, std::ptr::null(), 0) };
        }
    }

    fn click(h: isize, x: i32, y: i32, right: bool) {
        let Some((name, bar)) = bar_of(h) else { return };
        let (w, hh) = size_of(h);
        let (slots, _, _) = layout(&bar.view, w, bar.close_armed.is_some());
        let Some(btn) = hit(&slots, x, y, bar_height(&bar.view, hh)) else { return };
        let set = |f: &dyn Fn(&mut Bar)| {
            with_bars(|b| {
                if let Some(bar) = b.get_mut(&name) {
                    f(bar);
                }
            })
        };
        let screen = |sx: i32, sy: i32| {
            let mut p = POINT { x: sx, y: sy };
            // SAFETY: converts a point on our own window to screen pixels.
            unsafe { ClientToScreen(h as HWND, &mut p) };
            (p.x, p.y)
        };
        if right {
            if btn == Btn::Cam {
                act(name, h, Action::CamMenu);
            }
            return;
        }
        match btn {
            Btn::Title | Btn::Move => {
                if bar.view.locked {
                    set(&|b| b.nudge_until = Some(Instant::now() + Duration::from_millis(1500)));
                } else {
                    act(name, h, Action::Drag);
                }
            }
            Btn::Grip => act(name, h, Action::MoveBar),
            Btn::Fold => act(name, h, Action::Fold(!bar.view.mini)),
            Btn::Lock => act(name, h, Action::Lock(!bar.view.locked)),
            Btn::Cam => {
                if bar.cam_armed.is_some() {
                    set(&|b| b.cam_armed = None);
                    act(name, h, Action::CamToggle);
                } else {
                    set(&|b| b.cam_armed = Some(Instant::now()));
                }
            }
            Btn::Watch => {
                let slot = slots.iter().find(|s| s.btn == Btn::Watch).copied();
                let (sx, sy) = slot.map_or((0, 0), |s| screen(s.x, bar_height(&bar.view, hh) + 4));
                act(name, h, Action::Watch(sx, sy));
            }
            Btn::Pop => act(name, h, Action::Pop),
            Btn::Gear => act(name, h, Action::Gear),
            Btn::Min => act(name, h, Action::Minimize),
            Btn::Close => {
                if bar.close_armed.is_some() {
                    set(&|b| b.close_armed = None);
                    act(name, h, Action::Close);
                } else {
                    set(&|b| b.close_armed = Some(Instant::now()));
                }
            }
        }
        // SAFETY: our own window.
        unsafe { InvalidateRect(h as HWND, std::ptr::null(), 0) };
    }

    /// Segoe MDL2 Assets glyphs (Windows 10 and 11).
    fn glyph(btn: Btn, bar: &Bar) -> &'static str {
        match btn {
            Btn::Fold => {
                if bar.view.mini {
                    "\u{E76B}"
                } else {
                    "\u{E76C}"
                }
            }
            Btn::Lock => {
                if bar.view.locked {
                    "\u{E72E}"
                } else {
                    "\u{E785}"
                }
            }
            Btn::Move => "\u{E7C2}",
            Btn::Cam => "\u{E714}",
            Btn::Watch => "\u{E890}",
            Btn::Pop => "\u{E8A7}",
            Btn::Gear => "\u{E713}",
            Btn::Min => "\u{E921}",
            Btn::Close => "\u{E8BB}",
            Btn::Grip | Btn::Title => "",
        }
    }

    struct Gdi {
        dc: HDC,
    }

    impl Gdi {
        fn fill(&self, x: i32, y: i32, w: i32, h: i32, color: u32) {
            let r = RECT { left: x, top: y, right: x + w, bottom: y + h };
            // SAFETY: a brush made, used on our memory DC and deleted.
            unsafe {
                let brush = CreateSolidBrush(color);
                FillRect(self.dc, &r, brush);
                DeleteObject(brush as _);
            }
        }

        fn ellipse(&self, x: i32, y: i32, w: i32, h: i32, color: u32) {
            // SAFETY: a brush selected into our memory DC for one shape, then put back and deleted.
            unsafe {
                let brush = CreateSolidBrush(color);
                let old_brush = SelectObject(self.dc, brush as _);
                let old_pen = SelectObject(self.dc, GetStockObject(NULL_PEN));
                Ellipse(self.dc, x, y, x + w, y + h);
                SelectObject(self.dc, old_pen);
                SelectObject(self.dc, old_brush);
                DeleteObject(brush as _);
            }
        }

        fn text(&self, s: &str, font: HFONT, color: u32, x: i32, y: i32, w: i32, h: i32, center: bool) {
            let mut buf: Vec<u16> = s.encode_utf16().collect();
            let mut r = RECT { left: x, top: y, right: x + w, bottom: y + h };
            let format = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | if center { DT_CENTER } else { DT_LEFT | DT_END_ELLIPSIS };
            // SAFETY: draws text on our memory DC with a font we own.
            unsafe {
                let old = SelectObject(self.dc, font as _);
                SetTextColor(self.dc, color);
                SetBkMode(self.dc, TRANSPARENT as _);
                DrawTextW(self.dc, buf.as_mut_ptr(), buf.len() as i32, &mut r, format);
                SelectObject(self.dc, old);
            }
        }
    }

    fn font(px: i32, face: &str, bold: bool) -> HFONT {
        let face = wide(face);
        // SAFETY: makes a font (deleted by the caller).
        unsafe { CreateFontW(-px, 0, 0, 0, if bold { 600 } else { 400 }, 0, 0, 0, DEFAULT_CHARSET as _, 0, 0, CLEARTYPE_QUALITY as _, 0, face.as_ptr()) }
    }

    fn paint(h: isize) {
        let hwnd = h as HWND;
        // SAFETY: a standard WM_PAINT: begin, draw into a memory bitmap, copy it in, end. Every
        // GDI object made here is deleted before returning.
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let (w, hh) = size_of(h);
            if let Some((name, bar)) = bar_of(h).filter(|_| w > 0 && hh > 0) {
                let mem = CreateCompatibleDC(dc);
                let bmp = CreateCompatibleBitmap(dc, w, hh);
                let old_bmp = SelectObject(mem, bmp as _);
                draw(&Gdi { dc: mem }, &name, &bar, w, hh);
                BitBlt(dc, 0, 0, w, hh, mem, 0, 0, SRCCOPY);
                SelectObject(mem, old_bmp);
                DeleteObject(bmp as _);
                DeleteDC(mem);
                shape(h, &bar, w, hh);
            }
            EndPaint(hwnd, &ps);
        }
    }

    /// The window's shape: our title bar and a 1 px edge (frame mode), or just the small bar's
    /// content with rounded bottom corners.
    fn shape(h: isize, bar: &Bar, w: i32, hh: i32) {
        let (_, left, total) = layout(&bar.view, w, bar.close_armed.is_some());
        let key = (left, total, bar.view.frame, bar.view.top, hh);
        if bar.shaped == Some(key) {
            return;
        }
        let s = if bar.view.scale > 0.0 { bar.view.scale } else { 1.0 };
        // SAFETY: regions made, combined and handed to SetWindowRgn (which owns the final one).
        unsafe {
            let rgn = if bar.view.frame {
                let all = CreateRectRgn(0, 0, w, hh);
                let hole = CreateRectRgn(1, bar.view.top, w - 1, hh - 1);
                CombineRgn(all, all, hole, RGN_DIFF);
                DeleteObject(hole as _);
                all
            } else {
                let r = (18.0 * s).round() as i32;
                let round = CreateRoundRectRgn(left, -r, left + total + 1, hh + 1, r, r);
                let top = CreateRectRgn(left, 0, left + total, r.min(hh));
                CombineRgn(round, round, top, RGN_OR);
                DeleteObject(top as _);
                round
            };
            SetWindowRgn(h as HWND, rgn, 1);
        }
        let name = name_of(h);
        with_bars(|b| {
            if let Some(bar) = name.and_then(|n| b.get_mut(&n)) {
                bar.shaped = Some(key);
            }
        });
    }

    const BG: u32 = rgb(12, 12, 15);
    const TITLE_BG: u32 = rgb(23, 23, 28);
    const LINE: u32 = rgb(51, 51, 59);
    const EDGE: u32 = rgb(59, 59, 68);
    const HOVER: u32 = rgb(34, 34, 42);
    const MUTED: u32 = rgb(138, 138, 146);
    const TEXT: u32 = rgb(230, 230, 234);
    const TITLE_TEXT: u32 = rgb(201, 201, 208);
    const GOLD: u32 = rgb(255, 207, 90);
    const PURPLE: u32 = rgb(169, 112, 255);
    const BLUE: u32 = rgb(74, 163, 255);
    const GREEN: u32 = rgb(173, 255, 47);
    const RED: u32 = rgb(168, 24, 31);
    const RED_HI: u32 = rgb(214, 36, 44);
    const REC: u32 = rgb(255, 77, 77);
    const AMBER: u32 = rgb(255, 176, 32);

    fn draw(g: &Gdi, _name: &str, bar: &Bar, w: i32, hh: i32) {
        let v = &bar.view;
        let s = if v.scale > 0.0 { v.scale } else { 1.0 };
        let p = |css: f64| (css * s).round() as i32;
        let (slots, left, total) = layout(v, w, bar.close_armed.is_some());
        let bh = if v.frame { v.top } else { hh };
        if v.frame {
            g.fill(0, 0, w, hh, EDGE);
            g.fill(0, 0, w, bh, TITLE_BG);
            g.fill(0, 0, w, 1, EDGE);
            g.fill(0, 0, 1, bh, EDGE);
            g.fill(w - 1, 0, 1, bh, EDGE);
        } else {
            g.fill(0, 0, w, hh, BG);
            g.fill(left, 0, 1, hh, LINE);
            g.fill(left + total - 1, 0, 1, hh, LINE);
            g.fill(left, hh - 1, total, 1, LINE);
        }
        // The Spy / Ally / Public mark.
        let mark_x = if v.frame { p(10.0) } else { left + p(4.0) + p(6.0) };
        let mark_size = p(13.0);
        let mark_y = (bh - mark_size) / 2;
        let small = font(p(10.0), "Segoe UI", true);
        match v.mark.as_str() {
            "spy" => {
                g.fill(mark_x, mark_y, mark_size, mark_size, rgb(217, 54, 54));
                g.text("✕", small, rgb(255, 255, 255), mark_x, mark_y, mark_size, mark_size, true);
            }
            "ally" => g.ellipse(mark_x, mark_y, mark_size, mark_size, rgb(61, 139, 253)),
            "public" => g.ellipse(mark_x, mark_y, mark_size, mark_size, rgb(163, 112, 247)),
            _ => {}
        }
        let icons = font(p(15.0), "Segoe MDL2 Assets", false);
        let text = font(p(12.0), "Segoe UI", false);
        let blink_on = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0) / 700) % 2 == 0;
        let by = (bh - p(28.0)) / 2;
        for slot in &slots {
            let hovered = bar.hover == Some(slot.btn);
            match slot.btn {
                Btn::Title => {
                    let nudge = bar.nudge_until.is_some();
                    let t = if nudge { format!("{}   🔒 locked in place (⚙ to unlock)", v.title) } else { v.title.clone() };
                    g.text(&t, text, if nudge { GOLD } else { TITLE_TEXT }, slot.x, 0, slot.w, bh, false);
                }
                Btn::Grip => g.text("⋮⋮", text, if hovered { TEXT } else { rgb(85, 85, 94) }, slot.x, by, slot.w, p(28.0), true),
                btn => {
                    let armed_close = btn == Btn::Close && bar.close_armed.is_some();
                    let armed_cam = btn == Btn::Cam && bar.cam_armed.is_some();
                    let bg = if armed_close {
                        Some(RED_HI)
                    } else if hovered && btn == Btn::Close {
                        Some(RED)
                    } else if hovered {
                        Some(HOVER)
                    } else {
                        None
                    };
                    if let Some(bg) = bg {
                        g.fill(slot.x, by, slot.w, p(28.0), bg);
                    }
                    if armed_close {
                        g.text("Close?", small, rgb(255, 255, 255), slot.x, by, slot.w, p(28.0), true);
                        continue;
                    }
                    let color = match btn {
                        _ if hovered && btn == Btn::Close => rgb(255, 255, 255),
                        Btn::Lock if v.locked => GOLD,
                        Btn::Move if v.locked => rgb(60, 60, 66),
                        Btn::Move => GREEN,
                        Btn::Cam if armed_cam => AMBER,
                        Btn::Cam if bar.rec => {
                            if blink_on {
                                REC
                            } else {
                                rgb(140, 50, 50)
                            }
                        }
                        Btn::Cam => PURPLE,
                        Btn::Watch if bar.watching => rgb(255, 255, 255),
                        Btn::Watch => BLUE,
                        _ if hovered => TEXT,
                        _ => MUTED,
                    };
                    g.text(glyph(btn, bar), icons, color, slot.x, by, slot.w, p(28.0), true);
                    if btn == Btn::Watch && bar.watching && blink_on {
                        let d = p(6.0);
                        g.ellipse(slot.x + (slot.w - d) / 2, by + (p(28.0) - d) / 2, d, d, rgb(224, 24, 24));
                    }
                }
            }
        }
        // SAFETY: the fonts made above, no longer selected anywhere.
        unsafe {
            DeleteObject(small as _);
            DeleteObject(icons as _);
            DeleteObject(text as _);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Cmd;
    pub fn request(_cmd: Cmd) {}
    pub fn redraw(_hwnd: isize, _reshape: bool) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(buttons: &[&str]) -> View {
        View { corner: "right".into(), buttons: buttons.iter().map(|b| b.to_string()).collect(), scale: 1.0, ..Default::default() }
    }

    #[test]
    fn the_small_bar_sits_in_its_corner_with_gear_always_there() {
        let v = view(&["move", "close"]);
        let (slots, left, total) = layout(&v, 300, false);
        let kinds: Vec<Btn> = slots.iter().map(|s| s.btn).collect();
        assert_eq!(kinds, vec![Btn::Fold, Btn::Move, Btn::Gear, Btn::Close]);
        // 4 + 20 + 2 + 46 + 2 + 30 + 2 + 30 + 4
        assert_eq!(total, 140);
        assert_eq!(left, 160);
        assert_eq!(slots[0].x, 164);
        assert_eq!(hit(&slots, 165, 10, 34), Some(Btn::Fold));
        assert_eq!(hit(&slots, 299, 10, 34), None);
        assert_eq!(hit(&slots, 165, 40, 34), None);
    }

    #[test]
    fn shrunk_keeps_fold_gear_and_close() {
        let mut v = view(&["move", "camera", "minimize"]);
        v.mini = true;
        let kinds: Vec<Btn> = layout(&v, 300, false).0.iter().map(|s| s.btn).collect();
        assert_eq!(kinds, vec![Btn::Fold, Btn::Gear, Btn::Close]);
    }

    #[test]
    fn frame_mode_has_the_title_left_and_buttons_right() {
        let mut v = view(&["lock", "move", "camera", "close"]);
        v.frame = true;
        v.top = 31;
        let (slots, _, _) = layout(&v, 1920, false);
        let kinds: Vec<Btn> = slots.iter().map(|s| s.btn).collect();
        assert_eq!(kinds, vec![Btn::Title, Btn::Lock, Btn::Cam, Btn::Watch, Btn::Gear, Btn::Close]);
        let close = slots.last().unwrap();
        assert_eq!(close.x + close.w, 1918);
        assert_eq!(slots[0].x, 10);
        assert!(slots[0].w > 1500);
        // An armed ✕ is wider and pushes the rest left.
        let armed = layout(&v, 1920, true).0;
        assert_eq!(armed.last().unwrap().w, 58);
    }

    #[test]
    fn scale_and_corners() {
        let mut v = view(&["close"]);
        v.scale = 1.5;
        v.corner = "left".into();
        let (slots, left, _) = layout(&v, 450, false);
        assert_eq!(left, 0);
        assert_eq!(slots[0].x, 6);
        assert_eq!(slots[0].w, 30);
        v.corner = "center".into();
        let (_, left, total) = layout(&v, 450, false);
        assert_eq!(left, (450 - total) / 2);
    }
}
