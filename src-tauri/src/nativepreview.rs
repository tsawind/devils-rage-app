//! 8 Dec (Tsa: "the previews still freak out after a dozen or so … let's do it, we want to really
//! build this out to make it robust"): the previews' top layer drawn by Peepshow itself.
//!
//! A preview is two windows: underneath, Windows' own live thumbnail of the client (DWM, on the
//! graphics card: previewgpu.rs); on top, a see-through layer with the name, the marks, the stack
//! squares and the frame, which also takes the clicks. That layer was a WebView2 page per preview;
//! with the memory full during a big launch, WebView2 couldn't make new ones and they came up as
//! empty Windows frames. Here it's one layered window per preview (per-pixel alpha, composed by
//! DWM on the graphics card), all on one thread of their own with their own message loop, and
//! no web page at all.
//!
//! What the page did, this does: the name (login screens in gold, with the character Enter logs
//! into), the Spy / Ally / Public mark, the green frame round the client in front, the stack
//! squares (click to join or leave), the frame in a stack's colour when taken out of it, edit
//! mode (dashed frame, drag to move, every edge resizes, ✕ closes, the hint), hidden ones dimmed,
//! click-through (the squares still take clicks), the placing ghost, a click to bring the client
//! forward, a right-click for the menu, and the mouse coming onto it wakes its client.

#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// One stack square: its id, colour (0xRRGGBB) and state ("on", "off", "out").
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Square {
    pub id: String,
    pub color: u32,
    pub state: String,
}

/// What a preview shows, set by previews.rs.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub name: String,
    /// " · ⏎ Character" on a login screen.
    pub enter: String,
    pub login: bool,
    /// "spy", "ally", "public".
    pub mark: Option<String>,
    pub edit: bool,
    pub enabled: bool,
    pub click_through: bool,
    pub active: bool,
    pub stacks: Vec<Square>,
    pub msg: Option<String>,
    /// The placing ghost: the whole preview this see-through (1.0 = normal).
    pub ghost: f64,
}

impl Default for Look {
    fn default() -> Self {
        Look { name: String::new(), enter: String::new(), login: false, mark: None, edit: false, enabled: true, click_through: false, active: false, stacks: Vec::new(), msg: None, ghost: 1.0 }
    }
}

/// What happened on a preview (handled by previews.rs on a thread of its own).
#[derive(Debug, Clone)]
pub enum Event {
    /// Clicked: bring the client forward.
    Focus(String),
    /// Right-clicked: its menu, at the mouse.
    Menu(String),
    /// The mouse came onto it: wake its client.
    Hover(String),
    /// A stack square clicked: join (true) or leave that stack.
    Square(String, String, bool),
    /// Its ✕ (edit mode).
    Close(String),
    /// Moved or resized (edit mode), physical pixels.
    Placed(String, i32, i32, i32, i32),
}

// ---- Layout (plain, testable) -----------------------------------------------------------------

/// Sizes for a preview of `w` × `h` physical px at `scale` (1.0 = 96 dpi), as preview.html had.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geo {
    pub small: bool,
    pub font: i32,
    pub strip: i32,
    pub pad_x: i32,
    pub pad_y: i32,
    pub sq: i32,
    pub sq_gap: i32,
    pub sq_top: i32,
    pub close: i32,
    pub edge: i32,
    pub corner: i32,
    pub grip: i32,
}

pub fn geo(w: i32, h: i32, scale: f64) -> Geo {
    let s = |v: f64| (v * scale).round() as i32;
    let small = (w as f64) < 90.0 * scale || (h as f64) < 50.0 * scale;
    let font = if small { s(10.0) } else { s(12.0) };
    Geo {
        small,
        font,
        strip: if small { font + s(2.0) } else { font + s(9.0) },
        pad_x: if small { s(2.0) } else { s(8.0) },
        pad_y: if small { 0 } else { s(3.0) },
        sq: s(14.0),
        sq_gap: s(4.0),
        sq_top: s(2.0),
        close: s(18.0),
        edge: if small { s(3.0) } else { s(6.0) },
        corner: if small { s(5.0) } else { s(10.0) },
        grip: if small { s(7.0) } else { s(18.0) },
    }
}

/// The stack squares' rectangles (x, y, w, h), in the order of `look.stacks` (first on the right).
pub fn squares(look: &Look, w: i32, g: &Geo) -> Vec<(i32, i32, i32, i32)> {
    let right = w - (g.sq_gap) - if look.edit { g.close + g.sq_gap * 2 + g.sq_gap / 2 } else { 0 };
    (0..look.stacks.len()).map(|i| (right - g.sq - i as i32 * (g.sq + g.sq_gap), g.sq_top, g.sq, g.sq)).collect()
}

pub fn close_rect(w: i32, g: &Geo) -> (i32, i32, i32, i32) {
    (w - g.sq_gap - g.close, g.sq_top, g.close, g.close)
}

/// Where a point on the preview is, for clicks and Windows' move / resize.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit {
    Square(usize),
    Close,
    /// Windows' hit-test code for an edge or corner (HTLEFT … HTBOTTOMRIGHT).
    Edge(u32),
    /// The picture: click (locked) or drag to move (edit mode).
    Body,
}

fn inside(r: (i32, i32, i32, i32), x: i32, y: i32) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

pub fn hit(look: &Look, w: i32, h: i32, scale: f64, x: i32, y: i32) -> Hit {
    let g = geo(w, h, scale);
    if let Some(i) = squares(look, w, &g).iter().position(|r| inside(*r, x, y)) {
        return Hit::Square(i);
    }
    if !look.edit {
        return Hit::Body;
    }
    if inside(close_rect(w, &g), x, y) {
        return Hit::Close;
    }
    const LEFT: u32 = 10;
    const RIGHT: u32 = 11;
    const TOP: u32 = 12;
    const TOPLEFT: u32 = 13;
    const TOPRIGHT: u32 = 14;
    const BOTTOM: u32 = 15;
    const BOTTOMLEFT: u32 = 16;
    const BOTTOMRIGHT: u32 = 17;
    if x >= w - g.grip && y >= h - g.grip && (x - (w - g.grip)) + (y - (h - g.grip)) >= g.grip {
        return Hit::Edge(BOTTOMRIGHT);
    }
    let (l, r, t, b) = (x < g.corner, x >= w - g.corner, y < g.corner, y >= h - g.corner);
    if t && l {
        return Hit::Edge(TOPLEFT);
    }
    if t && r {
        return Hit::Edge(TOPRIGHT);
    }
    if b && l {
        return Hit::Edge(BOTTOMLEFT);
    }
    if b && r {
        return Hit::Edge(BOTTOMRIGHT);
    }
    if y < g.edge {
        return Hit::Edge(TOP);
    }
    if y >= h - g.edge {
        return Hit::Edge(BOTTOM);
    }
    if x < g.edge {
        return Hit::Edge(LEFT);
    }
    if x >= w - g.edge {
        return Hit::Edge(RIGHT);
    }
    Hit::Body
}

/// "#rrggbb" / "#rgb" → 0xRRGGBB.
pub fn parse_color(s: &str) -> Option<u32> {
    let hex = s.trim().trim_start_matches('#');
    match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok(),
        3 => {
            let v = u32::from_str_radix(hex, 16).ok()?;
            let (r, g, b) = ((v >> 8) & 0xf, (v >> 4) & 0xf, v & 0xf);
            Some((r * 17) << 16 | (g * 17) << 8 | b * 17)
        }
        _ => None,
    }
}

// ---- The picture in memory: premultiplied BGRA, top-down --------------------------------------

pub struct Canvas {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

impl Canvas {
    /// Everywhere a nearly invisible tint (alpha 1): Windows sends clicks only where a layered
    /// window isn't fully see-through.
    pub fn new(w: i32, h: i32) -> Canvas {
        Canvas { w, h, px: vec![0x0100_0000; (w.max(0) * h.max(0)) as usize] }
    }

    /// Paint `rgb` at coverage `a` (0–255) over the pixel at `i`.
    fn over(&mut self, i: usize, rgb: u32, a: u32) {
        if a == 0 {
            return;
        }
        let d = self.px[i];
        let inv = 255 - a;
        let ch = |shift: u32, src: u32| ((src * a + ((d >> shift) & 0xff) * inv + 127) / 255) & 0xff;
        let (r, g, b) = ((rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff);
        let na = (a * 255 + ((d >> 24) & 0xff) * inv + 127) / 255;
        self.px[i] = (na.min(255) << 24) | (ch(16, r) << 16) | (ch(8, g) << 8) | ch(0, b);
    }

    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32, a: u32) {
        let (x0, y0, x1, y1) = (x.max(0), y.max(0), (x + w).min(self.w), (y + h).min(self.h));
        for yy in y0..y1 {
            for xx in x0..x1 {
                self.over((yy * self.w + xx) as usize, rgb, a);
            }
        }
    }

    pub fn frame(&mut self, x: i32, y: i32, w: i32, h: i32, t: i32, rgb: u32, a: u32) {
        self.fill(x, y, w, t, rgb, a);
        self.fill(x, y + h - t, w, t, rgb, a);
        self.fill(x, y + t, t, h - 2 * t, rgb, a);
        self.fill(x + w - t, y + t, t, h - 2 * t, rgb, a);
    }

    /// A dashed frame (edit mode), `dash` on, `dash * 2 / 3` off.
    pub fn dashed(&mut self, t: i32, dash: i32, rgb: u32) {
        let (w, h) = (self.w, self.h);
        let step = dash + (dash * 2 / 3).max(1);
        let mut x = 0;
        while x < w {
            let len = dash.min(w - x);
            self.fill(x, 0, len, t, rgb, 255);
            self.fill(x, h - t, len, t, rgb, 255);
            x += step;
        }
        let mut y = 0;
        while y < h {
            let len = dash.min(h - y);
            self.fill(0, y, t, len, rgb, 255);
            self.fill(w - t, y, t, len, rgb, 255);
            y += step;
        }
    }

    /// The name strip: black fading from `top` alpha to nothing.
    pub fn fade_down(&mut self, height: i32, top: u32) {
        for y in 0..height.min(self.h) {
            let a = top * (height - y) as u32 / height.max(1) as u32;
            self.fill(0, y, self.w, 1, 0, a);
        }
    }

    pub fn circle(&mut self, x: i32, y: i32, d: i32, rgb: u32) {
        let r = d as f64 / 2.0;
        let (cx, cy) = (x as f64 + r, y as f64 + r);
        for yy in y..y + d {
            for xx in x..x + d {
                if xx < 0 || yy < 0 || xx >= self.w || yy >= self.h {
                    continue;
                }
                let dist = ((xx as f64 + 0.5 - cx).powi(2) + (yy as f64 + 0.5 - cy).powi(2)).sqrt();
                let cov = (r - dist + 0.5).clamp(0.0, 1.0);
                self.over((yy * self.w + xx) as usize, rgb, (cov * 255.0) as u32);
            }
        }
    }

    /// The resize grip: a triangle in the bottom-right corner.
    pub fn grip(&mut self, size: i32, rgb: u32) {
        for dy in 0..size {
            for dx in 0..size {
                if dx + dy >= size {
                    let (x, y) = (self.w - size + dx, self.h - size + dy);
                    if x >= 0 && y >= 0 {
                        self.over((y * self.w + x) as usize, rgb, 255);
                    }
                }
            }
        }
    }

    /// Text from a coverage mask (0–255 per pixel, `mw` wide), its top-left at (x, y).
    pub fn mask(&mut self, mask: &[u8], mw: i32, mh: i32, x: i32, y: i32, rgb: u32, alpha: u32) {
        for my in 0..mh {
            let yy = y + my;
            if yy < 0 || yy >= self.h {
                continue;
            }
            for mx in 0..mw {
                let xx = x + mx;
                if xx < 0 || xx >= self.w {
                    continue;
                }
                let c = mask[(my * mw + mx) as usize] as u32;
                if c > 0 {
                    self.over((yy * self.w + xx) as usize, rgb, c * alpha / 255);
                }
            }
        }
    }
}

// ---- State ----------------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Preview {
    hwnd: isize,
    look: Look,
    /// The mouse is over it (edit mode shows the ✕ and the hint).
    hover: bool,
    over_close: bool,
    /// Where the left button went down (screen px) and on what.
    down: Option<(i32, i32, Hit)>,
    hover_sent: Option<Instant>,
    /// WS_EX_TRANSPARENT set (click-through, and not over a square).
    through: bool,
    shown: bool,
}

static PREVIEWS: Mutex<Option<HashMap<String, Preview>>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut HashMap<String, Preview>) -> T) -> T {
    let mut guard = PREVIEWS.lock().unwrap();
    f(guard.get_or_insert_with(HashMap::new))
}

fn name_of(hwnd: isize) -> Option<String> {
    with(|p| p.iter().find(|(_, v)| v.hwnd == hwnd).map(|(n, _)| n.clone()))
}

fn emit(ev: Event) {
    std::thread::spawn(move || crate::previews::native_event(ev));
}

/// How often the mouse coming onto a preview wakes its client again while it stays there.
const HOVER_AGAIN: Duration = Duration::from_secs(10);

/// Open previews (names).
pub fn names() -> Vec<String> {
    with(|p| p.keys().cloned().collect())
}

pub fn hwnd_of(name: &str) -> Option<isize> {
    with(|p| p.get(name).map(|v| v.hwnd).filter(|h| *h != 0))
}

/// Make a preview at (x, y, w, h) physical px, hidden until `show`. Waits for the window (at most
/// 2 s); returns its handle.
pub fn open(name: &str, rect: (i32, i32, i32, i32), look: Look) -> Option<isize> {
    if let Some(h) = hwnd_of(name) {
        set_look(name, look);
        return Some(h);
    }
    with(|p| p.insert(name.to_string(), Preview { hwnd: 0, look, hover: false, over_close: false, down: None, hover_sent: None, through: false, shown: false }));
    let (tx, rx) = std::sync::mpsc::channel();
    imp::request(imp::Cmd::Create(name.to_string(), rect, tx));
    let hwnd = rx.recv_timeout(Duration::from_secs(2)).ok().flatten();
    if hwnd.is_none() {
        with(|p| p.remove(name));
    }
    hwnd
}

pub fn close(name: &str) {
    if let Some(v) = with(|p| p.remove(name)) {
        if v.hwnd != 0 {
            imp::request(imp::Cmd::Destroy(v.hwnd));
        }
    }
}

pub fn close_all() {
    for name in names() {
        close(&name);
    }
}

/// A new look: redrawn when it changed (and click-through set).
pub fn set_look(name: &str, look: Look) {
    let changed = with(|p| match p.get_mut(name) {
        Some(v) if v.look != look => {
            v.look = look;
            Some(v.hwnd)
        }
        _ => None,
    });
    if let Some(h) = changed.filter(|h| *h != 0) {
        imp::request(imp::Cmd::Redraw(h));
    }
}

pub fn look_of(name: &str) -> Option<Look> {
    with(|p| p.get(name).map(|v| v.look.clone()))
}

/// Change part of the look (active, ghost…) and redraw.
pub fn update(name: &str, f: impl FnOnce(&mut Look)) {
    if let Some(mut look) = look_of(name) {
        f(&mut look);
        set_look(name, look);
    }
}

pub fn show(name: &str, on: bool) {
    let h = with(|p| p.get_mut(name).map(|v| {
        v.shown = on;
        v.hwnd
    }));
    if let Some(h) = h.filter(|h| *h != 0) {
        imp::show(h, on);
    }
}

pub fn visible(name: &str) -> bool {
    hwnd_of(name).is_some_and(imp::visible)
}

/// Its spot on screen (x, y, w, h), physical px.
pub fn rect_of(name: &str) -> Option<(i32, i32, i32, i32)> {
    hwnd_of(name).and_then(imp::rect)
}

/// Back on top of everything (a see-through layer of ours was put over them).
pub fn raise_all() {
    for name in names() {
        if let Some(r) = rect_of(&name) {
            set_rect(&name, r.0, r.1, r.2, r.3);
        }
    }
}

pub fn set_rect(name: &str, x: i32, y: i32, w: i32, h: i32) {
    if let Some(hwnd) = hwnd_of(name) {
        imp::set_rect(hwnd, x, y, w.max(crate::previews::MIN_SIZE.0 as i32), h.max(crate::previews::MIN_SIZE.1 as i32));
    }
}

#[cfg(windows)]
mod imp {
    use super::{emit, hit, name_of, squares, with, Canvas, Event, Hit, Look, HOVER_AGAIN};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    pub enum Cmd {
        Create(String, (i32, i32, i32, i32), std::sync::mpsc::Sender<Option<isize>>),
        Destroy(isize),
        Redraw(isize),
    }

    static THREAD: AtomicU32 = AtomicU32::new(0);
    static QUEUE: Mutex<Vec<Cmd>> = Mutex::new(Vec::new());
    const WAKE: u32 = WM_APP + 42;
    const TICK: usize = 9;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn request(cmd: Cmd) {
        QUEUE.lock().unwrap().push(cmd);
        start();
        let tid = THREAD.load(Ordering::SeqCst);
        if tid != 0 {
            // SAFETY: posts a message to our own previews thread's queue.
            unsafe { PostThreadMessageW(tid, WAKE, 0, 0) };
        }
    }

    fn start() {
        static STARTED: std::sync::Once = std::sync::Once::new();
        STARTED.call_once(|| {
            let (tx, rx) = std::sync::mpsc::channel();
            let _ = std::thread::Builder::new().name("native-previews".into()).spawn(move || run(tx));
            let _ = rx.recv_timeout(Duration::from_secs(5));
        });
    }

    fn run(ready: std::sync::mpsc::Sender<()>) {
        let class = wide("DevilsPeepshowPreview");
        // SAFETY: registers our window class and runs this thread's message loop for as long as
        // the program runs; the window procedure only touches our own windows.
        unsafe {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(proc_),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: GetModuleHandleW(std::ptr::null()),
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_HAND),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
                hIconSm: std::ptr::null_mut(),
            };
            if RegisterClassExW(&wc) == 0 {
                log::warn!("native previews: Windows wouldn't take the window class (error {})", GetLastError());
            }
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
                Cmd::Create(name, (x, y, w, h), reply) => {
                    if !with(|p| p.get(&name).is_some_and(|v| v.hwnd == 0)) {
                        let _ = reply.send(None);
                        continue;
                    }
                    // Not "· preview" at the end: the web previews' leftover sweep goes by that.
                    let title = wide(&format!("{name} · drawn preview"));
                    // SAFETY: a hidden, never-activated, always-on-top layered tool window of ours.
                    let hwnd = unsafe {
                        CreateWindowExW(
                            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                            class.as_ptr(),
                            title.as_ptr(),
                            WS_POPUP,
                            x,
                            y,
                            w.max(12),
                            h.max(8),
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            GetModuleHandleW(std::ptr::null()),
                            std::ptr::null(),
                        )
                    } as isize;
                    if hwnd == 0 {
                        // SAFETY: this thread's last error, right after the failed call.
                        log::warn!("native preview for {name}: Windows wouldn't make its window (error {})", unsafe { GetLastError() });
                        let _ = reply.send(None);
                        continue;
                    }
                    with(|p| {
                        if let Some(v) = p.get_mut(&name) {
                            v.hwnd = hwnd;
                        }
                    });
                    // SAFETY: a repeating timer on our own new window (hover and click-through).
                    unsafe { SetTimer(hwnd as HWND, TICK, 100, None) };
                    paint(hwnd);
                    let _ = reply.send(Some(hwnd));
                }
                Cmd::Destroy(hwnd) => {
                    // SAFETY: our own window, made on this thread.
                    unsafe { DestroyWindow(hwnd as HWND) };
                }
                Cmd::Redraw(hwnd) => {
                    through(hwnd);
                    paint(hwnd);
                }
            }
        }
    }

    fn preview_of(hwnd: isize) -> Option<(String, super::Preview)> {
        with(|p| p.iter().find(|(_, v)| v.hwnd == hwnd).map(|(n, v)| (n.clone(), v.clone())))
    }

    pub fn show(hwnd: isize, on: bool) {
        // SAFETY: shows or hides our own window without activating it.
        unsafe { ShowWindow(hwnd as HWND, if on { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
    }

    pub fn visible(hwnd: isize) -> bool {
        // SAFETY: a plain query.
        unsafe { IsWindowVisible(hwnd as HWND) != 0 }
    }

    pub fn rect(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: fills a RECT for our window.
        (unsafe { GetWindowRect(hwnd as HWND, &mut r) } != 0).then_some((r.left, r.top, r.right - r.left, r.bottom - r.top))
    }

    pub fn set_rect(hwnd: isize, x: i32, y: i32, w: i32, h: i32) {
        // SAFETY: moves our own window (no activation; its thread repaints on WM_SIZE).
        unsafe { SetWindowPos(hwnd as HWND, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS) };
    }

    fn scale_of(hwnd: isize) -> f64 {
        // SAFETY: a plain query on our window.
        let dpi = unsafe { GetDpiForWindow(hwnd as HWND) };
        if dpi == 0 {
            1.0
        } else {
            dpi as f64 / 96.0
        }
    }

    fn size_of(hwnd: isize) -> (i32, i32) {
        rect(hwnd).map_or((0, 0), |r| (r.2, r.3))
    }

    fn cursor() -> (i32, i32) {
        let mut p = POINT { x: 0, y: 0 };
        // SAFETY: fills a POINT.
        unsafe { GetCursorPos(&mut p) };
        (p.x, p.y)
    }

    /// Click-through: WS_EX_TRANSPARENT, except while the mouse is over a stack square.
    fn through(hwnd: isize) {
        let Some((name, v)) = preview_of(hwnd) else { return };
        let want = v.look.click_through && !v.look.edit && {
            let (cx, cy) = cursor();
            let over_square = rect(hwnd).is_some_and(|r| matches!(hit(&v.look, r.2, r.3, scale_of(hwnd), cx - r.0, cy - r.1), Hit::Square(_)) && cx >= r.0 && cy >= r.1 && cx < r.0 + r.2 && cy < r.1 + r.3);
            !over_square
        };
        if want != v.through {
            // SAFETY: changes our own window's extended style.
            unsafe {
                let ex = GetWindowLongPtrW(hwnd as HWND, GWL_EXSTYLE) as u32;
                let ex = if want { ex | WS_EX_TRANSPARENT } else { ex & !WS_EX_TRANSPARENT };
                SetWindowLongPtrW(hwnd as HWND, GWL_EXSTYLE, ex as isize);
            }
            with(|p| {
                if let Some(v) = p.get_mut(&name) {
                    v.through = want;
                }
            });
        }
    }

    /// Every 100 ms: is the mouse over it (wake its client; edit mode shows ✕ and the hint), and
    /// click-through.
    fn tick(hwnd: isize) {
        through(hwnd);
        let Some((name, v)) = preview_of(hwnd) else { return };
        let (cx, cy) = cursor();
        let over = visible(hwnd) && rect(hwnd).is_some_and(|r| cx >= r.0 && cy >= r.1 && cx < r.0 + r.2 && cy < r.1 + r.3);
        let over_close = over && v.look.edit && rect(hwnd).is_some_and(|r| hit(&v.look, r.2, r.3, scale_of(hwnd), cx - r.0, cy - r.1) == Hit::Close);
        let wake = over && v.hover_sent.is_none_or(|t| (!v.hover && t.elapsed() > Duration::from_secs(2)) || t.elapsed() > HOVER_AGAIN);
        if over != v.hover || over_close != v.over_close || wake {
            with(|p| {
                if let Some(v) = p.get_mut(&name) {
                    v.hover = over;
                    v.over_close = over_close;
                    if wake {
                        v.hover_sent = Some(Instant::now());
                    }
                }
            });
            if wake {
                emit(Event::Hover(name.clone()));
            }
            if v.look.edit && (over != v.hover || over_close != v.over_close) {
                paint(hwnd);
            }
        }
    }

    unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let h = hwnd as isize;
        let at = |l: LPARAM| ((l & 0xffff) as i16 as i32, ((l >> 16) & 0xffff) as i16 as i32);
        match msg {
            WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
            WM_NCHITTEST => {
                let Some((_, v)) = preview_of(h) else { return HTCLIENT as LRESULT };
                let (sx, sy) = at(lparam);
                let Some(r) = rect(h) else { return HTCLIENT as LRESULT };
                return match hit(&v.look, r.2, r.3, scale_of(h), sx - r.0, sy - r.1) {
                    Hit::Edge(code) => code as LRESULT,
                    Hit::Body if v.look.edit => HTCAPTION as LRESULT,
                    _ => HTCLIENT as LRESULT,
                };
            }
            WM_SETCURSOR => {
                let code = (lparam & 0xffff) as u32;
                if code == HTCAPTION {
                    SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_SIZEALL));
                    return 1;
                }
            }
            WM_GETMINMAXINFO => {
                let info = lparam as *mut MINMAXINFO;
                if !info.is_null() {
                    (*info).ptMinTrackSize = POINT { x: 12, y: 8 };
                }
                return 0;
            }
            WM_SIZE => {
                paint(h);
                placed(h);
                return 0;
            }
            WM_MOVE => {
                placed(h);
                return 0;
            }
            WM_LBUTTONDOWN => {
                let (x, y) = at(lparam);
                if let Some((name, v)) = preview_of(h) {
                    let (w, hh) = size_of(h);
                    let what = hit(&v.look, w, hh, scale_of(h), x, y);
                    let (sx, sy) = cursor();
                    with(|p| {
                        if let Some(v) = p.get_mut(&name) {
                            v.down = Some((sx, sy, what));
                        }
                    });
                }
                return 0;
            }
            WM_LBUTTONUP => {
                let (x, y) = at(lparam);
                if let Some((name, v)) = preview_of(h) {
                    with(|p| {
                        if let Some(v) = p.get_mut(&name) {
                            v.down = None;
                        }
                    });
                    let (w, hh) = size_of(h);
                    let what = hit(&v.look, w, hh, scale_of(h), x, y);
                    let (sx, sy) = cursor();
                    let Some((dx, dy, was)) = v.down else { return 0 };
                    let moved = (sx - dx).abs() + (sy - dy).abs();
                    match (was, what) {
                        (Hit::Square(i), Hit::Square(j)) if i == j => {
                            if let Some(sq) = v.look.stacks.get(i) {
                                let on = sq.state != "on";
                                // Lit at once (the others in "on" go "off": one stack at a time).
                                let mut look = v.look.clone();
                                for (k, s) in look.stacks.iter_mut().enumerate() {
                                    if k == i {
                                        s.state = if on { "on".into() } else { "off".into() };
                                    } else if on && s.state == "on" {
                                        s.state = "off".into();
                                    }
                                }
                                super::set_look(&name, look);
                                emit(Event::Square(name, sq.id.clone(), on));
                            }
                        }
                        (Hit::Close, Hit::Close) => emit(Event::Close(name)),
                        (Hit::Body, Hit::Body) if moved < 5 && !v.look.edit => emit(Event::Focus(name)),
                        _ => {}
                    }
                }
                return 0;
            }
            WM_RBUTTONUP | WM_NCRBUTTONUP => {
                if let Some(name) = name_of(h) {
                    emit(Event::Menu(name));
                }
                return 0;
            }
            WM_NCRBUTTONDOWN => return 0,
            WM_TIMER if wparam == TICK => {
                tick(h);
                return 0;
            }
            WM_DPICHANGED => {
                paint(h);
                return 0;
            }
            WM_CLOSE => return 0,
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    /// Moved or resized by hand (edit mode): tell previews.rs where it is now.
    fn placed(hwnd: isize) {
        let Some((name, v)) = preview_of(hwnd) else { return };
        if !v.look.edit {
            return;
        }
        if let Some(r) = rect(hwnd) {
            emit(Event::Placed(name, r.0, r.1, r.2, r.3));
        }
    }

    // ---- Drawing ----

    /// Text drawn with GDI into a coverage mask (white on black, greyscale smoothing), as wide as
    /// it needs. (mask, width, height).
    fn text_mask(s: &str, px: i32, bold: bool) -> (Vec<u8>, i32, i32) {
        if s.is_empty() {
            return (Vec::new(), 0, 0);
        }
        let face = wide("Segoe UI");
        let text: Vec<u16> = s.encode_utf16().collect();
        // SAFETY: a memory DC, a DIB section and a font, all made and freed here; the bits are
        // read while the DIB is alive.
        unsafe {
            let screen = GetDC(std::ptr::null_mut());
            let dc = CreateCompatibleDC(screen);
            ReleaseDC(std::ptr::null_mut(), screen);
            let font = CreateFontW(-px, 0, 0, 0, if bold { 600 } else { 400 }, 0, 0, 0, DEFAULT_CHARSET as _, 0, 0, ANTIALIASED_QUALITY as _, 0, face.as_ptr());
            let old_font = SelectObject(dc, font as _);
            let mut size = SIZE { cx: 0, cy: 0 };
            GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32, &mut size);
            let (w, h) = (size.cx.max(1) + 2, size.cy.max(1) + 2);
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB as _,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [RGBQUAD { rgbBlue: 0, rgbGreen: 0, rgbRed: 0, rgbReserved: 0 }],
            };
            let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            let mut out = vec![0u8; (w * h) as usize];
            if !bmp.is_null() && !bits.is_null() {
                let old_bmp = SelectObject(dc, bmp as _);
                std::ptr::write_bytes(bits as *mut u8, 0, (w * h * 4) as usize);
                SetBkMode(dc, TRANSPARENT as _);
                SetTextColor(dc, 0x00ff_ffff);
                TextOutW(dc, 1, 1, text.as_ptr(), text.len() as i32);
                GdiFlush();
                let px = std::slice::from_raw_parts(bits as *const u32, (w * h) as usize);
                for (i, p) in px.iter().enumerate() {
                    let (r, g, b) = ((p >> 16) & 0xff, (p >> 8) & 0xff, p & 0xff);
                    out[i] = r.max(g).max(b) as u8;
                }
                SelectObject(dc, old_bmp);
                DeleteObject(bmp as _);
            }
            SelectObject(dc, old_font);
            DeleteObject(font as _);
            DeleteDC(dc);
            (out, w, h)
        }
    }

    /// Text with a soft black shadow under it (as the page's text-shadow).
    fn text(c: &mut Canvas, s: &str, px: i32, bold: bool, x: i32, y: i32, rgb: u32) -> i32 {
        let (m, w, h) = text_mask(s, px, bold);
        c.mask(&m, w, h, x, y + 1, 0, 200);
        c.mask(&m, w, h, x, y, rgb, 255);
        w - 2
    }

    fn width_of(s: &str, px: i32, bold: bool) -> i32 {
        text_mask(s, px, bold).1 - 2
    }

    /// `s` cut to fit `room` px, with "…".
    fn fit(s: &str, px: i32, bold: bool, room: i32) -> String {
        if width_of(s, px, bold) <= room {
            return s.to_string();
        }
        let chars: Vec<char> = s.chars().collect();
        let (mut lo, mut hi) = (0usize, chars.len());
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            let t: String = chars[..mid].iter().collect::<String>() + "…";
            if width_of(&t, px, bold) <= room {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        chars[..lo].iter().collect::<String>() + "…"
    }

    fn draw(look: &Look, w: i32, h: i32, scale: f64, hover: bool, over_close: bool) -> Canvas {
        let mut c = Canvas::new(w, h);
        let g = super::geo(w, h, scale);
        let s = |v: f64| (v * scale).round() as i32;
        // The name strip.
        c.fade_down(g.strip + s(4.0), 204);
        let sq_rects = squares(look, w, &g);
        let right_used = sq_rects.last().map_or(s(24.0), |r| w - r.0 + s(4.0)).max(s(24.0));
        let mut x = g.pad_x;
        let y = g.pad_y;
        if let Some(mark) = look.mark.as_deref() {
            let d = s(13.0).min(g.font + s(1.0));
            let my = y + (g.font + s(4.0) - d) / 2;
            match mark {
                "spy" => {
                    c.fill(x, my, d, d, 0xd93636, 255);
                    let (m, mw, mh) = text_mask("✕", s(9.0), true);
                    c.mask(&m, mw, mh, x + (d - mw) / 2, my + (d - mh) / 2, 0xffffff, 255);
                }
                "ally" => c.circle(x, my, d, 0x3d8bfd),
                "public" => c.circle(x, my, d, 0xa370f7),
                _ => {}
            }
            x += d + s(5.0);
        }
        let room = (w - x - right_used).max(0);
        let name_color = if look.login { 0xf0c040 } else { 0xeeeeee };
        let name = fit(&look.name, g.font, true, room);
        let used = text(&mut c, &name, g.font, true, x, y, name_color);
        if !look.enter.is_empty() && name == look.name {
            let rest = fit(&look.enter, g.font, false, (room - used).max(0));
            if !rest.is_empty() && rest != "…" {
                text(&mut c, &rest, g.font, false, x + used, y, 0xe6e6ea);
            }
        }
        // The stack squares: lit = cycled in it, outline = switched off in it, faint = not in it.
        for (sq, r) in look.stacks.iter().zip(&sq_rects) {
            let t = s(2.0).max(1);
            match sq.state.as_str() {
                "on" => {
                    c.fill(r.0, r.1, r.2, r.3, sq.color, 255);
                    c.frame(r.0 + t, r.1 + t, r.2 - 2 * t, r.3 - 2 * t, t, 0, 255);
                    c.frame(r.0, r.1, r.2, r.3, t, sq.color, 255);
                }
                "off" => {
                    c.fill(r.0, r.1, r.2, r.3, 0, 150);
                    c.frame(r.0, r.1, r.2, r.3, t, sq.color, 255);
                }
                _ => c.frame(r.0, r.1, r.2, r.3, t, sq.color, 90),
            }
        }
        // The frame.
        let off_stack = look.stacks.iter().find(|q| q.state == "off").filter(|_| !look.stacks.iter().any(|q| q.state == "on"));
        if look.edit {
            c.dashed(s(2.0).max(1), s(6.0).max(3), if look.click_through { 0x3a6ea8 } else { 0xf0c040 });
        } else if let Some(off) = off_stack {
            c.frame(0, 0, w, h, s(3.0).max(2), off.color, 255);
            if look.active {
                c.frame(s(3.0).max(2), s(3.0).max(2), w - 2 * s(3.0).max(2), h - 2 * s(3.0).max(2), s(3.0).max(2), 0xadff2f, 255);
            }
        } else if look.active {
            c.frame(0, 0, w, h, s(3.0).max(2), 0xadff2f, 255);
        } else {
            c.frame(0, 0, w, h, 1, 0, 102);
        }
        // Edit mode: the grip, the ✕ and the hint while the mouse is on it; hidden ones say so.
        if look.edit {
            c.grip(g.grip, 0xf0c040);
            if hover {
                let r = super::close_rect(w, &g);
                c.fill(r.0, r.1, r.2, r.3, if over_close { 0xa8181f } else { 0 }, if over_close { 255 } else { 136 });
                let (m, mw, mh) = text_mask("✕", s(11.0), false);
                c.mask(&m, mw, mh, r.0 + (r.2 - mw) / 2, r.1 + (r.3 - mh) / 2, if over_close { 0xffffff } else { 0xcccccc }, 255);
                let hint = "right-click for settings";
                let hw = width_of(hint, s(10.0), false);
                if hw < w - s(8.0) {
                    text(&mut c, hint, s(10.0), false, (w - hw) / 2, h - s(3.0) - s(14.0), 0xf0c040);
                }
            }
            if !look.enabled {
                let t = fit("Hidden (right-click → Shown to keep it)", g.font, false, w - s(8.0));
                let tw = width_of(&t, g.font, false);
                text(&mut c, &t, g.font, false, (w - tw) / 2, h * 2 / 5, 0xdddddd);
            }
        }
        if let Some(msg) = look.msg.as_deref() {
            let t = fit(msg, g.font, false, w - s(16.0));
            let tw = width_of(&t, g.font, false);
            text(&mut c, &t, g.font, false, (w - tw) / 2, (h - g.font) / 2, 0xc98a5a);
        }
        c
    }

    fn paint(hwnd: isize) {
        let Some((_, v)) = preview_of(hwnd) else { return };
        let (w, h) = size_of(hwnd);
        if w <= 0 || h <= 0 {
            return;
        }
        let canvas = draw(&v.look, w, h, scale_of(hwnd), v.hover, v.over_close);
        // SAFETY: the canvas copied into a DIB section on a memory DC and handed to
        // UpdateLayeredWindow (per-pixel alpha); everything made here is freed here.
        unsafe {
            let screen = GetDC(std::ptr::null_mut());
            let dc = CreateCompatibleDC(screen);
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB as _,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [RGBQUAD { rgbBlue: 0, rgbGreen: 0, rgbRed: 0, rgbReserved: 0 }],
            };
            let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if !bmp.is_null() && !bits.is_null() {
                std::ptr::copy_nonoverlapping(canvas.px.as_ptr(), bits as *mut u32, canvas.px.len());
                let old = SelectObject(dc, bmp as _);
                let size = SIZE { cx: w, cy: h };
                let src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: (v.look.ghost.clamp(0.0, 1.0) * 255.0).round() as u8, AlphaFormat: AC_SRC_ALPHA as u8 };
                UpdateLayeredWindow(hwnd as HWND, screen, std::ptr::null(), &size, dc, &src, 0, &blend, ULW_ALPHA);
                SelectObject(dc, old);
                DeleteObject(bmp as _);
            }
            DeleteDC(dc);
            ReleaseDC(std::ptr::null_mut(), screen);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub enum Cmd {
        Create(String, (i32, i32, i32, i32), std::sync::mpsc::Sender<Option<isize>>),
        Destroy(isize),
        Redraw(isize),
    }
    pub fn request(cmd: Cmd) {
        if let Cmd::Create(_, _, reply) = cmd {
            let _ = reply.send(None);
        }
    }
    pub fn show(_hwnd: isize, _on: bool) {}
    pub fn visible(_hwnd: isize) -> bool {
        false
    }
    pub fn rect(_hwnd: isize) -> Option<(i32, i32, i32, i32)> {
        None
    }
    pub fn set_rect(_hwnd: isize, _x: i32, _y: i32, _w: i32, _h: i32) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(stacks: usize, edit: bool) -> Look {
        Look { name: "Tsawind".into(), edit, stacks: (0..stacks).map(|i| Square { id: i.to_string(), color: 0xff0000, state: "out".into() }).collect(), ..Default::default() }
    }

    #[test]
    fn squares_sit_top_right_first_one_rightmost() {
        let l = look(2, false);
        let g = geo(320, 180, 1.0);
        let r = squares(&l, 320, &g);
        assert_eq!(r[0], (320 - 4 - 14, 2, 14, 14));
        assert_eq!(r[1], (320 - 4 - 14 - 18, 2, 14, 14));
        // Edit mode: left of the ✕.
        let r = squares(&look(1, true), 320, &g);
        assert!(r[0].0 + r[0].2 <= close_rect(320, &g).0);
    }

    #[test]
    fn clicks_land_on_squares_edges_and_the_picture() {
        let l = look(1, false);
        assert_eq!(hit(&l, 320, 180, 1.0, 305, 8), Hit::Square(0));
        assert_eq!(hit(&l, 320, 180, 1.0, 2, 2), Hit::Body);
        let e = look(0, true);
        assert_eq!(hit(&e, 320, 180, 1.0, 2, 2), Hit::Edge(13));
        assert_eq!(hit(&e, 320, 180, 1.0, 160, 1), Hit::Edge(12));
        assert_eq!(hit(&e, 320, 180, 1.0, 318, 178), Hit::Edge(17));
        assert_eq!(hit(&e, 320, 180, 1.0, 160, 90), Hit::Body);
        assert_eq!(hit(&e, 320, 180, 1.0, 305, 8), Hit::Close);
    }

    #[test]
    fn small_previews_get_thin_edges() {
        let g = geo(80, 45, 1.0);
        assert!(g.small);
        assert_eq!(g.edge, 3);
        assert_eq!(g.font, 10);
    }

    #[test]
    fn colours_parse() {
        assert_eq!(parse_color("#ff8c1a"), Some(0xff8c1a));
        assert_eq!(parse_color("#fff"), Some(0xffffff));
        assert_eq!(parse_color("red"), None);
    }

    #[test]
    fn painting_is_premultiplied() {
        let mut c = Canvas::new(2, 1);
        // Clicks still land: alpha 1 everywhere.
        assert_eq!(c.px[0] >> 24, 1);
        c.fill(0, 0, 1, 1, 0xff0000, 255);
        assert_eq!(c.px[0], 0xffff_0000);
        c.fill(1, 0, 1, 1, 0xff0000, 128);
        let p = c.px[1];
        let (a, r) = (p >> 24, (p >> 16) & 0xff);
        assert!(r <= a, "premultiplied: colour never above alpha ({r} > {a})");
    }
}
