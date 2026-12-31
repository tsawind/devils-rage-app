//! Patch 74: the client bar. A slim bar of ours laid over the top of an EVE client (Fixed Window
//! mode first: no title bar, so Windows can't resize it by accident): 🔒 lock / unlock, ✥ drag to
//! move the whole client at its exact size (let go near a monitor corner, edge or middle line and
//! it snaps there, never resized), 📹 snapshot / video of this client, ⚙ this client's spot,
//! profile and launch groups, — minimise, ✕ close.
//!
//! Like Arrange, this only moves, minimises or closes the game's window the way its title bar
//! would; nothing inside the game is clicked or typed. The drag follows the mouse by reading where
//! the pointer is while its button is held.
//!
//! The bar shows only while its client is the window you'd see at that spot (a stack shows the
//! bar of the client in front; another app on top hides it).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, LogicalSize, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder};

use crate::clientwindows::Spot;

const PREFIX: &str = "clientbar-";
/// The bar's size in logical pixels (menus make it taller while open).
const BAR_W: f64 = 300.0;
/// A shrunk bar: just ‹, ⚙ and ✕.
const BAR_MINI_W: f64 = 100.0;
const BAR_H: f64 = 34.0;
/// How close (physical pixels) a dropped client must be to a line to snap to it.
const SNAP: i32 = 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BarSettings {
    /// Every logged-in client gets a bar (like previews), except those in `off`.
    #[serde(default = "yes")]
    pub every: bool,
    #[serde(default)]
    pub off: BTreeSet<String>,
    /// When `every` is off: only these clients get a bar.
    #[serde(default)]
    pub clients: BTreeSet<String>,
    /// Fixed Window clients that keep the small floating bar instead of our title bar.
    #[serde(default)]
    pub floating: BTreeSet<String>,
    /// Small bars dragged to a spot of their own: name -> offset from the client's top-left (px).
    #[serde(default)]
    pub offsets: std::collections::BTreeMap<String, (i32, i32)>,
    /// Bars shrunk (›) to just ⚙ and ✕.
    #[serde(default)]
    pub mini: BTreeSet<String>,
    /// 21 Nov: clients that open without Windows' frame (Devil's frame or floating), taken off
    /// live by us when they open in EVE's Window mode.
    #[serde(default)]
    pub bare: BTreeSet<String>,
    /// 1 Dec: clients locked in place (⚙ → Lock), kept across restarts; "profile:PI1" locks every
    /// client started with that launch group's profile (Tsa: the default setup is locked).
    #[serde(default)]
    pub locked: BTreeSet<String>,
    /// 1 Dec: launch-group profiles ("profile:PI1") switched back to Windows' frame on purpose.
    /// Every other launch-group profile opens with our title bar, login screens included.
    #[serde(default)]
    pub framed: BTreeSet<String>,
    /// 29 Dec (Tsa: "our fixed taskbar really is the best and should be default", and a switch for
    /// Windows' own): every client opens with our title bar, unless it or its profile is in
    /// `framed`. Off: they all keep Windows'.
    #[serde(default = "yes")]
    pub ours: bool,
    /// 31 Dec (Tsa: "don't delete the regular windows bar in that mode, but ours is just over top,
    /// for when our app breaks people can still move their windows"): Windows' title bar stays on
    /// the client under ours, without its resizing edges and ☐. Floating clients have neither.
    #[serde(default = "yes")]
    pub keep_windows: bool,
    /// "right" (default), "center" or "left" (past EVE's Neocom).
    #[serde(default = "default_corner")]
    pub corner: String,
    /// Which buttons the bar shows besides ⚙ (and › on the small bar): lock, move, camera,
    /// minimize, close. Default move and close (Tsa, 17 Nov); the rest live in ⚙.
    #[serde(default = "default_buttons")]
    pub buttons: Vec<String>,
    #[serde(default)]
    pub version: u32,
    /// 7 Dec: bars drawn by the program itself (nativebar.rs) instead of a web page each.
    #[serde(default = "yes")]
    pub native: bool,
}

fn yes() -> bool {
    true
}

fn default_corner() -> String {
    "right".into()
}

pub const BUTTONS: &[&str] = &["lock", "move", "camera", "popout", "minimize", "close"];

fn default_buttons() -> Vec<String> {
    vec!["move".into(), "close".into()]
}

/// The small bar's width for the buttons shown (logical px): ⋮⋮, ›, ⚙, the buttons, gaps, padding.
pub fn bar_width(buttons: &[String]) -> f64 {
    // 30 Nov: "camera" is two buttons now (📹 and 👁 Watch).
    let each: f64 = buttons.iter().map(|b| match b.as_str() { "move" => 46.0, "camera" => 60.0, _ => 30.0 }).sum();
    12.0 + 16.0 + 20.0 + 30.0 + each + 2.0 * (buttons.len() as f64 + 3.0)
}

impl Default for BarSettings {
    fn default() -> Self {
        Self { every: true, off: BTreeSet::new(), clients: BTreeSet::new(), floating: BTreeSet::new(), offsets: Default::default(), mini: BTreeSet::new(), bare: BTreeSet::new(), locked: BTreeSet::new(), framed: BTreeSet::new(), ours: true, keep_windows: true, corner: default_corner(), buttons: default_buttons(), version: 1, native: true }
    }
}

impl BarSettings {
    /// Whether this client gets a bar (login screens never do).
    pub fn wants(&self, name: &str) -> bool {
        // Login screens ("Login 2") get one too when every client does (Tsa, 17 Nov); their name
        // changes at login, so they can't be picked one by one.
        if name.starts_with("Login ") {
            return self.every;
        }
        crate::clientwindows::keeps_a_spot(name) && if self.every { !self.off.contains(name) } else { self.clients.contains(name) }
    }

    /// Settings from dev.189 (one client, bar on the left) move to every client, bar top right.
    fn upgrade(mut self) -> Self {
        if self.version < 1 {
            self.every = true;
            self.corner = default_corner();
            self.version = 1;
        }
        self
    }
}

static SETTINGS: Mutex<Option<BarSettings>> = Mutex::new(None);
/// Clients locked in place from ⚙ (their bar can't move them). Unlocked by default.
static LOCKED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// Bars with a menu open: label -> height (logical).
static TALL: Mutex<Option<HashMap<String, f64>>> = Mutex::new(None);
static DRAGGING: Mutex<Option<String>> = Mutex::new(None);
/// The bar (label) being dragged to a spot of its own.
static BAR_MOVING: Mutex<Option<String>> = Mutex::new(None);

fn path(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_config_dir().ok().map(|dir| dir.join("client-bars.json"))
}

fn settings(app: &AppHandle) -> BarSettings {
    let mut guard = SETTINGS.lock().unwrap();
    if guard.is_none() {
        *guard = Some(path(app).and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str::<BarSettings>(&t).ok()).map(BarSettings::upgrade).unwrap_or_default());
    }
    guard.clone().unwrap_or_default()
}

fn change(app: &AppHandle, f: impl FnOnce(&mut BarSettings)) {
    let mut now = settings(app);
    f(&mut now);
    if let Some(p) = path(app) {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, serde_json::to_string_pretty(&now).unwrap_or_default());
    }
    *SETTINGS.lock().unwrap() = Some(now);
}

/// Whether Lock windows should leave this client alone right now (it's being dragged by its bar).
pub fn unlocked(name: &str) -> bool {
    DRAGGING.lock().unwrap().as_deref() == Some(name)
}

fn locked(name: &str) -> bool {
    let profile_key = handle_of(name).and_then(crate::startline::known_profile_of_window).flatten().map(|p| format!("profile:{p}"));
    let guard = LOCKED.lock().unwrap();
    let Some(set) = guard.as_ref() else { return false };
    set.contains(name) || profile_key.is_some_and(|k| set.contains(&k))
}

/// The saved locks into memory, once.
fn load_locked(app: &AppHandle) {
    let mut guard = LOCKED.lock().unwrap();
    if guard.is_none() {
        *guard = Some(settings(app).locked.into_iter().collect());
    }
}

pub fn label_for(name: &str) -> String {
    format!("{PREFIX}{}", crate::shared::window_slug(name))
}

pub(crate) fn handle_of(name: &str) -> Option<isize> {
    crate::clipboard::open_clients().into_iter().find(|(n, _)| n == name).map(|(_, h)| h)
}

/// The game's picture on screen (None when the client is minimised).
pub(crate) fn picture_on_screen(handle: isize) -> Option<Spot> {
    win::client_on_screen(handle)
}

/// A window with no title bar covering its whole screen.
pub fn covers_screen(captioned: bool, window: Spot, screen: Spot) -> bool {
    !captioned && window.x <= screen.x && window.y <= screen.y && window.x + window.w >= screen.x + screen.w && window.y + window.h >= screen.y + screen.h
}

/// 8 Dec (Tsa: "Peepshow kept pushing me out of the game in fullscreen"): a client in EVE's
/// Fullscreen (or a Fixed Window the size of its screen). Anything of ours drawn over it, or a
/// move, drops it back to the desktop, so the app leaves it alone: no bar, no spot, no previews
/// on its screen while it's in front.
pub fn is_fullscreen(handle: isize) -> bool {
    let Some(window) = win::window_rect(handle) else { return false };
    if win::captioned(handle) {
        return false;
    }
    // 8 Dec (Tsa: fullscreen "really freaked out", Fixed Window at 3840×2160 "really good"): its
    // profile decides when it's known. A screen-sized Fixed Window is an ordinary window (bars and
    // previews over it are fine); EVE's Fullscreen is left alone even when it isn't filling its
    // screen (one moved before it went fullscreen).
    match crate::startline::known_profile_of_window(handle).flatten().and_then(|p| profile_window_mode(&p)) {
        Some(mode) => mode == 0,
        None => win::screen_of(window).is_some_and(|screen| covers_screen(false, window, screen)),
    }
}

/// A profile's display mode (`WindowMode` in its core_public__.yaml: 0 Fullscreen, 1 Window
/// mode, 2 Fixed Window), read again at most every 5 s (the bars ask on every look).
pub fn profile_window_mode(profile: &str) -> Option<i64> {
    static READ: Mutex<Option<HashMap<String, (Option<i64>, Instant)>>> = Mutex::new(None);
    if let Some((mode, at)) = READ.lock().unwrap().as_ref().and_then(|m| m.get(profile).copied()) {
        if at.elapsed() < Duration::from_secs(5) {
            return mode;
        }
    }
    let mode = crate::profiles::root()
        .ok()
        .and_then(|root| std::fs::read_to_string(root.join(format!("settings_{profile}")).join("core_public__.yaml")).ok())
        .and_then(|text| crate::setups::device_value(&text, "WindowMode").and_then(|v| v.parse().ok()));
    READ.lock().unwrap().get_or_insert_with(HashMap::new).insert(profile.to_string(), (mode, Instant::now()));
    mode
}

/// 8 Dec (Tsa: Test03 and Test08 at Fixed Window 3840×2160 were moved into Login 2's and
/// Login 6's quarter-screen stack spots at the login screen, half off the screen): a client as
/// big as its screen has one place, its own screen. It's never moved into a spot, and where it
/// sits is never learnt as a spot (that would take over its account's normal stack spot).
pub fn screen_sized(handle: isize) -> bool {
    let Some(window) = win::window_rect(handle) else { return false };
    win::screen_of(window).is_some_and(|screen| window.w >= screen.w && window.h >= screen.h)
}

/// Whether a profile is set to EVE's Fullscreen.
pub fn profile_fullscreen(profile: &str) -> bool {
    profile_window_mode(profile) == Some(0)
}

/// Where the bar goes over a client (physical pixels), given the visible frame of the client and
/// the bar's width (logical).
pub fn bar_spot(frame: Spot, corner: &str, scale: f64, width: f64) -> (i32, i32) {
    let w = (width * scale).round() as i32;
    let x = match corner {
        "center" => frame.x + (frame.w - w) / 2,
        "left" => frame.x + (64.0 * scale) as i32,
        _ => frame.x + frame.w - w - (8.0 * scale) as i32,
    };
    (x, frame.y)
}

/// Windows' own title bar at 100%: 31 px, plus a 1 px edge round the window. A Fixed Window
/// client of 1918×1024 with our title bar and edge is 1920×1056: the same spot a window-mode
/// client snapped into a 4K quarter takes (Tsa, 17 Nov), so a client can switch between the two.
const TITLE: f64 = 31.0;
/// Windows' three title bar buttons (46 px each at 100%), and room for "EVE - name" on the left.
const CAPTION_BUTTONS: f64 = 140.0;
const CAPTION_TITLE: f64 = 180.0;

/// Our title bar (its top edge included, like Windows': 1024 + 31 + 1 = 1056), and the 1 px side /
/// bottom edge (physical pixels).
pub fn chrome(scale: f64) -> (i32, i32) {
    ((TITLE * scale).round() as i32, 1)
}

/// 31 Dec: style bits of a client with Windows' title bar kept under ours: a title bar without
/// the resizing edges (EVE's own Window mode always has those).
#[cfg_attr(not(windows), allow(dead_code))]
fn kept_style(style: u32) -> bool {
    const CAPTION: u32 = 0x00C0_0000;
    const THICKFRAME: u32 = 0x0004_0000;
    style & CAPTION == CAPTION && style & THICKFRAME == 0
}

/// The window round a picture put at `picture`, from the window (`outer`) and picture it has now.
#[cfg_attr(not(windows), allow(dead_code))]
fn grown(picture: Spot, outer: Spot, now: Spot) -> Spot {
    Spot { x: picture.x - (now.x - outer.x), y: picture.y - (now.y - outer.y), w: picture.w + (outer.w - now.w), h: picture.h + (outer.h - now.h) }
}

/// Where a client is for something stuck to it (the scanner pop-outs, 31 Dec).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Seen {
    /// Not open.
    Closed,
    /// Minimised, or another client lies over it there.
    Covered,
    /// Its picture's top-left.
    At((i32, i32)),
}

/// Whether you'd see this character's client under `at` (moved inside the client when beside it):
/// clients only, in the order they lie on top of each other.
pub(crate) fn client_seen(name: &str, at: (i32, i32)) -> Seen {
    let clients = crate::clipboard::open_eve_windows();
    let Some(handle) = clients.iter().find(|(n, _)| n == name).map(|(_, h)| *h) else { return Seen::Closed };
    let Some(picture) = win::client_on_screen(handle) else { return Seen::Covered };
    let at = (at.0.clamp(picture.x, picture.x + picture.w - 1), at.1.clamp(picture.y, picture.y + picture.h - 1));
    let logins = crate::clipboard::open_login_windows();
    let all: HashSet<isize> = clients.iter().map(|(_, h)| *h).chain(logins).collect();
    if win::top_of(&all, at).is_some_and(|top| top != handle) {
        return Seen::Covered;
    }
    Seen::At((picture.x, picture.y))
}

pub(crate) fn mouse_down() -> bool {
    win::button_down()
}

/// Show one of our windows without giving it the keyboard.
pub(crate) fn show_no_focus(window: &tauri::WebviewWindow) {
    match our_hwnd(window) {
        Some(handle) => win::show_quiet(handle),
        None => {
            let _ = window.show();
        }
    }
}

/// A client's Windows title bar is kept under ours (for the window spots in clientwindows.rs).
pub(crate) fn has_kept_bar(handle: isize) -> bool {
    win::kept(handle)
}

/// Where such a client's window goes for its picture at `picture`.
pub(crate) fn window_for_picture(handle: isize, picture: Spot) -> Spot {
    win::outer_for(handle, picture)
}

/// Where the bar window goes and how big it is (physical pixels).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// true: our title bar above the client and a 1 px edge round it (a Fixed Window client with
    /// room above it); false: the small bar laid over the client's top edge.
    pub frame: bool,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub top: i32,
}

/// 31 Dec (Dagwar: Fixed, and only the small bar): the least room above a client our title bar
/// still fits in, as a part of its full height.
const TITLE_LEAST: f64 = 0.7;

/// How high our title bar is on a client: full, or a little lower on a client that, with the
/// full one, would be just too tall for its screen. (At 200 % Windows' own bar takes 58 px and
/// ours 62: a client snapped to the full height by Windows had 3 px too few.)
fn title_height(client_h: i32, work: Spot, scale: f64) -> i32 {
    let (top, side) = chrome(scale);
    let room = work.h - client_h - side;
    if client_h > work.h / 2 && room < top && room >= (top as f64 * TITLE_LEAST).round() as i32 {
        room
    } else {
        top
    }
}

pub fn place_for(frame: Spot, captioned: bool, floating: bool, work: Option<Spot>, corner: &str, scale: f64, width: f64, height: f64) -> Place {
    let (full, side) = chrome(scale);
    if !captioned && !floating {
        if let Some(work) = work {
            let top = title_height(frame.h, work, scale).min(frame.y - work.y);
            if top >= (full as f64 * TITLE_LEAST).round() as i32 {
                return Place { frame: true, x: frame.x - side, y: frame.y - top, w: frame.w + 2 * side, h: frame.h + top + side, top };
            }
        }
    }
    let (mut x, y) = bar_spot(frame, corner, scale, width);
    if captioned {
        // Window mode: stay clear of Windows' own –, ☐, ✕ (right) and the title (left).
        match corner {
            "left" => x += (CAPTION_TITLE * scale) as i32,
            "center" => {}
            _ => x -= (CAPTION_BUTTONS * scale) as i32,
        }
    }
    Place { frame: false, x, y, w: (width * scale).round() as i32, h: (height * scale).round() as i32, top: 0 }
}

/// A shrunk (›) bar: placed as the whole bar, it keeps that bar's right end, so ✕ stays put and
/// the rest folds into it (Tsa, 22 Nov). Our title bar (frame) never folds.
pub fn folded(mut place: Place, scale: f64) -> Place {
    if place.frame {
        return place;
    }
    let mini_w = (BAR_MINI_W * scale).round() as i32;
    place.x += (place.w - mini_w).max(0);
    place.w = mini_w;
    place
}

/// The same on a given screen: the title bar as high as it gets there (`title_height`).
fn outer_on(frame: Spot, work: Spot, scale: f64) -> Spot {
    let (_, side) = chrome(scale);
    let top = title_height(frame.h, work, scale);
    Spot { x: frame.x - side, y: frame.y - top, w: frame.w + 2 * side, h: frame.h + top + side }
}

/// The client with our title bar and edge round it (what snaps when it's dragged).
pub fn outer_of(frame: Spot, scale: f64) -> Spot {
    let (top, side) = chrome(scale);
    Spot { x: frame.x - side, y: frame.y - top, w: frame.w + 2 * side, h: frame.h + top + side }
}

/// Fixed Window windows already looked at for the nudge (by handle; a login screen keeps its
/// window when it logs in).
static SEEN_FIXED: Mutex<Option<HashSet<isize>>> = Mutex::new(None);

fn first_sight(handle: isize) -> bool {
    let mut guard = SEEN_FIXED.lock().unwrap();
    let seen = guard.get_or_insert_with(HashSet::new);
    if seen.len() > 500 {
        seen.clear();
    }
    seen.insert(handle)
}

/// Where a Fixed Window client with no room above goes so our title bar fits: the client plus
/// title bar and edge, snapped on its monitor. Only when that still fits a quarter / half (a
/// 1918×1024 client) or the full height (a tall one); a 1920×1056 client is left alone.
pub fn nudge_for_title_bar(frame: Spot, work: Spot, scale: f64) -> Option<Spot> {
    let (full, side) = chrome(scale);
    let top = title_height(frame.h, work, scale);
    let outer_h = frame.h + top + side;
    let fits = outer_h <= work.h / 2 + 1 || (frame.h > work.h / 2 && outer_h <= work.h);
    if !fits || frame.y - work.y >= (full as f64 * TITLE_LEAST).round() as i32 {
        return None;
    }
    let outer = Spot { x: frame.x - side, y: frame.y, w: frame.w + 2 * side, h: outer_h };
    let (sx, sy) = snap(outer, work);
    Some(Spot { x: sx + side, y: sy + top, w: frame.w, h: frame.h })
}

/// Where a dropped client snaps: its visible frame's edges to the work area's edges and middle
/// lines, each axis on its own, only when within [`SNAP`]. Returns the frame's new top-left.
pub fn snap(frame: Spot, work: Spot) -> (i32, i32) {
    let pick = |now: i32, size: i32, start: i32, len: i32| {
        let mid = start + len / 2;
        let candidates = [start, mid, start + len - size, mid - size];
        let best = candidates.iter().map(|c| (c - now).abs()).min().unwrap_or(i32::MAX);
        if best > SNAP {
            return now;
        }
        // Lines a few pixels apart (a 1918-wide client on a 3840 screen): the screen edge wins.
        candidates.into_iter().find(|c| (c - now).abs() <= best + 8).unwrap_or(now)
    };
    (pick(frame.x, frame.w, work.x, work.w), pick(frame.y, frame.h, work.y, work.h))
}

#[cfg(windows)]
mod win {
    use super::Spot;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetCursorPos, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW, ShowWindow, GWL_EXSTYLE,
        SW_MINIMIZE, WM_CLOSE, WS_EX_TRANSPARENT,
    };

    fn rect_of(handle: isize) -> Option<Spot> {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: plain Win32 call on a window handle; a stale handle just fails.
        (unsafe { GetWindowRect(handle as HWND, &mut r) } != 0).then(|| Spot { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top })
    }

    /// Our mark on a client whose Windows title bar is kept under ours (a named note on the
    /// window itself: both programs see it, and it's gone with the window).
    const KEPT: [u16; 15] = [68, 101, 118, 105, 108, 115, 75, 101, 112, 116, 66, 97, 114, 49, 0];

    /// Windows' title bar is still on this client, under ours: to everything else here it's a
    /// client without a frame, and its window is its picture.
    pub fn kept(handle: isize) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetPropW;
        // SAFETY: reads a note and the style bits of a window handle.
        unsafe { super::kept_style(GetWindowLongPtrW(handle as HWND, windows_sys::Win32::UI::WindowsAndMessaging::GWL_STYLE) as u32) && !GetPropW(handle as HWND, KEPT.as_ptr()).is_null() }
    }

    fn mark_kept(handle: isize, on: bool) {
        use windows::Win32::Foundation::HWND as WHWND;
        use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE};
        use windows_sys::Win32::UI::WindowsAndMessaging::{RemovePropW, SetPropW};
        // Windows 11 rounds a window with a title bar: square again, the picture reaches its corners.
        let corners: i32 = if on { 1 } else { 0 };
        // SAFETY: a note and a DWM setting on a window handle; either just fails on a stale one.
        unsafe {
            if on {
                SetPropW(handle as HWND, KEPT.as_ptr(), 1 as _);
            } else {
                RemovePropW(handle as HWND, KEPT.as_ptr());
            }
            let _ = DwmSetWindowAttribute(WHWND(handle as *mut core::ffi::c_void), DWMWA_WINDOW_CORNER_PREFERENCE, &corners as *const i32 as *const core::ffi::c_void, 4);
        }
    }

    /// The window's rectangle for its picture at `picture` (Windows' kept title bar goes round it).
    pub fn outer_for(handle: isize, picture: Spot) -> Spot {
        match (rect_of(handle), client_on_screen(handle)) {
            (Some(outer), Some(now)) if kept(handle) => super::grown(picture, outer, now),
            _ => picture,
        }
    }

    /// The part of the window you see (without Windows' invisible resize borders).
    pub fn frame(handle: isize) -> Option<Spot> {
        if kept(handle) {
            return client_on_screen(handle);
        }
        use windows::Win32::Foundation::{HWND as WHWND, RECT as WRECT};
        use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
        // SAFETY: as above.
        if unsafe { IsIconic(handle as HWND) } != 0 {
            return None;
        }
        let mut r = WRECT::default();
        // SAFETY: DWM fills a RECT for a window handle; on failure we fall back to the window rect.
        let ok = unsafe { DwmGetWindowAttribute(WHWND(handle as *mut core::ffi::c_void), DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut WRECT as *mut core::ffi::c_void, std::mem::size_of::<WRECT>() as u32) }.is_ok();
        if ok && r.right > r.left {
            Some(Spot { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top })
        } else {
            rect_of(handle)
        }
    }

    pub fn window_rect(handle: isize) -> Option<Spot> {
        if kept(handle) {
            if let Some(picture) = client_on_screen(handle) {
                return Some(picture);
            }
        }
        rect_of(handle)
    }

    fn cloaked(handle: isize) -> bool {
        use windows::Win32::Foundation::HWND as WHWND;
        use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
        let mut value: u32 = 0;
        // SAFETY: DWM writes a u32 for DWMWA_CLOAKED.
        let ok = unsafe { DwmGetWindowAttribute(WHWND(handle as *mut core::ffi::c_void), DWMWA_CLOAKED, &mut value as *mut u32 as *mut core::ffi::c_void, 4) }.is_ok();
        ok && value != 0
    }

    unsafe extern "system" fn collect(hwnd: HWND, list: LPARAM) -> i32 {
        // SAFETY: `list` is the &mut Vec<isize> front_at passed to EnumWindows, alive for the call.
        let list = unsafe { &mut *(list as *mut Vec<isize>) };
        list.push(hwnd as isize);
        1
    }

    /// The window you'd see at a point: the topmost visible window there that isn't ours and isn't
    /// see-through for clicks.
    #[allow(dead_code)]
    pub fn front_at(x: i32, y: i32) -> Option<isize> {
        let mut all: Vec<isize> = Vec::new();
        // SAFETY: EnumWindows calls `collect` with our Vec for every top-level window, top first.
        unsafe { EnumWindows(Some(collect), &mut all as *mut Vec<isize> as LPARAM) };
        let me = std::process::id();
        for handle in all {
            let hwnd = handle as HWND;
            // SAFETY: plain queries on handles EnumWindows just gave us.
            unsafe {
                if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
                    continue;
                }
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, &mut pid);
                if pid == me || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0 {
                    continue;
                }
            }
            if cloaked(handle) {
                continue;
            }
            if let Some(r) = rect_of(handle) {
                if x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h {
                    return Some(handle);
                }
            }
        }
        None
    }

    /// The whole screen (taskbar included) a rectangle is mostly on.
    pub fn screen_of(of: Spot) -> Option<Spot> {
        let r = RECT { left: of.x, top: of.y, right: of.x + of.w, bottom: of.y + of.h };
        // SAFETY: as in `work_area`.
        unsafe {
            let monitor = MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST);
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return None;
            }
            let m = info.rcMonitor;
            Some(Spot { x: m.left, y: m.top, w: m.right - m.left, h: m.bottom - m.top })
        }
    }

    /// Which of these windows is on top at a point.
    pub fn top_of(among: &std::collections::HashSet<isize>, at: (i32, i32)) -> Option<isize> {
        let mut all: Vec<isize> = Vec::new();
        // SAFETY: EnumWindows calls `collect` with our Vec for every top-level window, top first.
        unsafe { EnumWindows(Some(collect), &mut all as *mut Vec<isize> as LPARAM) };
        all.into_iter().filter(|h| among.contains(h)).find(|h| client_on_screen(*h).is_some_and(|r| at.0 >= r.x && at.0 < r.x + r.w && at.1 >= r.y && at.1 < r.y + r.h))
    }

    /// The work area (screen minus taskbar) of the monitor a rectangle is mostly on.
    pub fn work_area(of: Spot) -> Option<Spot> {
        let r = RECT { left: of.x, top: of.y, right: of.x + of.w, bottom: of.y + of.h };
        // SAFETY: MonitorFromRect never fails with DEFAULTTONEAREST; GetMonitorInfoW fills `info`.
        unsafe {
            let monitor = MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST);
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return None;
            }
            let w = info.rcWork;
            Some(Spot { x: w.left, y: w.top, w: w.right - w.left, h: w.bottom - w.top })
        }
    }

    /// Move and resize a window as asked (no focus change).
    pub fn resize(handle: isize, to: Spot) {
        let to = outer_for(handle, to);
        use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER};
        // SAFETY: SetWindowPos on a client window handle.
        unsafe { SetWindowPos(handle as HWND, std::ptr::null_mut(), to.x, to.y, to.w, to.h, SWP_NOZORDER | SWP_NOACTIVATE) };
    }

    /// 30 Nov (Tsa: "the taskbar flashes away and comes back" on clicking another client): the
    /// clicked client jumps above its own bar until the next look (150 ms or more) puts the bar
    /// back on top. Windows now tells us the moment a window comes to the front, and its bar is
    /// put back above it at once.
    static PAIRS: std::sync::Mutex<Vec<(isize, isize)>> = std::sync::Mutex::new(Vec::new());
    static HOOKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Which bar belongs to which client (client handle, bar handle), set every look.
    pub fn set_pairs(pairs: Vec<(isize, isize)>) {
        *PAIRS.lock().unwrap() = pairs;
        if !HOOKED.swap(true, std::sync::atomic::Ordering::SeqCst) {
            let _ = std::thread::Builder::new().name("bar-front".into()).spawn(follow_front);
        }
    }

    unsafe extern "system" fn came_forward(_hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK, _event: u32, hwnd: windows::Win32::Foundation::HWND, id_object: i32, _child: i32, _thread: u32, _time: u32) {
        if id_object != 0 {
            return;
        }
        let client = hwnd.0 as isize;
        let bar = PAIRS.lock().unwrap().iter().find(|(c, _)| *c == client).map(|(_, b)| *b);
        if let Some(bar) = bar {
            stack_above_now(bar, client);
            // dev.336 (Tsa: "still flashes for a second"): EVE keeps raising its window while it
            // takes the front; keep the bar on top of it for the next second too.
            std::thread::spawn(move || {
                for _ in 0..20 {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    stack_above_now(bar, client);
                }
            });
        }
    }

    fn follow_front() {
        use windows::Win32::UI::Accessibility::SetWinEventHook;
        use windows::Win32::UI::WindowsAndMessaging::{EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS};
        use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, TranslateMessage, MSG};
        // SAFETY: an out-of-context hook: Windows calls `came_forward` on this thread, from the
        // message loop below, for as long as the program runs.
        unsafe {
            let hook = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(came_forward), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
            if hook.is_invalid() {
                log::warn!("client bars: couldn't follow which window is in front");
                return;
            }
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    /// Like `stack_above`, without waiting for our window's thread (it's called from the hook).
    fn stack_above_now(ours: isize, client: isize) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindow, SetWindowPos, GW_HWNDPREV, HWND_TOP, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE};
        // SAFETY: z-order queries / changes on our own window and the client's handle.
        unsafe {
            let above = GetWindow(client as HWND, GW_HWNDPREV);
            if above as isize == ours {
                return;
            }
            let after = if above.is_null() { HWND_TOP } else { above };
            SetWindowPos(ours as HWND, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
        }
    }

    /// Puts our bar window just above its client in the stacking order (no move, no focus).
    /// Whether a window is shown (Windows' own flag).
    pub fn visible(handle: isize) -> bool {
        // SAFETY: a plain query on a window handle.
        unsafe { IsWindowVisible(handle as HWND) != 0 }
    }

    /// The scale of the screen a rectangle is mostly on (1.0 = 100 %).
    pub fn scale_at(of: Spot) -> Option<f64> {
        use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
        let r = RECT { left: of.x, top: of.y, right: of.x + of.w, bottom: of.y + of.h };
        let (mut x, mut y) = (0u32, 0u32);
        // SAFETY: as in `work_area`; GetDpiForMonitor fills the two numbers.
        let ok = unsafe { GetDpiForMonitor(MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST), MDT_EFFECTIVE_DPI, &mut x, &mut y) } == 0;
        (ok && x > 0).then(|| x as f64 / 96.0)
    }

    /// 7 Dec (native bars): a window's screen's scale (1.0 = 100 %).
    pub fn dpi_scale(handle: isize) -> f64 {
        use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
        // 31 Dec (Dagwar: one TV at 200 %, one at 100 %): the screen it's on, not what the
        // client's own process was told.
        if let Some(scale) = rect_of(handle).and_then(scale_at) {
            return scale;
        }
        // SAFETY: a plain query on a window handle; 0 for a stale one.
        let dpi = unsafe { GetDpiForWindow(handle as HWND) };
        if dpi == 0 {
            1.0
        } else {
            dpi as f64 / 96.0
        }
    }

    /// Moves and sizes our own window (no focus, stacking order kept).
    pub fn set_rect(handle: isize, x: i32, y: i32, w: i32, h: i32) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER};
        // SAFETY: moves our own window.
        unsafe { SetWindowPos(handle as HWND, std::ptr::null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
    }

    /// Shows our own window without taking the focus.
    pub fn show_quiet(handle: isize) {
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNOACTIVATE;
        // SAFETY: shows our own window.
        unsafe { ShowWindow(handle as HWND, SW_SHOWNOACTIVATE) };
    }

    pub fn hide(handle: isize) {
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;
        // SAFETY: hides our own window.
        unsafe { ShowWindow(handle as HWND, SW_HIDE) };
    }

    pub fn stack_above(ours: isize, client: isize) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindow, SetWindowPos, GW_HWNDPREV, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE};
        // SAFETY: z-order queries / changes on our own window and the client's handle.
        unsafe {
            let above = GetWindow(client as HWND, GW_HWNDPREV);
            if above as isize == ours {
                return;
            }
            let after = if above.is_null() { HWND_TOP } else { above };
            SetWindowPos(ours as HWND, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    /// The game's own drawing area (EVE's "Window Size"), without Windows' title bar and edges.
    pub fn client_size(handle: isize) -> Option<(i32, i32)> {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: fills a RECT for a window handle.
        (unsafe { GetClientRect(handle as HWND, &mut r) } != 0 && r.right > 0).then_some((r.right - r.left, r.bottom - r.top))
    }

    /// Whether the window has Windows' own title bar (EVE's Window mode; Fixed Window has none).
    pub fn captioned(handle: isize) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GWL_STYLE, WS_CAPTION};
        // SAFETY: reads the window's style bits.
        let style = unsafe { GetWindowLongPtrW(handle as HWND, GWL_STYLE) } as u32;
        style & WS_CAPTION == WS_CAPTION && !kept(handle)
    }

    /// Shapes our bar window: the title bar and edge only, with the client showing (and clickable)
    /// through the hole, plus an open menu's box. None = the whole window (the small bar).
    pub fn shape(ours: isize, w: i32, h: i32, ring: Option<(i32, i32)>, menu: Option<(i32, i32, i32, i32)>) {
        use windows_sys::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, SetWindowRgn, RGN_DIFF, RGN_OR};
        // SAFETY: regions are made, combined and handed to SetWindowRgn (which then owns the final
        // one); the temporary ones are deleted. A failed call just leaves the window unshaped.
        unsafe {
            let Some((top, side)) = ring else {
                SetWindowRgn(ours as HWND, std::ptr::null_mut(), 1);
                return;
            };
            let all = CreateRectRgn(0, 0, w, h);
            let hole = CreateRectRgn(side, top, w - side, h - side);
            CombineRgn(all, all, hole, RGN_DIFF);
            DeleteObject(hole);
            if let Some((x, y, mw, mh)) = menu {
                let box_ = CreateRectRgn(x, y, x + mw, y + mh);
                CombineRgn(all, all, box_, RGN_OR);
                DeleteObject(box_);
            }
            SetWindowRgn(ours as HWND, all, 1);
        }
    }

    pub fn cursor() -> Option<(i32, i32)> {
        let mut p = POINT { x: 0, y: 0 };
        // SAFETY: GetCursorPos fills a POINT.
        (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
    }

    pub fn button_down() -> bool {
        // SAFETY: reads the left mouse button's state; nothing is sent anywhere.
        unsafe { GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000 != 0 }
    }

    pub fn minimize(handle: isize) -> bool {
        // SAFETY: the window's own minimise, as its title bar button would.
        unsafe { ShowWindow(handle as HWND, SW_MINIMIZE) != 0 }
    }

    pub fn close(handle: isize) -> bool {
        // SAFETY: asks the window to close, as its ✕ (or Alt+F4) would; EVE may ask to confirm.
        unsafe { PostMessageW(handle as HWND, WM_CLOSE, 0, 0) != 0 }
    }

    use windows_sys::Win32::UI::WindowsAndMessaging::{
        WS_CAPTION, WS_EX_CLIENTEDGE, WS_EX_DLGMODALFRAME, WS_EX_STATICEDGE, WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SYSMENU, WS_THICKFRAME,
    };
    /// Windows' title bar, edges and their buttons (what the Devil's frame takes off).
    pub const FRAME_BITS: u32 = WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX;
    pub const EX_FRAME_BITS: u32 = WS_EX_DLGMODALFRAME | WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE | WS_EX_STATICEDGE;

    /// The window's style bits (style, extended style).
    pub fn styles(handle: isize) -> (u32, u32) {
        // SAFETY: reads the window's style bits.
        unsafe { (GetWindowLongPtrW(handle as HWND, windows_sys::Win32::UI::WindowsAndMessaging::GWL_STYLE) as u32, GetWindowLongPtrW(handle as HWND, GWL_EXSTYLE) as u32) }
    }

    /// The game's picture (the client area) on screen.
    pub fn client_on_screen(handle: isize) -> Option<Spot> {
        use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        let mut p = POINT { x: 0, y: 0 };
        // SAFETY: plain queries on a window handle; a stale handle just fails.
        unsafe {
            if IsIconic(handle as HWND) != 0 || GetClientRect(handle as HWND, &mut r) == 0 || ClientToScreen(handle as HWND, &mut p) == 0 {
                return None;
            }
        }
        Some(Spot { x: p.x, y: p.y, w: r.right - r.left, h: r.bottom - r.top }).filter(|s| s.w > 0 && s.h > 0)
    }

    pub fn zoomed(handle: isize) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::IsZoomed;
        // SAFETY: reads the window's maximised state.
        unsafe { IsZoomed(handle as HWND) != 0 }
    }

    /// Un-maximise without taking the focus.
    pub fn unzoom(handle: isize) {
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNOACTIVATE;
        // SAFETY: the window's own restore, as its ☐ would.
        unsafe { ShowWindow(handle as HWND, SW_SHOWNOACTIVATE) };
    }

    /// The style of a client with our title bar: Windows' own kept under it (without the resizing
    /// edges and ☐), or nothing of Windows'.
    pub fn ours_style(style: u32, keep: bool) -> u32 {
        if keep {
            (style & !(WS_THICKFRAME | WS_MAXIMIZEBOX)) | WS_CAPTION
        } else {
            style & !FRAME_BITS
        }
    }

    /// Windows' frame round a picture, for the client's own scaling.
    fn adjusted(handle: isize, client: Spot, style: u32, ex: u32) -> RECT {
        use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
        use windows_sys::Win32::UI::WindowsAndMessaging::AdjustWindowRectEx;
        let mut r = RECT { left: client.x, top: client.y, right: client.x + client.w, bottom: client.y + client.h };
        // SAFETY: a calculation on our own RECT.
        unsafe {
            let dpi = GetDpiForWindow(handle as HWND);
            if dpi == 0 || AdjustWindowRectExForDpi(&mut r, style, 0, ex, dpi) == 0 {
                AdjustWindowRectEx(&mut r, style, 0, ex);
            }
        }
        r
    }

    /// Give the window these style bits, then size and place it so the picture is exactly
    /// `client` (Windows' frame, if any, goes round it). The way borderless-window tools do it;
    /// nothing inside the game is touched.
    pub fn restyle(handle: isize, style: u32, ex: u32, client: Spot) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowLongPtrW, SetWindowPos, GWL_STYLE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER};
        let hwnd = handle as HWND;
        let r = adjusted(handle, client, style, ex);
        let flags = SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        // Marked first: a look from another thread halfway sees a client of ours, not a switch.
        let keeps = super::kept_style(style);
        if keeps {
            mark_kept(handle, true);
        }
        // SAFETY: style changes and a move on a client window handle; a stale handle just fails.
        let done = unsafe {
            SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
            SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, flags) != 0
        };
        if !keeps {
            mark_kept(handle, false);
        }
        // Windows' frame came out a little different: once more, by what it really is.
        if done && keeps {
            if let (Some(outer), Some(now)) = (rect_of(handle), client_on_screen(handle)) {
                if now != client {
                    let to = super::grown(client, outer, now);
                    // SAFETY: as above.
                    unsafe { SetWindowPos(hwnd, std::ptr::null_mut(), to.x, to.y, to.w, to.h, flags) };
                }
            }
        }
        done
    }

    /// Windows' frame back round the picture, without waiting for the client (this runs as we
    /// close). One that isn't answering is left alone; a minimised one gets only the style.
    pub fn frame_back(handle: isize, bits: u32, ex_bits: u32) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            IsHungAppWindow, IsWindow, SetWindowLongPtrW, SetWindowPos, GWL_STYLE, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
        };
        let hwnd = handle as HWND;
        let picture = client_on_screen(handle);
        // SAFETY: style changes and a move on a client window handle; a stale one just fails.
        unsafe {
            if IsWindow(hwnd) == 0 || IsHungAppWindow(hwnd) != 0 {
                return false;
            }
            let (style, ex) = styles(handle);
            let (style, ex) = (style | bits, ex | ex_bits);
            mark_kept(handle, false);
            SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
            let flags = SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
            let Some(c) = picture else {
                return SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, flags | SWP_NOMOVE | SWP_NOSIZE) != 0;
            };
            let r = adjusted(handle, c, style, ex);
            SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, flags) != 0
        }
    }
}

#[cfg(not(windows))]
mod win {
    use super::Spot;
    pub fn kept(_h: isize) -> bool {
        false
    }
    pub fn outer_for(_h: isize, picture: Spot) -> Spot {
        picture
    }
    pub fn ours_style(style: u32, _keep: bool) -> u32 {
        style & !FRAME_BITS
    }
    pub fn frame(_h: isize) -> Option<Spot> {
        None
    }
    pub fn set_pairs(_pairs: Vec<(isize, isize)>) {}
    pub fn scale_at(_of: Spot) -> Option<f64> {
        None
    }
    pub fn dpi_scale(_h: isize) -> f64 {
        1.0
    }
    pub fn set_rect(_h: isize, _x: i32, _y: i32, _w: i32, _hh: i32) {}
    pub fn show_quiet(_h: isize) {}
    pub fn hide(_h: isize) {}
    pub fn window_rect(_h: isize) -> Option<Spot> {
        None
    }
    #[allow(dead_code)]
    pub fn front_at(_x: i32, _y: i32) -> Option<isize> {
        None
    }
    pub fn work_area(_of: Spot) -> Option<Spot> {
        None
    }
    pub fn top_of(_among: &std::collections::HashSet<isize>, _at: (i32, i32)) -> Option<isize> {
        None
    }
    pub fn screen_of(_of: Spot) -> Option<Spot> {
        None
    }
    pub fn cursor() -> Option<(i32, i32)> {
        None
    }
    pub fn captioned(_h: isize) -> bool {
        true
    }
    pub fn stack_above(_ours: isize, _client: isize) {}
    pub fn visible(_h: isize) -> bool {
        true
    }
    pub fn resize(_h: isize, _to: Spot) {}
    pub const FRAME_BITS: u32 = 0xCF0000;
    pub const EX_FRAME_BITS: u32 = 0;
    pub fn frame_back(_handle: isize, _bits: u32, _ex_bits: u32) -> bool {
        false
    }
    pub fn styles(_h: isize) -> (u32, u32) {
        (0, 0)
    }
    pub fn client_on_screen(_h: isize) -> Option<Spot> {
        None
    }
    pub fn zoomed(_h: isize) -> bool {
        false
    }
    pub fn unzoom(_h: isize) {}
    pub fn restyle(_h: isize, _style: u32, _ex: u32, _client: Spot) -> bool {
        false
    }
    pub fn client_size(_h: isize) -> Option<(i32, i32)> {
        None
    }
    pub fn shape(_ours: isize, _w: i32, _h: i32, _ring: Option<(i32, i32)>, _menu: Option<(i32, i32, i32, i32)>) {}
    pub fn button_down() -> bool {
        false
    }
    pub fn minimize(_h: isize) -> bool {
        false
    }
    pub fn close(_h: isize) -> bool {
        false
    }
}

/// 6 Dec (Tsa: the bars stopped working after restarting the app a few times): a bar whose page
/// never loads (WebView2 "not in the correct state" while the last copy was still closing) is
/// closed and made again. Label -> (when it was made, tries so far); labels whose page checked in.
static BUILT: Mutex<Option<HashMap<String, (std::time::Instant, u32)>>> = Mutex::new(None);
static CHECKED_IN: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn checked_in(name: &str) {
    CHECKED_IN.lock().unwrap().get_or_insert_with(HashSet::new).insert(label_for(name));
}

/// Bars made over 10 s ago whose page never checked in: closed here, so the next look makes them
/// again (at most 5 tries each).
fn retry_dead_bars(app: &AppHandle) {
    let dead: Vec<(String, u32)> = {
        let alive = CHECKED_IN.lock().unwrap().clone().unwrap_or_default();
        let mut built = BUILT.lock().unwrap();
        let built = built.get_or_insert_with(HashMap::new);
        let dead: Vec<(String, u32)> = built
            .iter()
            .filter(|(label, (at, tries))| !alive.contains(*label) && *tries < 5 && at.elapsed() > Duration::from_secs(10))
            .map(|(label, (_, tries))| (label.clone(), *tries))
            .collect();
        for (label, _) in &dead {
            built.remove(label);
        }
        dead
    };
    for (label, tries) in dead {
        log::warn!("client bar {label}: its page never loaded; making it again (try {})", tries + 1);
        RETRIES.lock().unwrap().get_or_insert_with(HashMap::new).insert(label.clone(), tries + 1);
        let _ = crate::mainthread::run(move |app| {
            if let Some(window) = app.get_webview_window(&label) {
                let _ = window.destroy();
            }
        });
    }
    let _ = app;
}
static RETRIES: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);

fn build_bar(app: &AppHandle, name: &str) -> Option<tauri::WebviewWindow> {
    let label = label_for(name);
    CHECKED_IN.lock().unwrap().get_or_insert_with(HashSet::new).remove(&label);
    let tries = RETRIES.lock().unwrap().get_or_insert_with(HashMap::new).remove(&label).unwrap_or(0);
    BUILT.lock().unwrap().get_or_insert_with(HashMap::new).insert(label, (std::time::Instant::now(), tries));
    let init = format!("window.__CLIENT_NAME__ = {}; window.__CLIENT_TOOLS__ = {};", serde_json::Value::String(name.to_string()), crate::clienttools::on());
    WebviewWindowBuilder::new(app, label_for(name), WebviewUrl::App("clientbar.html".into()))
        .initialization_script(init)
        .title(format!("{name} · bar"))
        .decorations(false)
        .transparent(true)
        .always_on_top(false)
        .skip_taskbar(true)
        .shadow(false)
        .resizable(false)
        .focused(false)
        .inner_size(BAR_W, BAR_H)
        .visible(false)
        .build()
        .map_err(|err| log::warn!("couldn't open the client bar for {name}: {err}"))
        .ok()
        .inspect(tool_window)
}

/// 21 Nov: our bars and previews are helper windows, not applications: marked as tool windows
/// they stay out of Discord's (and OBS's, and Alt+Tab's) list of windows to share, where they
/// showed up as black "applications" next to the EVE clients.
pub fn tool_window(window: &tauri::WebviewWindow) {
    #[cfg(windows)]
    if let Some(hwnd) = our_hwnd(window) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW};
        // SAFETY: changes the extended style bits of our own window.
        unsafe {
            let style = GetWindowLongPtrW(hwnd as _, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd as _, GWL_EXSTYLE, (style | WS_EX_TOOLWINDOW as isize) & !(WS_EX_APPWINDOW as isize));
        }
    }
    #[cfg(not(windows))]
    let _ = window;
}

/// Each bar's frame mode, for the page (clientbar_info): name -> (frame, top in CSS px).
static MODES: Mutex<Option<HashMap<String, (bool, f64, bool)>>> = Mutex::new(None);

pub(crate) fn our_hwnd(window: &tauri::WebviewWindow) -> Option<isize> {
    #[cfg(windows)]
    {
        window.hwnd().ok().map(|h| h.0 as isize)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

/// Where a client lands when it switches display mode, so it keeps its spot (Tsa, 17 Nov):
/// Window mode → Fixed Window: the client goes inside where the old window was, leaving room for
/// our title bar and edge (1920×1056 window → 1918×1024 client at +1, +31); Fixed Window → Window
/// mode: the new window's visible frame goes where our title bar and edge were.
/// `old` = the visible frame before (window incl. Windows' title bar, or the fixed client);
/// `now_rect` / `now_frame` = the window's rectangle and visible frame after the switch.
pub fn after_switch(to_fixed: bool, old: Spot, now_rect: Spot, now_frame: Spot, scale: f64) -> Spot {
    let (top, side) = chrome(scale);
    let frame_to = if to_fixed { Spot { x: old.x + side, y: old.y + top, ..now_frame } } else { Spot { x: old.x - side, y: old.y - top, ..now_frame } };
    Spot { x: now_rect.x + (frame_to.x - now_frame.x), y: now_rect.y + (frame_to.y - now_frame.y), ..now_rect }
}

/// Watches every client's display mode; when one switches, puts it back in its spot (twice: EVE
/// can move the window again just after) and remembers it there.
/// Login screens already put into a converted client's spot (by window handle).
static PLACED_LOGINS: Mutex<Option<HashSet<isize>>> = Mutex::new(None);

fn follow_switches(app: &AppHandle, seen: &mut HashMap<String, (bool, Spot, Option<(i32, i32)>)>) {
    // A client launched again after the Devil's window mode switch shows its login screen first:
    // a new Fixed Window login screen of exactly the converted size goes into that spot at once.
    let logins: Vec<isize> = crate::clipboard::open_clients().into_iter().filter(|(n, _)| n.starts_with("Login ")).map(|(_, h)| h).collect();
    {
        let mut placed = PLACED_LOGINS.lock().unwrap();
        let placed = placed.get_or_insert_with(HashSet::new);
        placed.retain(|h| logins.contains(h));
        for handle in logins {
            if placed.contains(&handle) || win::captioned(handle) || is_fullscreen(handle) {
                continue;
            }
            let Some(rect) = win::window_rect(handle) else { continue };
            if let Some(to) = crate::windowfix::pending_fixed_of_size(rect.w, rect.h) {
                placed.insert(handle);
                crate::clientwindows::place_window(handle, Spot { w: rect.w, h: rect.h, ..to });
            }
        }
    }
    let clients: Vec<(String, isize)> = crate::clipboard::open_clients().into_iter().filter(|(n, _)| crate::clientwindows::keeps_a_spot(n)).collect();
    seen.retain(|name, _| clients.iter().any(|(n, _)| n == name));
    // Login screens too: their frame can be switched like any client's.
    let all: Vec<(String, isize)> = crate::clipboard::open_clients();
    keep_styles(app, &all);
    for (name, handle) in clients {
        let Some(frame) = win::frame(handle) else { continue };
        if is_fullscreen(handle) {
            seen.remove(&name);
            continue;
        }
        let captioned = win::captioned(handle);
        // Our own frame switch (⚙ → Frame) isn't EVE switching mode: just note where it is.
        let picture = win::client_size(handle);
        if just_restyled(handle) {
            seen.insert(name.clone(), (captioned, frame, picture));
            continue;
        }
        // Launched again after the Devil's window mode switch: into its spot, once.
        if let Some((fixed, to)) = crate::windowfix::pending(&name) {
            if fixed != captioned {
                crate::windowfix::done(&name);
                std::thread::spawn(move || {
                    for wait in [400, 1500] {
                        std::thread::sleep(Duration::from_millis(wait));
                        let (Some(rect), Some(now)) = (win::window_rect(handle), win::frame(handle)) else { return };
                        let target = if fixed { to } else { Spot { x: rect.x + (to.x - now.x), y: rect.y + (to.y - now.y), ..rect } };
                        crate::clientwindows::place_window(handle, target);
                    }
                });
                seen.remove(&name);
                continue;
            }
        }
        let before = seen.insert(name.clone(), (captioned, frame, picture));
        let Some((was_captioned, old, old_picture)) = before else { continue };
        if was_captioned == captioned || DRAGGING.lock().unwrap().is_some() {
            continue;
        }
        let scale = win::dpi_scale(handle);
        // The spot it ends up at is the one to remember for the next switch.
        seen.remove(&name);
        log::info!("{name} switched to {}", if captioned { "Window mode" } else { "Fixed Window" });
        // 21 Nov: EVE's own menu switches to the size saved in its profile (none saved: the whole
        // screen), so the picture keeps the size it had before (Tsa: "the resolution was
        // different window mode to fixed mode"). EVE keeps that size and saves it on close.
        let keep = old_picture.filter(|&(w, h)| w >= 640 && h >= 480);
        // Into EVE's Fixed Window: our title bar and edge round it (not the small floating bar).
        if !captioned {
            change(app, |s| {
                s.floating.remove(&name);
            });
        }
        std::thread::spawn(move || {
            for wait in [300, 900] {
                std::thread::sleep(Duration::from_millis(wait));
                let (Some(rect), Some(now)) = (win::window_rect(handle), win::frame(handle)) else { return };
                let to = after_switch(!captioned, old, rect, now, scale);
                crate::clientwindows::place_window(handle, to);
                if let Some((w, h)) = keep {
                    if win::client_size(handle) != Some((w, h)) {
                        mark_restyled(handle);
                        let _ = set_client_size(handle, w, h);
                        log::info!("{name}: kept its picture at {w}×{h} through EVE's own switch");
                    }
                }
                if let Some(spot) = win::window_rect(handle) {
                    let name = name.clone();
                    crate::mainthread::run(move |app| crate::clientwindows::remember_one(app, &name, spot));
                }
            }
        });
    }
}

/// Keeps every bar over its client: made when its client opens, moved with it, shown only when
/// that client is what you see there, closed with the client.
pub fn start(app: AppHandle) {
    crate::windowfix::sweep_fullscreen_soon(std::time::Duration::from_secs(20));
    // 19 Dec: instant replays and surveillance follow their clients (replay.rs), on their own
    // thread so the bars never wait for it.
    crate::replay::start(app.clone());
    std::thread::Builder::new()
        .name("client-bars".into())
        .spawn(move || {
            // label -> (shown, place, region key); client modes; login screens being watched.
            let state: Arc<Mutex<BarsState>> = Arc::new(Mutex::new(BarsState::default()));
            let mut noted = std::time::Instant::now();
            let mut status_at = std::time::Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(150));
                // Which EVE account each logged-in client is on (pcaccounts.rs), every few seconds.
                if noted.elapsed() >= Duration::from_secs(3) {
                    noted = std::time::Instant::now();
                    crate::pcaccounts::note_running(&app);
                }
                let native = settings(&app).native;
                // 7 Dec: the native bars' 📹 / 👁 show recording and cameras on (once a second).
                if native && status_at.elapsed() >= Duration::from_secs(1) {
                    status_at = std::time::Instant::now();
                    let recording: Vec<String> = crate::camrec::camrec_status().iter().filter_map(|r| r["name"].as_str().map(str::to_string)).collect();
                    let watching = CAMERA_ON.lock().unwrap().clone();
                    crate::nativebar::set_recording(&recording, &watching);
                }
                // The windows themselves are handled on the main thread (mainthread.rs: Tauri's
                // window handles must not be cloned on this thread).
                let state = state.clone();
                let missing = crate::mainthread::run(move |app| {
                    let mut guard = state.lock().unwrap();
                    let BarsState { shown, modes, logins } = &mut *guard;
                    follow_switches(app, modes);
                    remember_moved_logins(app, logins);
                    if native {
                        native_tick(app, shown);
                        Vec::new()
                    } else {
                        crate::nativebar::close_all();
                        bars_tick(app, shown)
                    }
                });
                // New bars are made here, not on the main thread (building a window from the main
                // thread's own work can lock up on Windows); the next look places them.
                for name in missing.unwrap_or_default() {
                    build_bar(&app, &name);
                }
                if !native {
                    retry_dead_bars(&app);
                }
            }
        })
        .ok();
}

/// 7 Dec (Tsa: "make them drawn natively"): one look at every client with the native bars
/// (nativebar.rs): placed exactly like the web bars, but drawn by us, so no web page per client.
fn native_tick(app: &AppHandle, shown: &mut HashMap<String, (bool, Place, (bool, i32, i32, i32))>) {
    // Windows wouldn't make the bars' windows on this PC: back to the web bars (⚙ can try again).
    if crate::nativebar::broken() {
        log::warn!("client bars: the drawn bars couldn't be made here, so back to the web bars");
        change(app, |s| s.native = false);
        crate::nativebar::close_all();
        shown.clear();
        return;
    }
    let wanted = settings(app);
    let open: HashMap<String, isize> = crate::clipboard::open_clients().into_iter().filter(|(n, _)| wanted.wants(n)).collect();
    // Web bars from before the switch.
    for (label, window) in app.webview_windows() {
        if label.starts_with(PREFIX) {
            let _ = window.destroy();
        }
    }
    let names: Vec<String> = open.keys().cloned().collect();
    crate::nativebar::keep_only(&names);
    shown.retain(|label, _| open.keys().any(|n| label_for(n) == *label));
    load_locked(app);
    let mut pairs: Vec<(isize, isize)> = Vec::new();
    for (name, handle) in &open {
        crate::nativebar::ensure(name);
        let Some(ours) = crate::nativebar::hwnd_of(name) else { continue };
        let label = label_for(name);
        let scale = win::dpi_scale(*handle);
        let Some(frame) = win::frame(*handle).filter(|_| !is_fullscreen(*handle)) else {
            if shown.get(&label).is_none_or(|s| s.0) {
                win::hide(ours);
                if let Some(entry) = shown.get_mut(&label) {
                    entry.0 = false;
                }
            }
            continue;
        };
        let mini = wanted.mini.contains(name);
        let width = bar_width(&wanted.buttons).max(BAR_MINI_W);
        let captioned = win::captioned(*handle);
        let floating = wanted.floating.contains(name);
        let mut place = place_for(frame, captioned, floating, win::work_area(frame), &wanted.corner, scale, width, BAR_H);
        let grip = !place.frame && !captioned && floating;
        if !place.frame && !captioned && !floating && first_sight(*handle) {
            if let Some(work) = win::work_area(frame) {
                if let Some(to) = nudge_for_title_bar(frame, work, scale) {
                    crate::clientwindows::place_window(*handle, to);
                    if crate::clientwindows::remembered_fixed(app, name).is_some_and(|s| (s.x, s.y) == (frame.x, frame.y)) {
                        crate::clientwindows::remember_one(app, name, to);
                    }
                    continue;
                }
            }
        }
        if grip {
            if let Some((dx, dy)) = wanted.offsets.get(name) {
                place.x = frame.x + dx;
                place.y = frame.y + dy;
            }
        }
        if mini {
            place = folded(place, scale);
        }
        if BAR_MOVING.lock().unwrap().as_deref() == Some(label.as_str()) {
            continue;
        }
        pairs.push((*handle, ours));
        win::stack_above(ours, *handle);
        let before = shown.get(&label).copied();
        let moved = {
            let mut guard = CLIENT_FRAMES.lock().unwrap();
            let frames = guard.get_or_insert_with(HashMap::new);
            let was = frames.insert(label.clone(), (frame.x, frame.y));
            was.is_some_and(|w| w != (frame.x, frame.y))
        };
        if moved && DRAGGING.lock().unwrap().is_none() {
            close_bar_menu_for(app, name);
        }
        if before.is_none_or(|b| b.1 != place) {
            win::set_rect(ours, place.x, place.y, place.w.max(1), place.h.max(1));
        }
        let (title, mark) = crate::nativebar::title_of(name).unwrap_or_else(|| (name.clone(), String::new()));
        crate::nativebar::set_view(
            name,
            crate::nativebar::View { frame: place.frame, top: place.top, grip, corner: wanted.corner.clone(), mini, buttons: wanted.buttons.clone(), locked: locked(name), title, mark, scale },
        );
        MODES.lock().unwrap().get_or_insert_with(HashMap::new).insert(name.clone(), (place.frame, place.top as f64 / scale, grip));
        if before.is_none_or(|b| !b.0) || !win::visible(ours) {
            win::show_quiet(ours);
        }
        shown.insert(label, (true, place, (place.frame, place.w, place.h, 0)));
    }
    win::set_pairs(pairs);
}

/// A client's title on its native bar: its name, the account of a login screen, the profile it
/// runs ("WickedWrench · Profile PI1"). Also what the login screen's account characters are.
fn title_parts(app: &AppHandle, name: &str) -> (String, String, Option<String>, Vec<String>) {
    let handle = handle_of(name);
    let profile = handle.and_then(crate::startline::profile_of_window);
    let mut login = String::new();
    let mut chars: Vec<String> = Vec::new();
    if name.starts_with("Login ") {
        let user = handle.and_then(crate::startline::account_of_window);
        let seat = crate::launch::load_seat(app);
        let by_user = user.and_then(|u| seat.accounts.iter().find(|a| a.launcher_user_id == Some(u)));
        // By profile only when that account isn't known to be another EVE account than this one.
        let by_profile = profile.as_ref().and_then(|p| seat.accounts.iter().find(|a| a.profile.as_deref() == Some(p.as_str())));
        let profile_ok = by_profile.filter(|a| !(user.is_some() && a.launcher_user_id.is_some() && a.launcher_user_id != user));
        if let Some(a) = by_user.or(profile_ok) {
            chars = a.characters.iter().map(|c| c.name.clone()).collect();
            login = format!("Account {} ({})", a.nickname, chars.join(", "));
        } else if let Some(u) = user {
            login = format!("EVE account {u} (not in Your accounts)");
        }
    }
    let mut title = name.to_string();
    if !login.is_empty() {
        title.push_str(&format!(" · {login}"));
    }
    if let Some(p) = &profile {
        title.push_str(&format!(" · Profile {p}"));
    }
    (title, login, profile, chars)
}

/// For the ⚙ menu: a client's title, its login screen's account and its profile.
#[tauri::command]
pub async fn clientbar_title(app: AppHandle, name: String) -> serde_json::Value {
    let (title, login, profile, _) = title_parts(&app, &name);
    serde_json::json!({ "title": title, "login": login, "profile": profile })
}

/// Fills a new native bar's title and mark (slow reads: off every UI thread), again after 5 and
/// 20 s (the profile can take a while to read), and the mark every 30 s after. A login screen is
/// put where one of its account's characters is remembered, once.
pub fn fill_native_title(name: &str) {
    let Some(app) = crate::mainthread::app().cloned() else { return };
    let mut placed = false;
    let mut waited = 0u64;
    for wait in [0u64, 5, 15, 30, 30, 30, 30, 30, 30, 30, 30] {
        std::thread::sleep(Duration::from_secs(wait));
        waited += wait;
        if !crate::nativebar::names().iter().any(|n| n == name) {
            return;
        }
        let (title, _, _, chars) = title_parts(&app, name);
        let mark = if name.starts_with("Login ") { "" } else { crate::incognito::character_mark(name.to_string()).unwrap_or("") };
        crate::nativebar::set_title(name, title, mark.to_string());
        if !placed && name.starts_with("Login ") && !chars.is_empty() && waited < 30 {
            placed = true;
            let _ = tauri::async_runtime::block_on(clientbar_place_like(app.clone(), name.to_string(), chars));
        }
    }
}

/// What a click on a native bar does (on a thread of its own).
pub fn native_action(name: &str, bar: isize, action: crate::nativebar::Action) {
    use crate::nativebar::Action;
    let Some(app) = crate::mainthread::app().cloned() else { return };
    let name = name.to_string();
    let note = |what: &str, r: Result<String, String>| match r {
        Ok(text) => log::info!("{name}: {what}: {text}"),
        Err(e) => log::info!("{name}: {what}: {e}"),
    };
    match action {
        Action::Drag => {
            if let Err(e) = clientbar_drag(app, name.clone()) {
                log::info!("{name}: move: {e}");
            }
        }
        Action::MoveBar => move_native_bar(&app, &name, bar),
        Action::Fold(on) => {
            clientbar_mini(app, name.clone(), on);
            clientbar_focus_client(name);
        }
        Action::Lock(on) => {
            clientbar_lock(app, name.clone(), on);
            clientbar_focus_client(name);
        }
        Action::CamToggle => cam_toggle(&app, &name),
        Action::CamMenu => open_bar_menu(&app, &name, "camera", false),
        Action::Gear => open_bar_menu(&app, &name, "gear", false),
        Action::Watch(x, y) => note("watch", clientbar_watch(app, name.clone(), Some(x), Some(y))),
        Action::Pop => {
            let id = crate::launch::load_seat(&app).accounts.iter().flat_map(|a| a.characters.iter()).find(|c| c.name == name).map(|c| c.id as i64);
            match id {
                Some(id) => note("pop out", clientbar_popout(app, id, name.clone())),
                None => log::info!("{name}: pop out: not in SeAT, so the mapper can't pop it out"),
            }
        }
        Action::Minimize => {
            let _ = clientbar_minimize(name);
        }
        Action::Close => {
            let _ = clientbar_close(name);
        }
    }
}

/// ⋮⋮ held on a native small bar: it follows the mouse; let go and it keeps that spot.
fn move_native_bar(app: &AppHandle, name: &str, bar: isize) {
    let Some(handle) = handle_of(name) else { return };
    let (Some(frame), Some(start), Some(mouse0)) = (win::frame(handle), win::window_rect(bar), win::cursor()) else { return };
    let scale = win::dpi_scale(handle);
    *BAR_MOVING.lock().unwrap() = Some(label_for(name));
    let mut at = (start.x, start.y);
    for _ in 0..(10 * 60 * 125) {
        if !win::button_down() {
            break;
        }
        if let Some(now) = win::cursor() {
            let to = (start.x + now.0 - mouse0.0, start.y + now.1 - mouse0.1);
            if to != at {
                at = to;
                win::set_rect(bar, to.0, to.1, start.w, start.h);
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    let name = name.to_string();
    change(app, |s| {
        let shift = if s.mini.contains(&name) { ((bar_width(&s.buttons).max(BAR_MINI_W) - BAR_MINI_W) * scale).round() as i32 } else { 0 };
        s.offsets.insert(name, (at.0 - frame.x - shift, at.1 - frame.y));
    });
    *BAR_MOVING.lock().unwrap() = None;
}

/// 📹's settings (what it records and how many pictures a second), kept in a file so the native
/// bar and the camera menu agree: { mode: intel | gameplay | mapper, fps: { intel: 2, ... } }.
fn cam_prefs_path(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_config_dir().ok().map(|dir| dir.join("cam-prefs.json"))
}

#[tauri::command]
pub fn clientbar_cam_prefs(app: AppHandle) -> serde_json::Value {
    cam_prefs_path(&app).and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| serde_json::json!({ "mode": "intel", "fps": { "intel": 2, "gameplay": 30 } }))
}

#[tauri::command]
pub fn clientbar_cam_prefs_set(app: AppHandle, prefs: serde_json::Value) -> Result<(), String> {
    let path = cam_prefs_path(&app).ok_or("no settings folder")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, serde_json::to_string_pretty(&prefs).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

/// Clients streaming to the mapper's cameras, started from a native bar.
static MAPPER_STREAMS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// 📹 clicked twice: stop a recording, or start one (or the mapper stream) as 📹's settings say.
fn cam_toggle(app: &AppHandle, name: &str) {
    let recording = crate::camrec::camrec_status().iter().any(|r| r["name"].as_str() == Some(name));
    if recording {
        log::info!("{name}: camera: {}", crate::camrec::camrec_stop(name.to_string()));
        return;
    }
    let prefs = clientbar_cam_prefs(app.clone());
    let mode = prefs["mode"].as_str().unwrap_or("intel").to_string();
    if mode == "mapper" {
        let on = !MAPPER_STREAMS.lock().unwrap().iter().any(|n| n == name);
        match clientbar_camera(app.clone(), name.to_string(), on) {
            Ok(text) => {
                let mut streams = MAPPER_STREAMS.lock().unwrap();
                streams.retain(|n| n != name);
                if on {
                    streams.push(name.to_string());
                }
                log::info!("{name}: camera: {text}");
            }
            Err(e) => log::info!("{name}: camera: {e}"),
        }
        return;
    }
    let fps = prefs["fps"][mode.as_str()].as_u64().map(|f| f as u32).unwrap_or(if mode == "gameplay" { 30 } else { 2 });
    match crate::camrec::camrec_start(app.clone(), name.to_string(), Some(fps), Some(mode)) {
        Ok(text) => log::info!("{name}: camera: {text}"),
        Err(e) => log::info!("{name}: camera: {e}"),
    }
}

/// 7 Dec: the ⚙ and camera menus of the native bars: one web page for every bar, made the first
/// time one is opened and hidden (not closed) when it's done with.
const MENU: &str = "barmenu";
static MENU_PENDING: Mutex<Option<serde_json::Value>> = Mutex::new(None);
static MENU_FOR: Mutex<Option<String>> = Mutex::new(None);

/// Open a native bar's menu ("gear" or "camera") under its bar. `notice`: EVE put Windows' frame
/// back (the ⚙ menu explains). Not from the main thread (it waits for it).
pub fn open_bar_menu(app: &AppHandle, name: &str, which: &str, notice: bool) {
    let Some(rect) = crate::nativebar::hwnd_of(name).and_then(win::window_rect) else { return };
    let handle = handle_of(name);
    let scale = handle.map(win::dpi_scale).unwrap_or(1.0);
    let mode = MODES.lock().unwrap().as_ref().and_then(|m| m.get(name).copied());
    let frame_mode = mode.is_some_and(|m| m.0);
    let top = mode.map_or(0, |m| (m.1 * scale).round() as i32);
    let corner = settings(app).corner;
    let menu_w = (300.0 * scale).round() as i32;
    let x = if frame_mode || corner != "left" { rect.x + rect.w - menu_w } else { rect.x };
    let y = if frame_mode { rect.y + top } else { rect.y + rect.h } + 2;
    *MENU_PENDING.lock().unwrap() = Some(serde_json::json!({ "name": name, "which": which, "notice": notice }));
    *MENU_FOR.lock().unwrap() = Some(name.to_string());
    let exists = crate::mainthread::run(|app| app.get_webview_window(MENU).is_some()).unwrap_or(false);
    if !exists {
        let init = format!("window.__BAR_MENU__ = true; window.__CLIENT_NAME__ = \"\"; window.__CLIENT_TOOLS__ = {};", crate::clienttools::on());
        let built = WebviewWindowBuilder::new(app, MENU, WebviewUrl::App("clientbar.html".into()))
            .initialization_script(init)
            .title("Client bar menu")
            .decorations(false)
            .transparent(true)
            .always_on_top(true)
            .skip_taskbar(true)
            .shadow(false)
            .resizable(false)
            .focused(true)
            .inner_size(300.0, 420.0)
            .visible(false)
            .build();
        match built {
            Ok(window) => tool_window(&window),
            Err(err) => {
                log::warn!("couldn't open the bar menu: {err}");
                return;
            }
        }
    }
    crate::mainthread::run(move |app| {
        if let Some(window) = app.get_webview_window(MENU) {
            let _ = window.set_position(PhysicalPosition::new(x, y));
            let _ = window.eval("window.takeMenu && window.takeMenu()");
        }
    });
}

/// The menu page's question on load / when told: which client and menu to show.
#[tauri::command]
pub fn clientbar_menu_pending() -> Option<serde_json::Value> {
    MENU_PENDING.lock().unwrap().take()
}

/// A native bar's client moved or closed: its open menu goes (main thread).
fn close_bar_menu_for(app: &AppHandle, name: &str) {
    let mut open_for = MENU_FOR.lock().unwrap();
    if open_for.as_deref() == Some(name) {
        *open_for = None;
        if let Some(window) = app.get_webview_window(MENU) {
            let _ = window.hide();
        }
    }
}

/// 7 Dec: bars drawn natively (on) or as web pages (off); for trying one against the other.
#[tauri::command]
pub fn clientbar_native(app: AppHandle, on: bool) {
    if on {
        crate::nativebar::reset();
    }
    change(&app, |s| s.native = on);
}

#[derive(Default)]
struct BarsState {
    shown: HashMap<String, (bool, Place, (bool, i32, i32, i32))>,
    modes: HashMap<String, (bool, Spot, Option<(i32, i32)>)>,
    logins: HashMap<isize, LoginWatch>,
}

/// One look at every client: bars moved, shown or closed (on the main thread). The clients that
/// still need a bar come back.
fn bars_tick(app: &AppHandle, shown: &mut HashMap<String, (bool, Place, (bool, i32, i32, i32))>) -> Vec<String> {
    let mut missing = Vec::new();
    let wanted = settings(app);
    // Window-mode clients get the small bar left of Windows' own –, ☐, ✕; Fixed Window
    // clients get our title bar (or the small bar when floating).
    let open: HashMap<String, isize> = crate::clipboard::open_clients().into_iter().filter(|(n, _)| wanted.wants(n)).collect();
    // Bars whose client closed or was taken off the list.
    for (label, window) in app.webview_windows() {
        if !label.starts_with(PREFIX) {
            continue;
        }
        let keep = open.keys().any(|n| label_for(n) == label);
        if !keep {
            shown.remove(&label);
            let _ = window.destroy();
        }
    }
    let mut pairs: Vec<(isize, isize)> = Vec::new();
    for (name, handle) in &open {
        let label = label_for(name);
        let Some(window) = app.get_webview_window(&label) else {
            missing.push(name.clone());
            continue;
        };
        let scale = window.scale_factor().unwrap_or(1.0);
        let tall = TALL.lock().unwrap().as_ref().and_then(|m| m.get(&label).copied());
        let Some(frame) = win::frame(*handle).filter(|_| !is_fullscreen(*handle)) else {
            if shown.get(&label).is_none_or(|s| s.0) && tall.is_none() {
                let _ = window.hide();
                if let Some(entry) = shown.get_mut(&label) {
                    entry.0 = false;
                }
            }
            continue;
        };
        // 22 Nov: placed as the whole bar, then a shrunk (›) one keeps the whole bar's right end,
        // so ✕ stays put and the rest folds into it (Tsa).
        let mini = tall.is_none() && wanted.mini.contains(name);
        let width = match tall {
            Some(_) => BAR_W,
            None => bar_width(&wanted.buttons).max(BAR_MINI_W),
        };
        let captioned = win::captioned(*handle);
        let mut place = place_for(frame, captioned, wanted.floating.contains(name), win::work_area(frame), &wanted.corner, scale, width, tall.unwrap_or(BAR_H));
        // 22 Nov: the ⋮⋮ grip (and a dragged-off bar spot) only in Floating; Window mode's bar sits
        // on Windows' title bar, Fixed has our own title bar.
        let grip = !place.frame && !captioned && wanted.floating.contains(name);
        // A Fixed Window client (login screens too) that opened flush against the top
        // has no room for our title bar: the first time, nudge it into its snapped spot.
        if !place.frame && !win::captioned(*handle) && !wanted.floating.contains(name) && first_sight(*handle) {
            if let Some(work) = win::work_area(frame) {
                if let Some(to) = nudge_for_title_bar(frame, work, scale) {
                    crate::clientwindows::place_window(*handle, to);
                    if crate::clientwindows::remembered_fixed(app, name).is_some_and(|s| (s.x, s.y) == (frame.x, frame.y)) {
                        crate::clientwindows::remember_one(app, name, to);
                    }
                    continue;
                }
            }
        }
        if grip {
            if let Some((dx, dy)) = wanted.offsets.get(name) {
                place.x = frame.x + dx;
                place.y = frame.y + dy;
            }
        }
        if mini {
            place = folded(place, scale);
        }
        if BAR_MOVING.lock().unwrap().as_deref() == Some(label.as_str()) {
            continue;
        }
        // Shown whenever the client is; kept just above its client in Windows' stacking
        // order (not on top of everything), so whatever covers the client covers it too.
        let see = true;
        if let Some(ours) = our_hwnd(&window) {
            pairs.push((*handle, ours));
        }
        // 22 Nov: always, menu open or not: an open ⚙ menu never gets the focus, so it never
        // closed by itself, and the bar fell behind its client once that was moved (Tsa).
        if let Some(ours) = our_hwnd(&window) {
            win::stack_above(ours, *handle);
        }
        let before = shown.get(&label).copied();
        // The client moved with a menu open (dragged by Windows' title bar): close the menu.
        // 22 Nov: the client's own frame, not the bar's spot: opening ⚙ widens the bar, which
        // moves its spot, and the menu closed the moment it opened (dev.248–253).
        let moved = {
            let mut guard = CLIENT_FRAMES.lock().unwrap();
            let frames = guard.get_or_insert_with(HashMap::new);
            let was = frames.insert(label.clone(), (frame.x, frame.y));
            was.is_some_and(|w| w != (frame.x, frame.y))
        };
        if tall.is_some() && moved && DRAGGING.lock().unwrap().is_none() {
            let _ = window.eval("window.closeMenus && window.closeMenus()");
        }
        if before.is_none_or(|b| b.1.x != place.x || b.1.y != place.y) {
            let _ = window.set_position(PhysicalPosition::new(place.x, place.y));
        }
        if before.is_none_or(|b| b.1.w != place.w || b.1.h != place.h) {
            let _ = window.set_size(tauri::PhysicalSize::new(place.w.max(1) as u32, place.h.max(1) as u32));
        }
        // Frame mode: only the title bar and edge are ours (plus an open menu's box).
        let menu_h = tall.map_or(0, |t| ((t - BAR_H + 8.0) * scale).round() as i32);
        let region = (place.frame, place.w, place.h, menu_h);
        if before.is_none_or(|b| b.2 != region) {
            if let Some(ours) = our_hwnd(&window) {
                let menu_w = (BAR_W * scale).round() as i32;
                let menu = (place.frame && menu_h > 0).then_some((place.w - menu_w, place.top, menu_w, menu_h));
                win::shape(ours, place.w, place.h, place.frame.then_some((place.top, 1)), menu);
            }
        }
        let grip_was = MODES.lock().unwrap().as_ref().and_then(|m| m.get(name)).map(|m| m.2);
        if before.is_none_or(|b| b.1.frame != place.frame || b.1.top != place.top) || grip_was != Some(grip) {
            let top_css = place.top as f64 / scale;
            MODES.lock().unwrap().get_or_insert_with(HashMap::new).insert(name.clone(), (place.frame, top_css, grip));
            let _ = window.eval(format!("window.setMode && window.setMode({}, {top_css}, {grip})", place.frame));
        }
        // 29 Nov (dev.328): also when the bar is hidden behind our back (Tsa: the bar didn't come
        // back after a client was restored from minimized): shown again whenever its client is.
        let hidden_now = see && our_hwnd(&window).is_some_and(|h| !win::visible(h));
        if before.is_none_or(|b| b.0 != see) || hidden_now {
            let _ = if see { window.show() } else { window.hide() };
        }
        shown.insert(label, (see, place, region));
    }
    win::set_pairs(pairs);
    missing
}

/// For the Home page and the bar's ⚙: who has a bar, where it sits, and the open clients.
#[tauri::command]
pub fn clientbar_state(app: AppHandle) -> serde_json::Value {
    let s = settings(&app);
    let mut open: Vec<String> = crate::clipboard::open_clients().into_iter().map(|(n, _)| n).filter(|n| crate::clientwindows::keeps_a_spot(n)).collect();
    open.sort();
    serde_json::json!({ "every": s.every, "off": s.off, "clients": s.clients, "mini": s.mini, "corner": s.corner, "buttons": s.buttons, "ours": s.ours, "keep_windows": s.keep_windows, "open": open, "native": s.native })
}

/// Give a client a bar, or take it away.
#[tauri::command]
pub fn clientbar_set(app: AppHandle, name: String, on: bool) -> Result<(), String> {
    if name.trim().is_empty() || name.len() > 60 {
        return Err("not a character name".into());
    }
    change(&app, |s| {
        if s.every {
            if on {
                s.off.remove(&name);
            } else {
                s.off.insert(name);
            }
        } else if on {
            s.clients.insert(name);
        } else {
            s.clients.remove(&name);
        }
    });
    Ok(())
}

/// A bar on every client (like previews), or only on the ones picked.
#[tauri::command]
pub fn clientbar_every(app: AppHandle, on: bool) {
    change(&app, |s| s.every = on);
}

/// 29 Dec: our title bar on every client, or Windows' own on every client, now and from now on.
#[tauri::command]
pub fn clientbar_title_bar(app: AppHandle, ours: bool) -> String {
    change(&app, |s| {
        s.ours = ours;
        s.framed.clear();
        // Windows' for everyone: also the ones picked one by one before.
        if !ours {
            s.bare.clear();
        }
    });
    let mut done = 0;
    for (name, handle) in crate::clipboard::open_eve_windows() {
        if ours {
            // The follower takes the frame off, as when a client opens.
            if let Some(set) = AUTO_DONE.lock().unwrap().as_mut() {
                set.remove(&(handle, name.clone()));
            }
            FIRST_SEEN.lock().unwrap().get_or_insert_with(HashMap::new).insert(handle, Instant::now());
            done += 1;
        } else if is_bare(handle) {
            match make_framed(&app, &name, handle) {
                Ok(()) => {
                    done += 1;
                    if crate::clientwindows::keeps_a_spot(&name) {
                        remember_soon(name, handle);
                    }
                }
                Err(err) => log::warn!("{name}: couldn't put Windows' frame back: {err}"),
            }
        }
    }
    log::info!("title bars: {} ({done} client(s) open)", if ours { "ours" } else { "Windows'" });
    if ours { "Every client gets our title bar.".into() } else { format!("Windows' own title bar is back{}.", if done > 0 { format!(" on {done} client{}", if done == 1 { "" } else { "s" }) } else { String::new() }) }
}

/// 31 Dec: Windows' own title bar kept under ours (the follower dresses the open clients).
#[tauri::command]
pub fn clientbar_keep_windows(app: AppHandle, on: bool) -> String {
    change(&app, |s| s.keep_windows = on);
    log::info!("Windows' title bar under ours: {on}");
    if on { "Windows' title bar stays under ours: if Peepshow ever stops, it's there to move the client with.".into() } else { "Only our title bar: Windows' comes back when Peepshow closes.".into() }
}

/// Shrink a bar to just ⚙ and ✕, or show it whole again.
#[tauri::command]
pub fn clientbar_mini(app: AppHandle, name: String, on: bool) {
    change(&app, |s| {
        if on {
            s.mini.insert(name);
        } else {
            s.mini.remove(&name);
        }
    });
}

/// 📹 Camera on / off for this client: tells the mapper's Share a camera page (the cameras
/// window), which turns on / off every camera and watch area set up for this client there.
#[tauri::command]
pub fn clientbar_camera(app: AppHandle, name: String, on: bool) -> Result<String, String> {
    // Devil's Peepshow: cameras are the Devils app's (they leave the PC), so it's asked there.
    if crate::clienttools::on() {
        return ask_app(serde_json::json!({ "do": "camera", "name": name, "on": on }), "cameras");
    }
    if !crate::incognito::is_public_name(&name) {
        return Err(format!("{name} is incognito (not on your SeAT accounts or mapper login), so it isn't shared with the mapper's cameras."));
    }
    let detail = serde_json::json!({ "client": name, "on": on });
    // 28 Dec: still loading, it gets this as soon as it's up.
    let up = crate::camera_share(&app)?;
    crate::camera_ask(&app, detail);
    if !up {
        return Ok(format!("Starting the cameras; {name}'s follows in a few seconds."));
    }
    Ok(if on {
        format!("Turning on {name}'s cameras.")
    } else {
        format!("Turning off {name}'s cameras.")
    })
}

/// 30 Nov (Tsa: the 👁 should show when it's recording): the clients whose cameras are on, as Share
/// a camera last said (through the app; Peepshow gets it by the mailbox).
static CAMERA_ON: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The clients whose cameras are on (watching) now.
pub fn camera_on_list() -> Vec<String> {
    CAMERA_ON.lock().unwrap().clone()
}

pub fn set_camera_on(names: Vec<String>) {
    *CAMERA_ON.lock().unwrap() = names;
    if !crate::clienttools::on() && crate::clienttools::peepshow_owns() {
        let names = CAMERA_ON.lock().unwrap().clone();
        crate::mailbox::send(crate::mailbox::To::Peepshow, serde_json::json!({ "do": "camera-state", "names": names }));
    }
}

#[tauri::command]
pub fn clientbar_camera_on(name: String) -> bool {
    CAMERA_ON.lock().unwrap().iter().any(|n| *n == name)
}

/// 30 Nov: Share a camera onto the screen (it runs off-screen when the bar started it).
#[tauri::command]
pub fn clientbar_share_show(app: AppHandle) -> Result<String, String> {
    if crate::clienttools::on() {
        return ask_app(serde_json::json!({ "do": "share-show" }), "cameras");
    }
    crate::show_camera_share(&app)
}

/// 28 Dec: this client's camera boxes, drawn on the client itself (clientboxes.rs).
#[tauri::command]
pub fn clientbar_boxes(app: AppHandle, name: String) -> Result<String, String> {
    if crate::clienttools::on() {
        return ask_app(serde_json::json!({ "do": "boxes", "name": name }), "cameras");
    }
    crate::clientboxes::open(&app, &name)
}

/// 30 Nov: the bar's 👁 Watch: what should this client watch (a hole, a structure, the system, a
/// hostile fleet)? The map's small list opens at (x, y), by the bar.
#[tauri::command]
pub fn clientbar_watch(app: AppHandle, name: String, x: Option<i32>, y: Option<i32>) -> Result<String, String> {
    if crate::clienttools::on() {
        return ask_app(serde_json::json!({ "do": "watch", "name": name, "x": x, "y": y }), "cameras");
    }
    if !crate::incognito::is_public_name(&name) {
        return Err(format!("{name} is incognito (not on your SeAT accounts or mapper login), so it isn't shared with the mapper's cameras."));
    }
    crate::watch_picker(&app, &name, x, y)
}

#[tauri::command]
pub fn clientbar_corner(app: AppHandle, corner: String, name: Option<String>) -> Result<(), String> {
    if !["left", "center", "right"].contains(&corner.as_str()) {
        return Err("left, center or right".into());
    }
    change(&app, |s| {
        s.corner = corner;
        // Left / Middle / Right also bring a bar dragged to a spot of its own back.
        if let Some(name) = &name {
            s.offsets.remove(name);
        }
    });
    Ok(())
}

/// ⋮⋮ held on the small bar: the bar follows the mouse; let go and it keeps that spot on its client.
#[tauri::command]
pub fn clientbar_move_bar(app: AppHandle, window: tauri::WebviewWindow, name: String) -> Result<(), String> {
    let handle = handle_of(&name).ok_or("that client is closed")?;
    let frame = win::frame(handle).ok_or("that client is minimised")?;
    let start = window.outer_position().map_err(|e| e.to_string())?;
    let mouse0 = win::cursor().ok_or("no mouse position")?;
    let scale = window.scale_factor().unwrap_or(1.0);
    *BAR_MOVING.lock().unwrap() = Some(window.label().to_string());
    std::thread::Builder::new()
        .name("bar-move".into())
        .spawn(move || {
            let mut at = (start.x, start.y);
            for _ in 0..(10 * 60 * 125) {
                if !win::button_down() {
                    break;
                }
                if let Some(now) = win::cursor() {
                    let to = (start.x + now.0 - mouse0.0, start.y + now.1 - mouse0.1);
                    if to != at {
                        at = to;
                        let _ = window.set_position(PhysicalPosition::new(to.0, to.1));
                    }
                }
                std::thread::sleep(Duration::from_millis(8));
            }
            change(&app, |s| {
                // Kept as the whole bar's spot: a shrunk one sits at its right end.
                let shift = if s.mini.contains(&name) { ((bar_width(&s.buttons).max(BAR_MINI_W) - BAR_MINI_W) * scale).round() as i32 } else { 0 };
                s.offsets.insert(name, (at.0 - frame.x - shift, at.1 - frame.y));
            });
            *BAR_MOVING.lock().unwrap() = None;
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// A login screen's settings profile (from its start-up line), so the bar can name its account.
// 22 Nov: async (off the main thread): reading a client's start-up line runs PowerShell, a
// second or more the first time; a fresh Peepshow froze while every bar asked at once.
#[tauri::command]
pub async fn clientbar_login_profile(name: String) -> Option<String> {
    // Every bar page asks this as soon as it loads: that's its check-in (retry_dead_bars).
    checked_in(&name);
    handle_of(&name).and_then(crate::startline::profile_of_window)
}

/// Patch 74: the EVE account a client is signed in to (from its sign-in token), if known.
#[tauri::command]
pub async fn clientbar_login_account(name: String) -> Option<u64> {
    handle_of(&name).and_then(crate::startline::account_of_window)
}

/// Put a login screen where one of its account's characters is remembered (first one found).
/// A profile's window-mode spot (WindowedSettings left / top in its core_public__.yaml).
fn windowed_spot(profile: &str) -> Option<(i32, i32)> {
    let text = std::fs::read_to_string(crate::profiles::root().ok()?.join(format!("settings_{profile}")).join("core_public__.yaml")).ok()?;
    let block: String = text.split("WindowedSettings:").nth(1)?.split('}').next()?.to_string();
    let num = |key: &str| -> Option<i32> { block.split(&format!("{key}: ")).nth(1)?.split(|c: char| c == ',' || c.is_whitespace()).next()?.parse().ok() };
    Some((num("left")?, num("top")?))
}

// 28 Nov (dev.296): async, and never for a client started in a launch group's own profile (New
// launch group): it opens where that group's window says. dev.291 stopped the other move only;
// this one still sent each DailyLogin login screen to its own spot or a character's, which
// changed the window all 33 share.
#[tauri::command]
pub async fn clientbar_place_like(app: AppHandle, name: String, like: Vec<String>) -> bool {
    let Some(handle) = handle_of(&name) else { return false };
    // 8 Dec (Tsa, Test03: a Fullscreen profile's login screen was moved into Login 2's stack spot
    // as it opened, then went fullscreen there, half off its screen): a client whose profile is
    // Fullscreen is never moved.
    let profile = crate::startline::profile_of_window(handle);
    if is_fullscreen(handle) || profile.as_deref().is_some_and(profile_fullscreen) {
        log::info!("{name}: Fullscreen: left where EVE opens it");
        return false;
    }
    if screen_sized(handle) {
        log::info!("{name}: as big as its screen: left where EVE opens it");
        return false;
    }
    if let Some(profile) = profile.filter(|p| crate::groupsetup::is_group_profile(p)) {
        // 1 Dec (Tsa: a PI1 client switched to Fixed Window opened top left): EVE keeps no spot
        // for a Fixed Window, so it goes where the profile's window-mode window was, inside our
        // title bar and edge: the same footprint (1920×1056 from -7,1056 → client at 1,1087).
        if !win::captioned(handle) {
            if let (Some((left, top)), Some(frame)) = (windowed_spot(&profile), win::frame(handle)) {
                let scale = win::dpi_scale(handle);
                let (title, side) = chrome(scale);
                let to = Spot { x: left + (7.0 * scale).round() as i32 + side, y: top + title, w: frame.w, h: frame.h };
                log::info!("{name}: Fixed Window in {profile}: to its profile's spot ({}, {})", to.x, to.y);
                return crate::clientwindows::place_window(handle, to);
            }
        }
        log::info!("{name}: left where its launch group's profile opens it");
        return false;
    }
    // Its own spot first (an account's login screen remembers where you put it).
    if crate::clientwindows::keeps_a_spot(&name) {
        if let Some(spot) = crate::clientwindows::remembered(&app, &name) {
            // dev.346 (Tsa: Chester came in at the DailyLogin size): a login screen is never
            // resized by us. Its size is its profile's; EVE saves whatever size it has into that
            // profile. A spot of another size: moved there, its own size kept.
            let same_size = crate::clientwindows::window_spot(handle).is_some_and(|now| now.w == spot.w && now.h == spot.h);
            if same_size {
                log::info!("{name}: to its own spot");
                return crate::clientwindows::place_in_spot(&app, &name, handle, spot);
            }
            if let Some(to) = near_spot(handle, spot) {
                log::info!("{name}: to its own spot, its own size kept ({}x{} remembered)", spot.w, spot.h);
                return crate::clientwindows::place_window(handle, to);
            }
        }
    }
    // Else near one of its account's characters. Their spot may be from the other display mode
    // (a Fixed Window spot is the bare client; a Window-mode one has Windows' title bar and
    // invisible borders), so only move it there and snap it; never take that size.
    let (Some(rect), Some(frame)) = (win::window_rect(handle), win::frame(handle)) else { return false };
    for character in like.iter().take(10) {
        let Some(spot) = crate::clientwindows::remembered(&app, character) else { continue };
        let scale = win::scale_at(Spot { x: spot.x, y: spot.y, w: frame.w, h: frame.h }).unwrap_or_else(|| win::dpi_scale(handle));
        let to = like_spot(rect, frame, spot, win::captioned(handle), scale, win::work_area(Spot { x: spot.x, y: spot.y, w: frame.w, h: frame.h }));
        log::info!("{name}: near {character}'s spot");
        return crate::clientwindows::place_window(handle, to);
    }
    false
}

/// Where a client goes for a spot remembered in the other display mode: moved there and snapped,
/// its own size kept (see `like_spot`).
pub fn near_spot(handle: isize, spot: Spot) -> Option<Spot> {
    let (rect, frame) = (win::window_rect(handle)?, win::frame(handle)?);
    let scale = win::scale_at(Spot { x: spot.x, y: spot.y, w: frame.w, h: frame.h }).unwrap_or_else(|| win::dpi_scale(handle));
    Some(like_spot(rect, frame, spot, win::captioned(handle), scale, win::work_area(Spot { x: spot.x, y: spot.y, w: frame.w, h: frame.h })))
}

/// Where a login screen goes near a character's remembered `spot`: its own size kept, its
/// visible frame (with our title bar when it's Fixed Window) snapped on that screen.
pub fn like_spot(rect: Spot, frame: Spot, spot: Spot, captioned: bool, scale: f64, work: Option<Spot>) -> Spot {
    let at = Spot { x: spot.x, y: spot.y, w: frame.w, h: frame.h };
    let (fx, fy) = match work {
        Some(work) if captioned => snap(at, work),
        Some(work) => {
            let outer = outer_on(at, work, scale);
            let (ox, oy) = snap(outer, work);
            (ox + at.x - outer.x, oy + at.y - outer.y)
        }
        None => (at.x, at.y),
    };
    Spot { x: rect.x + (fx - frame.x), y: rect.y + (fy - frame.y), w: rect.w, h: rect.h }
}

/// Patch 74: an account's login screen remembers where you put it (snapped or dragged by Windows'
/// own title bar too) once it has sat still a second. Not in its first seconds (while it's being
/// put in its spot) and not while a mouse button is down.
struct LoginWatch {
    first: Instant,
    last: Spot,
    changed: Instant,
    saved: bool,
    /// 7 Dec (Tsa: launching 15 clients, several login screens remembered EVE's own Fixed
    /// Window spot, or a size with Windows' frame on it): only a move made with the mouse
    /// (a button down while it moved) is remembered, not one EVE or Windows made by itself.
    by_hand: bool,
}

const LOGIN_SETTLE_GRACE: Duration = Duration::from_secs(6);

fn remember_moved_logins(app: &AppHandle, watch: &mut HashMap<isize, LoginWatch>) {
    let logins: Vec<(String, isize)> = crate::clipboard::open_clients().into_iter().filter(|(n, _)| n.starts_with("Login ") && crate::clientwindows::keeps_a_spot(n)).collect();
    watch.retain(|h, _| logins.iter().any(|(_, handle)| handle == h));
    let now = Instant::now();
    for (name, handle) in logins {
        let Some(rect) = crate::clientwindows::window_spot(handle) else { continue };
        let entry = watch.entry(handle).or_insert(LoginWatch { first: now, last: rect, changed: now, saved: true, by_hand: false });
        let hand = win::button_down() || DRAGGING.lock().unwrap().is_some();
        if now.duration_since(entry.first) < LOGIN_SETTLE_GRACE {
            entry.last = rect;
            continue;
        }
        if rect != entry.last {
            entry.last = rect;
            entry.changed = now;
            entry.saved = false;
            entry.by_hand |= hand;
            continue;
        }
        if entry.saved || now.duration_since(entry.changed) < Duration::from_secs(1) || hand {
            continue;
        }
        entry.saved = true;
        if !std::mem::take(&mut entry.by_hand) {
            log::info!("{name}: moved to {}x{} at {},{} by itself (EVE or Windows): not remembered", rect.w, rect.h, rect.x, rect.y);
            continue;
        }
        // dev.346: not a login screen started in a launch group's own profile (DailyLogin): its
        // window is that group's, not the account's (it saved 1040x807 as Login 3, 9, 11, 30).
        if crate::startline::profile_of_window(handle).is_some_and(|p| crate::groupsetup::is_group_profile(&p)) {
            continue;
        }
        crate::clientwindows::remember_one(app, &name, rect);
        log::info!("{name}: remembered its spot {}x{} at {},{}", rect.w, rect.h, rect.x, rect.y);
    }
}

/// The mapper's "Pop out (on top of EVE)" for this client's character.
#[tauri::command]
pub fn clientbar_popout(app: AppHandle, id: i64, name: String) -> Result<String, String> {
    if crate::clienttools::on() {
        return ask_app(serde_json::json!({ "do": "popout", "id": id, "name": name }), "the mapper's pop-out");
    }
    if !crate::incognito::is_public_name(&name) || !crate::incognito::is_public_id(id.max(0) as u64) {
        return Err(format!("{name} is incognito (not on your SeAT accounts or mapper login), so the mapper doesn't get it."));
    }
    let view = crate::main_view(&app).ok_or("the mapper isn't open in the app")?;
    let on_mapper = view.url().ok().is_some_and(|u| u.path().starts_with("/maps/"));
    if !on_mapper {
        return Err("Open your map in the app first, then try again.".into());
    }
    let detail = serde_json::json!({ "id": id, "name": name });
    view.eval(format!("window.dispatchEvent(new CustomEvent('devils-rage-app:popout', {{ detail: {detail} }}));")).map_err(|e| e.to_string())?;
    Ok(format!("Asked the mapper for {name}'s pop-out."))
}

/// Devil's Peepshow: hand a request to the Devils app (cameras, pop-outs and its pages are its).
fn ask_app(message: serde_json::Value, what: &str) -> Result<String, String> {
    use crate::mailbox::{running, send, To};
    if !running(To::App) {
        return Err(format!("Open the Devils Rage app for {what}: Peepshow doesn't share anything off this PC by itself."));
    }
    if !send(To::App, message) {
        return Err("Couldn't reach the Devils Rage app.".into());
    }
    Ok("Asked the Devils Rage app.".into())
}

/// Experiment (Tsa, 17 Nov): resize a Fixed Window client to `width`×`height` without restarting,
/// keeping its top-left. EVE may or may not keep that size; nothing is written to its files.
#[tauri::command]
pub fn clientbar_resize_live(name: String, width: i32, height: i32) -> Result<String, String> {
    if !(640..=7680).contains(&width) || !(480..=4320).contains(&height) {
        return Err("That size is outside 640×480 – 7680×4320.".into());
    }
    let handle = handle_of(&name).ok_or("that client isn't open")?;
    if win::captioned(handle) {
        return Err("That's for Fixed Window clients.".into());
    }
    let rect = win::window_rect(handle).ok_or("restore the client first (it's minimised)")?;
    note_ours(handle);
    win::resize(handle, Spot { x: rect.x, y: rect.y, w: width, h: height });
    std::thread::sleep(Duration::from_millis(600));
    let now = win::client_size(handle).unwrap_or((0, 0));
    Ok(if now == (width, height) {
        format!("{name} is {width}×{height} now. If EVE keeps it after a while (and after a restart), we don't need the restart step.")
    } else {
        format!("Windows says {}×{} now: EVE didn't take {width}×{height}.", now.0, now.1)
    })
}

/// This client's details for the bar's ⚙.
#[tauri::command]
pub fn clientbar_info(app: AppHandle, name: String) -> serde_json::Value {
    checked_in(&name);
    load_locked(&app);
    let handle = handle_of(&name);
    let floating = settings(&app).floating.contains(&name);
    let frame = handle.and_then(win::frame);
    serde_json::json!({
        "name": name,
        "open": handle.is_some(),
        "locked": locked(&name),
        "frame": frame.map(|f| serde_json::json!({ "x": f.x, "y": f.y, "w": f.w, "h": f.h })),
        "windowMode": handle.map(win::captioned),
        "size": handle.and_then(win::client_size).map(|(w, h)| serde_json::json!({ "w": w, "h": h })),
        "floating": floating,
        "style": handle.map(|h| style_of(&app, &name, h)),
        "remembered": settings(&app).bare.contains(&name),
        "remembers": crate::clientwindows::keeps_a_spot(&name),
        "profile": handle.and_then(crate::startline::settings_folder_of_window),
        "maximised": handle.is_some_and(win::zoomed),
        "titleBar": MODES.lock().unwrap().as_ref().and_then(|m| m.get(&name).copied()).map(|(on, top, _)| serde_json::json!({ "on": on, "top": top })),
    })
}

#[tauri::command]
pub fn clientbar_lock(app: AppHandle, name: String, locked: bool) {
    load_locked(&app);
    // On a launch group's own profile the lock is the profile's: every client started with it.
    let profile_key = handle_of(&name).and_then(crate::startline::profile_of_window).filter(|p| crate::groupsetup::is_group_profile(p)).map(|p| format!("profile:{p}"));
    let keys: Vec<String> = std::iter::once(name).chain(profile_key).collect();
    {
        let mut guard = LOCKED.lock().unwrap();
        let set = guard.get_or_insert_with(HashSet::new);
        for k in &keys {
            if locked {
                set.insert(k.clone());
            } else {
                set.remove(k);
            }
        }
    }
    change(&app, |s| {
        for k in &keys {
            if locked {
                s.locked.insert(k.clone());
            } else {
                s.locked.remove(k);
            }
        }
    });
}

/// Which buttons the bars show (⚙ → Buttons on the bar).
#[tauri::command]
pub fn clientbar_buttons(app: AppHandle, buttons: Vec<String>) -> Result<(), String> {
    let mut picked: Vec<String> = BUTTONS.iter().filter(|b| buttons.iter().any(|x| x == *b)).map(|b| b.to_string()).collect();
    picked.dedup();
    change(&app, |s| s.buttons = picked);
    Ok(())
}

/// 22 Nov: a bar's script error goes into the log (a bar has no console anyone can see).
#[tauri::command]
pub fn clientbar_js_error(name: String, text: String) {
    log::warn!("client bar {name}: script error: {}", text.chars().take(400).collect::<String>());
}

/// A menu opened or closed: the bar grows to fit it.
#[tauri::command]
pub fn clientbar_menu(window: tauri::WebviewWindow, height: Option<f64>) {
    let label = window.label().to_string();
    // 7 Dec: the native bars' shared menu: sized to fit and shown, or hidden.
    if label == MENU {
        match height {
            Some(h) => {
                let _ = window.set_size(LogicalSize::new(300.0, h.clamp(40.0, 900.0)));
                let _ = window.show();
                let _ = window.set_focus();
            }
            None => {
                let _ = window.hide();
                *MENU_FOR.lock().unwrap() = None;
            }
        }
        return;
    }
    let mut guard = TALL.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    match height {
        Some(h) => {
            map.insert(label, h.clamp(BAR_H, 900.0));
        }
        None => {
            map.remove(&label);
        }
    }
}

/// The see-through outline shown while dragging: where the client will land (grey and filled
/// when it will snap there, like Windows' snap preview). Moving it is cheap, so it keeps up with
/// the mouse; the client itself moves once, when let go.
const GHOST: &str = "dragghost";

fn ghost(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    if let Some(window) = app.get_webview_window(GHOST) {
        return Some(window);
    }
    let window = WebviewWindowBuilder::new(app, GHOST, WebviewUrl::App("ghost.html".into()))
        .title("move preview")
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .shadow(false)
        .resizable(false)
        .focused(false)
        .visible(false)
        .build()
        .map_err(|err| log::warn!("couldn't open the move preview: {err}"))
        .ok()?;
    let _ = window.set_ignore_cursor_events(true);
    Some(window)
}

/// ✥ pressed: an outline follows the mouse while its button is held (snapping shown in grey);
/// let go and the client moves there once, at its exact size, and is remembered at its new spot.
#[tauri::command]
pub fn clientbar_drag(app: AppHandle, name: String) -> Result<(), String> {
    load_locked(&app);
    if locked(&name) {
        return Err("This client is locked in place (⚙ → Unlock).".into());
    }
    let handle = handle_of(&name).ok_or("that client is closed")?;
    let rect0 = win::window_rect(handle).ok_or("that client is minimised")?;
    let frame0 = win::frame(handle).ok_or("that client is minimised")?;
    let mouse0 = win::cursor().ok_or("no mouse position")?;
    // A Fixed Window client snaps with our title bar and edge round it (1918×1024 → 1920×1056).
    let scale = win::dpi_scale(handle);
    let framed = !win::captioned(handle) && !settings(&app).floating.contains(&name);
    // On a screen with another scaling our title bar has another height: looked up where it is now.
    let outer_at = move |frame: Spot| match win::work_area(frame) {
        Some(work) if framed => outer_on(frame, work, win::scale_at(frame).unwrap_or(scale)),
        _ if framed => outer_of(frame, scale),
        _ => frame,
    };
    let outer0 = outer_at(frame0);
    *DRAGGING.lock().unwrap() = Some(name.clone());
    std::thread::Builder::new()
        .name("client-drag".into())
        .spawn(move || {
            let outline = ghost(&app);
            let mut last = mouse0;
            let mut target = outer0;
            // The picture inside it: how far in from the outline's top-left.
            let mut inside = (frame0.x - outer0.x, frame0.y - outer0.y);
            let mut moved = false;
            let mut snapping: Option<bool> = None;
            let mut placed: Option<Spot> = None;
            // Up to 10 minutes of holding; stops the moment the button is let go.
            for _ in 0..(10 * 60 * 250) {
                if !win::button_down() {
                    break;
                }
                if let Some(now) = win::cursor() {
                    if now != last {
                        last = now;
                        let (dx, dy) = (now.0 - mouse0.0, now.1 - mouse0.1);
                        moved |= dx.abs() > 3 || dy.abs() > 3;
                        if moved {
                            let here = Spot { x: frame0.x + dx, y: frame0.y + dy, ..frame0 };
                            let raw = outer_at(here);
                            inside = (here.x - raw.x, here.y - raw.y);
                            let (sx, sy) = win::work_area(raw).map_or((raw.x, raw.y), |work| snap(raw, work));
                            target = Spot { x: sx, y: sy, ..raw };
                            if let Some(window) = &outline {
                                let snaps = (sx, sy) != (raw.x, raw.y);
                                if snapping != Some(snaps) {
                                    snapping = Some(snaps);
                                    let _ = window.eval(format!("window.mode && window.mode({snaps}, {})", serde_json::Value::String(name.clone())));
                                }
                                if placed != Some(target) {
                                    if placed.is_none() || placed.is_some_and(|p| p.w != target.w || p.h != target.h) {
                                        let _ = window.set_size(tauri::PhysicalSize::new(target.w.max(1) as u32, target.h.max(1) as u32));
                                    }
                                    let _ = window.set_position(PhysicalPosition::new(target.x, target.y));
                                    if placed.is_none() {
                                        let _ = window.show();
                                    }
                                    placed = Some(target);
                                }
                            }
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(4));
            }
            if let Some(window) = &outline {
                let _ = window.hide();
            }
            if moved {
                let to = Spot { x: rect0.x + (target.x + inside.0 - frame0.x), y: rect0.y + (target.y + inside.1 - frame0.y), w: rect0.w, h: rect0.h };
                crate::clientwindows::place_window(handle, to);
                crate::clientwindows::remember_one(&app, &name, to);
            }
            *DRAGGING.lock().unwrap() = None;
            crate::capture::focus_handle(handle);
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Ask a client window to close (its ✕ / Alt+F4); EVE may ask to confirm.
pub fn close_window(handle: isize) -> bool {
    win::close(handle)
}

/// A Fixed Window client: our title bar (false) or the small floating bar (true).
#[tauri::command]
pub fn clientbar_floating(app: AppHandle, name: String, on: bool) {
    change(&app, |s| {
        if on {
            s.floating.insert(name);
        } else {
            s.floating.remove(&name);
        }
    });
}

/// The Devil's window mode (windowfix.rs): close the client, switch its profile to Fixed Window at
/// `width`×`height` (or back to Window mode), and put it in the same spot when it opens again.
#[tauri::command]
pub fn clientbar_window_mode(app: AppHandle, name: String, to_fixed: bool, width: i64, height: i64, floating: bool, profile: Option<String>, with_others: Option<bool>) -> Result<String, String> {
    if !(640..=7680).contains(&width) || !(480..=4320).contains(&height) {
        return Err("That size is outside 640×480 – 7680×4320.".into());
    }
    let handle = handle_of(&name).ok_or("that client isn't open")?;
    // 21 Nov: the profile this client really uses (no /settingsprofile = settings_Default). Every
    // open client in the same profile writes it again when it closes (last one closed wins), so
    // they all have to close before the change, or it's undone.
    let hint = profile.filter(|p| crate::profiles::safe_name(p));
    let known = crate::startline::settings_folder_of_window(handle).filter(|p| crate::profiles::safe_name(p));
    let folder = known.clone().or(hint.clone());
    let others = folder.as_deref().map(|f| sharing_clients(&name, f)).unwrap_or_default();
    if !others.is_empty() && with_others != Some(true) {
        let folder = folder.unwrap_or_default();
        return Err(format!(
            "settings_{folder} is also used by {} (open now). Each client writes that profile again when it closes, so the change would be undone. Close them too (the button below), or give this account its own profile first (Your accounts).",
            others.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ")
        ));
    }
    let mut clients = vec![(name.clone(), handle)];
    clients.extend(others);
    let mut targets = Vec::new();
    for (client, h) in clients {
        let Some(frame) = win::frame(h) else {
            return Err(format!("restore {client} first (it's minimised)"));
        };
        let scale = app.get_webview_window(&label_for(&client)).and_then(|w| w.scale_factor().ok()).unwrap_or(1.0);
        let (top, side) = chrome(scale);
        let framed_now = !win::captioned(h) && !settings(&app).floating.contains(&client);
        let to = if to_fixed {
            // The window's spot (title bar included) becomes our title bar + the client inside it.
            // Already without Windows' frame (ours, 21 Nov): the picture stays exactly where it is.
            let (x, y) = if is_bare(h) || floating { (frame.x, frame.y) } else { (frame.x + side, frame.y + top) };
            Spot { x, y, w: width as i32, h: height as i32 }
        } else {
            // Windows' title bar goes where ours was. w/h 0: a visible-frame spot, sized by EVE.
            let (x, y) = if framed_now { (frame.x - side, frame.y - top) } else { (frame.x, frame.y) };
            Spot { x, y, w: 0, h: 0 }
        };
        targets.push((client, h, to));
    }
    change(&app, |s| {
        for (client, _, _) in &targets {
            if floating {
                s.floating.insert(client.clone());
            } else {
                s.floating.remove(client);
            }
            // Back to EVE's Window mode: with Windows' frame (not taken off again on sight).
            if !to_fixed {
                s.bare.remove(client);
            }
        }
    });
    let count = targets.len();
    crate::windowfix::run(app, targets, to_fixed, width, height, known, hint)?;
    Ok(if count > 1 {
        format!("Closing {count} clients… (if EVE asks, pick Quit). The app changes their profile once they're all closed and tells you when to launch them again.")
    } else {
        format!("Closing {name}… (if EVE asks, pick Quit). The app changes its profile once it's closed and tells you when to launch it again.")
    })
}

/// The other open clients (login screens too) that use this settings profile folder.
fn sharing_clients(name: &str, folder: &str) -> Vec<(String, isize)> {
    crate::clipboard::open_clients()
        .into_iter()
        .filter(|(n, h)| n != name && crate::startline::settings_folder_of_window(*h).is_some_and(|p| p.eq_ignore_ascii_case(folder)))
        .collect()
}

/// 21 Nov: which profile folder this client uses and who else has it open right now, so the
/// window-mode menu can say so before anything closes.
#[tauri::command]
pub fn clientbar_profile_sharers(name: String) -> serde_json::Value {
    let Some(handle) = handle_of(&name) else { return serde_json::json!({}) };
    let folder = crate::startline::settings_folder_of_window(handle).filter(|p| crate::profiles::safe_name(p));
    let others: Vec<String> = folder.as_deref().map(|f| sharing_clients(&name, f)).unwrap_or_default().into_iter().map(|(n, _)| n).collect();
    serde_json::json!({ "profile": folder, "others": others })
}

#[tauri::command]
pub fn clientbar_minimize(name: String) -> Result<(), String> {
    let handle = handle_of(&name).ok_or("that client is closed")?;
    win::minimize(handle);
    Ok(())
}

#[tauri::command]
pub fn clientbar_close(name: String) -> Result<(), String> {
    let handle = handle_of(&name).ok_or("that client is already closed")?;
    win::close(handle);
    Ok(())
}

/// 28 Nov (Tsa: "Lets add a close all client to peepshow"): ask every EVE client to close, as
/// the taskbar's "Close all windows" or each title bar's ✕ would. EVE may ask each one to
/// confirm. Nothing is typed or clicked inside EVE. Returns how many were asked.
#[tauri::command]
pub fn close_all_clients() -> usize {
    let clients = crate::clipboard::open_clients();
    for (_, handle) in &clients {
        win::close(*handle);
    }
    log::info!("clients: asked all {} EVE clients to close", clients.len());
    clients.len()
}

/// The open clients of one settings profile.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ProfileClients {
    /// `None`: which profile they use couldn't be read, so they're never closed as a group.
    pub profile: Option<String>,
    /// Characters in the game.
    pub in_game: Vec<String>,
    /// How many sit at the login or character-select screen.
    pub at_login: usize,
}

/// Groups (name, profile, at the login screen?) by profile, the most clients first and the
/// unknown ones last.
fn by_profile(clients: impl IntoIterator<Item = (String, Option<String>, bool)>) -> Vec<ProfileClients> {
    let mut groups: Vec<ProfileClients> = Vec::new();
    for (name, profile, login) in clients {
        let same = |g: &ProfileClients| match (&g.profile, &profile) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            (None, None) => true,
            _ => false,
        };
        let at = groups.iter().position(same).unwrap_or_else(|| {
            groups.push(ProfileClients { profile: profile.clone(), in_game: Vec::new(), at_login: 0 });
            groups.len() - 1
        });
        if login {
            groups[at].at_login += 1;
        } else {
            groups[at].in_game.push(name);
        }
    }
    groups.sort_by_key(|g| (g.profile.is_none(), std::cmp::Reverse(g.in_game.len() + g.at_login), g.profile.clone()));
    groups
}

/// 29 Dec (Tsa: 32 daily-login clients to close, and the one he plays to keep): which profiles
/// are open, and with how many clients.
#[tauri::command]
pub fn open_profiles() -> Vec<ProfileClients> {
    let logins = crate::clipboard::open_login_windows();
    by_profile(crate::clipboard::open_clients().into_iter().map(|(name, handle)| (name, crate::startline::settings_folder_of_window(handle), logins.contains(&handle))))
}

/// Asks every client of one profile to close, as each one's ✕ would. Returns how many were asked.
#[tauri::command]
pub fn close_profile_clients(profile: String) -> usize {
    // No client is called "": everyone in the profile.
    let clients = sharing_clients("", &profile);
    for (_, handle) in &clients {
        win::close(*handle);
    }
    log::info!("clients: asked the {} EVE clients in settings_{profile} to close", clients.len());
    clients.len()
}

/// Back to the client after using the bar (the bar took the focus when clicked).
#[tauri::command]
pub fn clientbar_focus_client(name: String) {
    crate::capture::focus_client(&name);
}

/// Open one of the app's own pages in the main window (from the bar's ⚙).
#[tauri::command]
pub fn clientbar_open_page(app: AppHandle, page: String) -> Result<(), String> {
    const PAGES: &[&str] = &["setups.html", "profiles.html", "tuning.html", "launch.html", "newgroup.html", "index.html", "youraccounts.html"];
    if !PAGES.contains(&page.as_str()) {
        return Err("not one of the app's pages".into());
    }
    // 22 Nov: Setups is Peepshow's own page; the rest are the Devils app's.
    if crate::clienttools::on() {
        if page == "setups.html" {
            std::thread::spawn(|| crate::clienttools::open_window(Some("setups.html".into())));
            return Ok(());
        }
        return ask_app(serde_json::json!({ "do": "page", "page": page }), "that page").map(|_| ());
    }
    if page == "setups.html" && crate::clienttools::peepshow_owns() {
        crate::mailbox::send(crate::mailbox::To::Peepshow, serde_json::json!({ "do": "show", "page": "setups.html" }));
        return Ok(());
    }
    // 7 Dec (Tsa: Client tuning "404 not found"): the app's own page, whatever site its window
    // shows now (it was joined onto the current address, so from SeAT it asked SeAT for it).
    crate::go(&app, crate::app_url(&page));
    if let Some(window) = app.get_window(crate::MAIN_WINDOW) {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Spot = Spot { x: 0, y: 0, w: 3840, h: 2112 };

    #[test]
    fn open_clients_are_grouped_by_their_profile() {
        let client = |name: &str, profile: Option<&str>, login| (name.to_string(), profile.map(str::to_string), login);
        let mut open = vec![client("MarioSquirrel", Some("10"), false), client("Login 40", None, true)];
        open.extend((1..=32).map(|n| client(&format!("Login {n}"), Some(if n == 1 { "dailylogin" } else { "DailyLogin" }), true)));
        let groups = by_profile(open);
        assert_eq!(groups.len(), 3);
        assert_eq!((groups[0].at_login, groups[0].in_game.len()), (32, 0));
        assert_eq!((groups[1].profile.as_deref(), groups[1].in_game.as_slice()), (Some("10"), ["MarioSquirrel".to_string()].as_slice()));
        // Not known which profile: last, and apart from the rest.
        assert_eq!((groups[2].profile.as_deref(), groups[2].at_login), (None, 1));
    }

    #[test]
    fn a_login_screen_near_a_fixed_characters_spot_keeps_its_size() {
        let work = Spot { x: 0, y: 0, w: 3840, h: 2112 };
        // Tsawind is Fixed Window: his spot is the bare 1918x1024 client under our title bar.
        let tsawind = Spot { x: 1, y: 31, w: 1918, h: 1024 };
        // A Window-mode login screen (Windows' 7 px invisible borders round its frame) goes to the
        // corner as it is, not squeezed into Tsawind's rectangle (that gave 1902x985).
        let rect = Spot { x: 493, y: 500, w: 1934, h: 1063 };
        let frame = Spot { x: 500, y: 500, w: 1920, h: 1056 };
        assert_eq!(like_spot(rect, frame, tsawind, true, 1.0, Some(work)), Spot { x: -7, y: 0, w: 1934, h: 1063 });
        // A Fixed Window login screen goes under room for our title bar.
        let fixed = Spot { x: 500, y: 500, w: 1918, h: 1024 };
        assert_eq!(like_spot(fixed, fixed, tsawind, false, 1.0, Some(work)), Spot { x: 1, y: 31, w: 1918, h: 1024 });
    }

    // 22 Nov, before the stable release: the bar's placement in each window mode.
    const MONITOR: Spot = Spot { x: 0, y: 0, w: 3840, h: 2112 };

    #[test]
    fn window_mode_bar_sits_on_windows_title_bar_clear_of_its_buttons() {
        let frame = Spot { x: 100, y: 200, w: 1920, h: 1056 };
        let width = bar_width(&default_buttons());
        let place = place_for(frame, true, false, Some(MONITOR), "right", 1.0, width, BAR_H);
        assert!(!place.frame);
        assert_eq!(place.y, frame.y);
        let (right_x, _) = bar_spot(frame, "right", 1.0, width);
        assert_eq!(place.x, right_x - CAPTION_BUTTONS as i32);
        // Floating is only for frameless clients: Window mode ignores it.
        assert_eq!(place_for(frame, true, true, Some(MONITOR), "right", 1.0, width, BAR_H), place);
    }

    #[test]
    fn our_title_bar_unless_someone_chose_windows() {
        let gets = |s: &BarSettings, name: &str, profile: Option<&str>| opens_with_ours(s, name, profile, false, true);
        // Settings from before the switch: on.
        let old: BarSettings = serde_json::from_str(r#"{"framed":["Tsawind","profile:7"]}"#).unwrap();
        assert!(old.ours);
        assert!(gets(&old, "Luigi", Some("profile:10")) && gets(&old, "Login 4", None));
        assert!(!gets(&old, "Tsawind", Some("profile:1")) && !gets(&old, "Luigi", Some("profile:7")));
        // Not before its profile is known, unless it was picked by name.
        assert!(!opens_with_ours(&old, "Luigi", None, false, false));
        // No bar on it, or Windows' for everyone: its frame stays.
        let no_bar = BarSettings { off: ["Luigi".to_string()].into(), bare: ["Luigi".to_string()].into(), ..Default::default() };
        assert!(!gets(&no_bar, "Luigi", None));
        let windows = BarSettings { ours: false, bare: ["Luigi".to_string()].into(), ..Default::default() };
        assert!(!gets(&windows, "Tsawind", Some("profile:1")) && !opens_with_ours(&windows, "Tsawind", Some("profile:PI1"), true, true));
        // Switched to Fixed on its own afterwards: that one is ours.
        assert!(gets(&windows, "Luigi", None));
    }

    #[test]
    fn only_a_frameless_client_covering_its_screen_is_fullscreen() {
        let screen = Spot { x: 0, y: 0, w: 3840, h: 2160 };
        // EVE's Fullscreen, or a Fixed Window the size of the screen.
        assert!(covers_screen(false, screen, screen));
        // The left screen's Fixed Window 1920×1440, and a stack client: not fullscreen.
        assert!(!covers_screen(false, Spot { x: -3840, y: 0, w: 1920, h: 1440 }, Spot { x: -3840, ..screen }));
        assert!(!covers_screen(false, Spot { x: 1, y: 1087, w: 1918, h: 1024 }, screen));
        // A maximised window with Windows' title bar is still a window.
        assert!(!covers_screen(true, Spot { x: -8, y: -8, w: 3856, h: 2176 }, screen));
    }

    #[test]
    fn fixed_gets_our_title_bar_and_edge_round_the_picture() {
        let picture = Spot { x: 1, y: 31, w: 1918, h: 1024 };
        let place = place_for(picture, false, false, Some(MONITOR), "right", 1.0, 300.0, BAR_H);
        assert_eq!(place, Place { frame: true, x: 0, y: 0, w: 1920, h: 1056, top: 31 });
        assert_eq!(outer_of(picture, 1.0), Spot { x: 0, y: 0, w: 1920, h: 1056 });
        // At 150 %: a 47 px title bar.
        let big = place_for(Spot { x: 1, y: 47, w: 1918, h: 1024 }, false, false, Some(MONITOR), "right", 1.5, 300.0, BAR_H);
        assert_eq!((big.frame, big.y, big.top, big.h), (true, 0, 47, 1024 + 47 + 1));
    }

    #[test]
    fn fixed_flush_against_the_top_falls_back_to_the_small_bar() {
        let picture = Spot { x: 0, y: 0, w: 1918, h: 1024 };
        let place = place_for(picture, false, false, Some(MONITOR), "right", 1.0, 300.0, BAR_H);
        assert!(!place.frame);
        assert_eq!(place.top, 0);
    }

    /// 31 Dec: on a real window: Windows' title bar kept under ours, moved, taken off, put back:
    /// the picture never moves or changes size by itself.
    #[cfg(windows)]
    #[test]
    fn a_kept_title_bar_on_a_real_window() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DispatchMessageW, PeekMessageW, MSG, PM_REMOVE, WS_OVERLAPPEDWINDOW, WS_VISIBLE};
        let (tx, rx) = std::sync::mpsc::channel::<isize>();
        std::thread::spawn(move || {
            let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
            // SAFETY: a plain window of a class Windows has, pumped on the thread that made it.
            unsafe {
                let h = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 60, 60, 640, 420, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
                let _ = tx.send(h as isize);
                let until = Instant::now() + Duration::from_secs(20);
                while Instant::now() < until {
                    let mut msg: MSG = std::mem::zeroed();
                    while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        });
        let h = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(h != 0);
        let say = |text: String| {
            use std::io::Write;
            let _ = writeln!(std::io::stderr(), "{text}");
        };
        let picture = win::client_on_screen(h).unwrap();
        let (style, ex) = win::styles(h);
        assert!(win::captioned(h) && !win::kept(h));

        assert!(win::restyle(h, win::ours_style(style, true), ex & !win::EX_FRAME_BITS, picture));
        assert!(win::kept(h) && !win::captioned(h));
        assert_eq!(win::client_on_screen(h), Some(picture));
        assert_eq!((win::window_rect(h), win::frame(h)), (Some(picture), Some(picture)));
        let outer = win::outer_for(h, picture);
        let mut seen = windows::Win32::Foundation::RECT::default();
        // SAFETY: DWM fills a RECT for our own window.
        let _ = unsafe { windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(windows::Win32::Foundation::HWND(h as *mut core::ffi::c_void), windows::Win32::Graphics::Dwm::DWMWA_EXTENDED_FRAME_BOUNDS, &mut seen as *mut _ as *mut core::ffi::c_void, 16) };
        say(format!("kept title bar: picture {picture:?}, window {outer:?}, seen {},{} to {},{}", seen.left, seen.top, seen.right, seen.bottom));
        // Its title bar is there above the picture, and no higher than ours.
        assert!(picture.y - outer.y >= 15 && picture.y - outer.y <= TITLE as i32, "{outer:?} round {picture:?}");

        // Moved by its spot, as Peepshow does: the picture lands exactly there, at its own size.
        let to = Spot { x: 210, y: 180, ..picture };
        assert!(crate::clientwindows::place_window(h, to));
        assert_eq!(win::client_on_screen(h), Some(to));
        assert_eq!(crate::clientwindows::window_spot(h), Some(to));

        // Nothing of Windows' (Floating), and the title bar back under ours.
        assert!(win::restyle(h, win::ours_style(win::styles(h).0, false), ex & !win::EX_FRAME_BITS, to));
        assert!(!win::kept(h) && !win::captioned(h));
        assert_eq!(win::client_on_screen(h), Some(to));
        assert!(win::restyle(h, win::ours_style(win::styles(h).0, true), ex & !win::EX_FRAME_BITS, to));
        assert!(win::kept(h));
        assert_eq!(win::client_on_screen(h), Some(to));

        // Peepshow closes: the whole frame again, resizing edges and all.
        assert!(win::frame_back(h, style & win::FRAME_BITS, ex & win::EX_FRAME_BITS));
        std::thread::sleep(Duration::from_millis(300));
        assert!(win::captioned(h) && !win::kept(h));
        assert_eq!(win::styles(h).0 & win::FRAME_BITS, style & win::FRAME_BITS);
        assert_eq!(win::client_on_screen(h), Some(to));
    }

    #[test]
    fn a_kept_windows_title_bar_goes_round_the_picture() {
        // EVE's Window mode: title bar and resizing edges. Ours: the title bar alone, or nothing.
        assert!(!kept_style(0x14CF_0000));
        assert!(kept_style(0x14CF_0000 & !(0x0004_0000 | 0x0001_0000)));
        assert!(!kept_style(0x1400_0000));
        let (outer, now) = (Spot { x: -2, y: 5, w: 1924, h: 1053 }, Spot { x: 1, y: 31, w: 1918, h: 1024 });
        assert_eq!(grown(now, outer, now), outer);
        let to = grown(Spot { x: 1921, y: 1087, w: 1918, h: 1024 }, outer, now);
        assert_eq!(to, Spot { x: 1918, y: 1061, w: 1924, h: 1053 });
        // On by default, also for settings saved before there was a switch.
        assert!(serde_json::from_str::<BarSettings>(r#"{"every":true}"#).unwrap().keep_windows);
    }

    #[test]
    fn a_full_height_client_at_200_percent_gets_our_title_bar() {
        // Dagwar, 31 Dec: 1916×2004 on a 4K TV at 200 % with a 96 px taskbar, put 31 px down.
        let work = Spot { x: 0, y: 0, w: 3840, h: 2064 };
        let stuck = Spot { x: 1, y: 31, w: 1916, h: 2004 };
        assert!(!place_for(stuck, false, false, Some(work), "right", 2.0, 300.0, BAR_H).frame);
        let to = nudge_for_title_bar(stuck, work, 2.0).unwrap();
        assert_eq!(to, Spot { x: 1, y: 59, w: 1916, h: 2004 });
        let place = place_for(to, false, false, Some(work), "right", 2.0, 300.0, BAR_H);
        assert_eq!(place, Place { frame: true, x: 0, y: 0, w: 1918, h: 2064, top: 59 });
        assert_eq!(nudge_for_title_bar(to, work, 2.0), None);
        // Left where Windows' own bar had it (58 px): the same.
        assert!(place_for(Spot { x: 2, y: 58, ..stuck }, false, false, Some(work), "right", 2.0, 300.0, BAR_H).frame);
        // With room to spare: the full height.
        assert_eq!(place_for(Spot { y: 300, h: 900, ..stuck }, false, false, Some(work), "right", 2.0, 300.0, BAR_H).top, 62);
    }

    #[test]
    fn each_screen_gets_the_title_bar_of_its_own_scaling() {
        // Dagwar: the main TV at 200 %, the second at 100 % to its right.
        let main = Spot { x: 0, y: 0, w: 3840, h: 2064 };
        let second = Spot { x: 3840, y: 0, w: 3840, h: 2112 };
        let picture = Spot { x: 1, y: 59, w: 1916, h: 2004 };
        assert_eq!(outer_on(picture, main, 2.0), Spot { x: 0, y: 0, w: 1918, h: 2064 });
        let to = like_spot(picture, picture, Spot { x: 3850, y: 40, ..picture }, false, 1.0, Some(second));
        assert_eq!((to.x, to.y), (3841, 31));
        let place = place_for(to, false, false, Some(second), "right", 1.0, 300.0, BAR_H);
        assert_eq!((place.frame, place.y, place.top), (true, 0, 31));
        let back = like_spot(to, to, Spot { x: 5, y: 40, ..to }, false, 2.0, Some(main));
        assert_eq!((back.x, back.y), (1, 59));
        assert!(place_for(back, false, false, Some(main), "right", 2.0, 300.0, BAR_H).frame);
    }

    #[test]
    fn floating_is_the_small_bar_over_the_top_edge() {
        let picture = Spot { x: 1, y: 31, w: 1918, h: 1024 };
        let width = bar_width(&default_buttons());
        let place = place_for(picture, false, true, Some(MONITOR), "right", 1.0, width, BAR_H);
        assert!(!place.frame);
        assert_eq!((place.x, place.y), bar_spot(picture, "right", 1.0, width));
    }

    #[test]
    fn a_folded_bar_keeps_its_close_button_where_it_was() {
        let frame = Spot { x: 100, y: 200, w: 1920, h: 1056 };
        let width = bar_width(&default_buttons());
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for corner in ["left", "center", "right"] {
                let whole = place_for(frame, true, false, Some(MONITOR), corner, scale, width, BAR_H);
                let small = folded(whole, scale);
                assert_eq!(small.x + small.w, whole.x + whole.w, "{corner} at {scale}");
                assert_eq!(small.w, (BAR_MINI_W * scale).round() as i32);
                assert_eq!(small.y, whole.y);
            }
        }
        // Our title bar never folds.
        let title = place_for(Spot { x: 1, y: 31, w: 1918, h: 1024 }, false, false, Some(MONITOR), "right", 1.0, width, BAR_H);
        assert_eq!(folded(title, 1.0), title);
    }

    #[test]
    fn window_sizes_outside_what_eve_takes_are_refused() {
        assert!(size_ok(1918, 1024).is_ok());
        assert!(size_ok(640, 480).is_ok());
        assert!(size_ok(7680, 4320).is_ok());
        assert!(size_ok(639, 1024).is_err());
        assert!(size_ok(1918, 479).is_err());
        assert!(size_ok(7681, 1024).is_err());
    }

    #[test]
    fn snaps_to_corners_edges_and_middle_lines() {
        let client = |x, y| Spot { x, y, w: 1920, h: 1056 };
        assert_eq!(snap(client(30, -20), WORK), (0, 0));
        assert_eq!(snap(client(1890, 1080), WORK), (1920, 1056));
        // right edge: 3840 - 1920 = 1920 (same as the middle line here)
        assert_eq!(snap(client(1960, 0), WORK), (1920, 0));
        // nothing near: stays
        assert_eq!(snap(client(700, 500), WORK), (700, 500));
    }

    #[test]
    fn snaps_each_axis_on_its_own() {
        let small = Spot { x: 980, y: 300, w: 900, h: 600 };
        // x near the middle line minus its width (1920 - 900 = 1020); y near nothing.
        assert_eq!(snap(small, WORK), (1020, 300));
    }

    #[test]
    fn snaps_on_a_monitor_left_of_the_main_one() {
        let work = Spot { x: -3840, y: 0, w: 3840, h: 2112 };
        let c = Spot { x: -3800, y: 1040, w: 1918, h: 1024 };
        assert_eq!(snap(c, work), (-3840, 1056));
    }

    #[test]
    fn bar_sits_past_the_neocom_or_centered_or_right() {
        let f = Spot { x: 0, y: 0, w: 1920, h: 1056 };
        assert_eq!(bar_spot(f, "left", 1.0, BAR_W), (64, 0));
        assert_eq!(bar_spot(f, "center", 1.0, BAR_W), (810, 0));
        assert_eq!(bar_spot(f, "right", 1.0, BAR_W), (1612, 0));
        assert_eq!(bar_spot(f, "right", 1.0, BAR_MINI_W), (1812, 0));
        assert_eq!(bar_spot(f, "left", 1.5, BAR_W), (96, 0));
    }

    #[test]
    fn every_client_by_default_and_old_settings_move_to_the_right() {
        let fresh = BarSettings::default();
        assert!(fresh.every && fresh.corner == "right");
        let old: BarSettings = serde_json::from_str(r#"{"clients":["Tsawind"],"corner":"left"}"#).unwrap();
        let old = old.upgrade();
        assert!(old.every);
        assert_eq!(old.corner, "right");
        let kept: BarSettings = serde_json::from_str(r#"{"every":false,"clients":["Tsawind"],"corner":"left","version":1}"#).unwrap();
        assert_eq!(kept.clone().upgrade().corner, "left");
        assert!(!kept.upgrade().every);
    }

    #[test]
    fn fixed_window_1918_gets_our_title_bar_and_fills_a_4k_quarter() {
        let work = Spot { x: 0, y: 0, w: 3840, h: 2112 };
        let client = Spot { x: 1921, y: 1087, w: 1918, h: 1024 };
        let p = place_for(client, false, false, Some(work), "right", 1.0, BAR_W, BAR_H);
        assert!(p.frame);
        assert_eq!((p.x, p.y, p.w, p.h, p.top), (1920, 1056, 1920, 1056, 31));
        // dropped near the bottom-right quarter: the whole 1920×1056 snaps there
        let outer = outer_of(Spot { x: 1950, y: 1070, ..client }, 1.0);
        assert_eq!(snap(outer, work), (1920, 1056));
    }

    #[test]
    fn small_bar_when_there_is_no_room_above_or_a_windows_title_bar() {
        let work = Spot { x: 0, y: 0, w: 3840, h: 2112 };
        let tsawind = Spot { x: 0, y: 0, w: 1920, h: 1056 };
        let p = place_for(tsawind, false, false, Some(work), "right", 1.0, BAR_W, BAR_H);
        assert!(!p.frame);
        assert_eq!((p.x, p.y), (1612, 0));
        let windowed = Spot { x: 0, y: 40, w: 1920, h: 1056 };
        let w = place_for(windowed, true, false, Some(work), "right", 1.0, BAR_W, BAR_H);
        assert!(!w.frame);
        // Window mode: left of Windows' own –, ☐, ✕
        assert_eq!(w.x, 1612 - 140);
    }

    #[test]
    fn default_bar_is_move_and_close() {
        let s = BarSettings::default();
        assert_eq!(s.buttons, vec!["move".to_string(), "close".to_string()]);
        assert_eq!(bar_width(&s.buttons), 164.0);
        let old: BarSettings = serde_json::from_str(r#"{"corner":"right","version":1}"#).unwrap();
        assert_eq!(old.buttons, s.buttons);
    }

    #[test]
    fn switching_modes_keeps_the_spot() {
        // Window mode in the bottom-right 4K quarter: visible frame 1920×1056 at 1920,1056.
        let window_frame = Spot { x: 1920, y: 1056, w: 1920, h: 1056 };
        // EVE switches to Fixed Window 1918×1024 and drops it at the monitor's top left.
        let fixed = Spot { x: 0, y: 0, w: 1918, h: 1024 };
        assert_eq!(after_switch(true, window_frame, fixed, fixed, 1.0), Spot { x: 1921, y: 1087, w: 1918, h: 1024 });
        // And back: Window mode's rect has 7 px invisible borders round the visible frame.
        let rect = Spot { x: -7, y: 0, w: 1934, h: 1063 };
        let frame = Spot { x: 0, y: 0, w: 1920, h: 1056 };
        let to = after_switch(false, Spot { x: 1921, y: 1087, w: 1918, h: 1024 }, rect, frame, 1.0);
        assert_eq!((to.x, to.y), (1913, 1056));
    }

    #[test]
    fn a_fixed_login_screen_in_the_corner_moves_down_for_our_title_bar() {
        let work = Spot { x: 0, y: 0, w: 3840, h: 2112 };
        let login = Spot { x: 0, y: 0, w: 1918, h: 1024 };
        assert_eq!(nudge_for_title_bar(login, work, 1.0), Some(Spot { x: 1, y: 31, w: 1918, h: 1024 }));
        // already room above: nothing
        assert_eq!(nudge_for_title_bar(Spot { y: 1087, ..login }, work, 1.0), None);
        // a 1920×1056 client wouldn't fit its quarter with our bar: left alone
        assert_eq!(nudge_for_title_bar(Spot { x: 0, y: 0, w: 1920, h: 1056 }, work, 1.0), None);
    }

    #[test]
    fn names_make_safe_labels() {
        assert_eq!(label_for("Darkness Holder"), "clientbar-Darkness_20_Holder");
        // 27 Nov: "MyThai" and "My-Thai" are two characters, so two windows.
        assert_ne!(label_for("MyThai"), label_for("My-Thai"));
        assert_eq!(label_for("Tsawind"), "clientbar-Tsawind");
    }
}

// ---- 21 Nov: the frame, switched live (Tsa: "switch back and forth for any client, any time") ----
//
// Windows: EVE's Window mode as it is (Windows' title bar and edges, resizable).
// Devil's frame: Windows' frame taken off the same window (no restart: EVE stays in Window mode,
// it just has no frame), our title bar and a 1 px edge round it instead; can't be resized or
// snapped by accident. Floating: no frame at all, only the small bar over its top edge.
// EVE's own Fixed Window (picked in EVE's Display Mode menu) has no frame either: Devil's or
// floating there is just which bar it gets; Windows' frame back is EVE's menu again.

/// Clients whose Windows frame we took off: window -> the style bits taken off (style, extended).
static BARE: Mutex<Option<HashMap<isize, (u32, u32)>>> = Mutex::new(None);
/// Windows whose frame we just changed (the display-mode follower leaves them alone a moment).
static RESTYLED: Mutex<Option<HashMap<isize, Instant>>> = Mutex::new(None);
/// When each client window was first seen; which (window, name) were already made bare on sight.
static FIRST_SEEN: Mutex<Option<HashMap<isize, Instant>>> = Mutex::new(None);
static AUTO_DONE: Mutex<Option<HashSet<(isize, String)>>> = Mutex::new(None);

fn is_bare(handle: isize) -> bool {
    BARE.lock().unwrap().as_ref().is_some_and(|m| m.contains_key(&handle))
}

/// Where each bar's client was last time round (to notice the client being moved).
static CLIENT_FRAMES: Mutex<Option<HashMap<String, (i32, i32)>>> = Mutex::new(None);

/// Windows the app itself moved or resized just now, so a size change on them isn't EVE's.
static OURS: Mutex<Option<HashMap<isize, Instant>>> = Mutex::new(None);
/// Where each frameless client's picture last was while nobody changed its size.
static BARE_SPOT: Mutex<Option<HashMap<isize, Spot>>> = Mutex::new(None);

pub fn note_ours(handle: isize) {
    let mut guard = OURS.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    map.retain(|_, t| t.elapsed() < Duration::from_secs(10));
    map.insert(handle, Instant::now());
}

pub(crate) fn ours_lately(handle: isize) -> bool {
    OURS.lock().unwrap().as_ref().and_then(|m| m.get(&handle)).is_some_and(|t| t.elapsed() < Duration::from_millis(2500))
}

fn mark_restyled(handle: isize) {
    note_ours(handle);
    let mut guard = RESTYLED.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    map.retain(|_, t| t.elapsed() < Duration::from_secs(10));
    map.insert(handle, Instant::now());
}

fn just_restyled(handle: isize) -> bool {
    RESTYLED.lock().unwrap().as_ref().and_then(|m| m.get(&handle)).is_some_and(|t| t.elapsed() < Duration::from_millis(2500))
}

/// "windows", "devil", "floating" (no Windows frame: ours or EVE's), or "eve-devil" /
/// "eve-floating" (EVE's own Fixed Window, with our title bar / the small bar).
fn style_of(app: &AppHandle, name: &str, handle: isize) -> String {
    if win::captioned(handle) {
        return "windows".into();
    }
    let floating = settings(app).floating.contains(name);
    let kind = if floating { "floating" } else { "devil" };
    if is_bare(handle) {
        kind.into()
    } else {
        format!("eve-{kind}")
    }
}

fn size_ok(w: i32, h: i32) -> Result<(), String> {
    if (640..=7680).contains(&w) && (480..=4320).contains(&h) {
        Ok(())
    } else {
        Err("That size is outside 640×480 – 7680×4320.".into())
    }
}

/// Take Windows' frame off a Window-mode client, live. The whole box stays where it was: our
/// title bar where Windows' was (floating: the picture goes to the box's top-left). `at` = an
/// exact spot for the picture instead (a remembered one).
fn make_bare(handle: isize, floating: bool, keep: bool, size: Option<(i32, i32)>, at: Option<Spot>) -> Result<Spot, String> {
    if win::zoomed(handle) {
        win::unzoom(handle);
        std::thread::sleep(Duration::from_millis(150));
    }
    let frame = win::frame(handle).ok_or("Restore the client first (it's minimised).")?;
    let client = win::client_on_screen(handle).ok_or("Restore the client first (it's minimised).")?;
    let (w, h) = size.unwrap_or((client.w, client.h));
    size_ok(w, h)?;
    let scale = win::dpi_scale(handle);
    let (top, side) = chrome(scale);
    // 31 Dec: the picture stays where Windows' frame had it (its own bar's height differs with the
    // screen's scaling, and by version), unless that leaves no room for ours.
    let (x, y) = if (client.y - frame.y) as f64 >= top as f64 * TITLE_LEAST { (client.x, client.y) } else { (frame.x + side, frame.y + top) };
    let to = at.unwrap_or(if floating { Spot { x: frame.x, y: frame.y, w, h } } else { Spot { x, y, w, h } });
    let (style, ex) = win::styles(handle);
    mark_restyled(handle);
    BARE.lock().unwrap().get_or_insert_with(HashMap::new).insert(handle, (style & win::FRAME_BITS, ex & win::EX_FRAME_BITS));
    if !win::restyle(handle, win::ours_style(style, keep && !floating), ex & !win::EX_FRAME_BITS, to) {
        if let Some(m) = BARE.lock().unwrap().as_mut() {
            m.remove(&handle);
        }
        return Err("Windows didn't let the app change that window.".into());
    }
    Ok(to)
}

/// Put Windows' frame back on a client we took it off: its visible frame goes where our title bar
/// and edge were (floating: where the picture's top-left was), the picture keeps its size.
fn make_framed(app: &AppHandle, name: &str, handle: isize) -> Result<(), String> {
    let client = win::client_on_screen(handle).ok_or("Restore the client first (it's minimised).")?;
    let (bits, ex_bits) = BARE.lock().unwrap().as_mut().and_then(|m| m.remove(&handle)).unwrap_or((win::FRAME_BITS, 0));
    let scale = win::dpi_scale(handle);
    let place = place_for(client, false, false, win::work_area(client), "right", scale, 1.0, 1.0);
    let outer = if settings(app).floating.contains(name) {
        client
    } else if place.frame {
        Spot { x: place.x, y: place.y, w: place.w, h: place.h }
    } else {
        outer_of(client, scale)
    };
    let (style, ex) = win::styles(handle);
    mark_restyled(handle);
    if !win::restyle(handle, style | bits, ex | ex_bits, client) {
        return Err("Windows didn't let the app change that window.".into());
    }
    // Windows' visible frame is known once it's drawn: then line its top-left up with the box's.
    std::thread::spawn(move || {
        for wait in [80, 400] {
            std::thread::sleep(Duration::from_millis(wait));
            if let (Some(rect), Some(now)) = (win::window_rect(handle), win::frame(handle)) {
                crate::clientwindows::place_window(handle, Spot { x: rect.x + (outer.x - now.x), y: rect.y + (outer.y - now.y), ..rect });
            }
        }
    });
    Ok(())
}

/// Remember the client's new spot (in its new mode) once it has settled.
fn remember_soon(name: String, handle: isize) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(700));
        if let Some(spot) = win::window_rect(handle) {
            crate::mainthread::run(move |app| crate::clientwindows::remember_one(app, &name, spot));
        }
    });
}

/// The picture to `width`×`height`, its top-left kept (any mode).
fn set_client_size(handle: isize, width: i32, height: i32) -> Result<(), String> {
    size_ok(width, height)?;
    let client = win::client_on_screen(handle).ok_or("Restore the client first (it's minimised).")?;
    let (style, ex) = win::styles(handle);
    note_ours(handle);
    if !win::restyle(handle, style, ex, Spot { w: width, h: height, ..client }) {
        return Err("Windows didn't let the app resize that window.".into());
    }
    Ok(())
}

/// ⚙ → Frame: "windows", "devil" or "floating", now, without closing the client. A size can
/// come along (the picture's). Remembered per character / account login screen: it opens that
/// way next time too. EVE's own Fixed Window → Windows: an error starting "eve-fixed:" (the bar
/// explains EVE's menu).
#[tauri::command]
pub fn clientbar_style(app: AppHandle, name: String, style: String, width: Option<i32>, height: Option<i32>) -> Result<String, String> {
    let handle = handle_of(&name).ok_or("That client isn't open.")?;
    if win::frame(handle).is_none() {
        return Err("Restore the client first (it's minimised).".into());
    }
    let size = width.zip(height);
    if let Some((w, h)) = size {
        size_ok(w, h)?;
    }
    let now = style_of(&app, &name, handle);
    log::info!("{name}: window mode button {style} (now {now}{})", size.map(|(w, h)| format!(", size {w}×{h}")).unwrap_or_default());
    let remembers = crate::clientwindows::keeps_a_spot(&name);
    // 1 Dec (Tsa: "our big bar, EVE using windowed mode" on every PI alt): on a launch group's own
    // profile the choice is the profile's: every client started with it opens that way.
    let profile_key = crate::startline::profile_of_window(handle).filter(|p| crate::groupsetup::is_group_profile(p)).map(|p| format!("profile:{p}"));
    let resized = |handle: isize| -> Result<bool, String> {
        match size {
            Some((w, h)) if win::client_size(handle) != Some((w, h)) => set_client_size(handle, w, h).map(|_| true),
            _ => Ok(false),
        }
    };
    let message = match style.as_str() {
        "devil" | "floating" => {
            let floating = style == "floating";
            change(&app, |s| {
                if floating {
                    s.floating.insert(name.clone());
                } else {
                    s.floating.remove(&name);
                }
                s.framed.remove(&name);
                // EVE's own Fixed Window is EVE's: not remembered as ours.
                if remembers && !now.starts_with("eve-") {
                    s.bare.insert(name.clone());
                }
                if let Some(key) = profile_key.clone().filter(|_| !now.starts_with("eve-")) {
                    s.framed.remove(&key);
                    s.bare.insert(key.clone());
                    if floating {
                        s.floating.insert(key);
                    } else {
                        s.floating.remove(&key);
                    }
                }
            });
            let what = if floating { "Floating: no frame, just the small bar" } else { "Fixed: our title bar, no Windows frame" };
            if now == "windows" {
                let to = make_bare(handle, floating, settings(&app).keep_windows, size, None).inspect_err(|e| log::warn!("{name}: couldn't take Windows' frame off: {e}"))?;
                log::info!("{name}: Windows' frame off ({style}), {}×{}", to.w, to.h);
                format!("{what}, {}×{}. No restart: EVE stays in Window mode underneath.{}", to.w, to.h, if remembers { format!(" {name} opens this way next time too.") } else { String::new() })
            } else {
                let changed = resized(handle)?;
                if now.starts_with("eve-") {
                    format!("Already fixed: EVE's own Fixed Window (its Esc menu). {}.{}", if floating { "Small bar on it now" } else { "Our title bar on it" }, if changed { " Resized." } else { "" })
                } else {
                    format!("{what}.{}", if changed { " Resized." } else { "" })
                }
            }
        }
        "windows" => {
            if now.starts_with("eve-") {
                return Err("eve-fixed: this client is in EVE's own Fixed Window.".into());
            }
            change(&app, |s| {
                s.bare.remove(&name);
                if remembers {
                    s.framed.insert(name.clone());
                }
                if let Some(key) = &profile_key {
                    s.bare.remove(key);
                    s.floating.remove(key);
                    s.framed.insert(key.clone());
                }
            });
            if now == "windows" {
                if resized(handle)? {
                    "Resized.".into()
                } else {
                    "It already has Windows' frame.".into()
                }
            } else {
                make_framed(&app, &name, handle).inspect_err(|e| log::warn!("{name}: couldn't put Windows' frame back: {e}"))?;
                if let Some((w, h)) = size {
                    std::thread::sleep(Duration::from_millis(120));
                    let _ = set_client_size(handle, w, h);
                }
                log::info!("{name}: Windows' frame back");
                "Windows' frame is back: drag its edges to resize, Windows can snap it again.".into()
            }
        }
        _ => return Err("Pick Window, Fixed or Floating.".into()),
    };
    if remembers {
        remember_soon(name, handle);
    }
    Ok(message)
}

/// 21 Nov: EVE's own Fixed Window size (what EVE's Display Mode menu uses), written into this
/// client's profile once every client using it has closed. Nothing is closed now.
#[tauri::command]
pub fn clientbar_eve_fixed_size(name: String, width: i64, height: i64) -> Result<String, String> {
    size_ok(width as i32, height as i32)?;
    let handle = handle_of(&name).ok_or("That client isn't open.")?;
    let profile = crate::startline::settings_folder_of_window(handle).filter(|p| crate::profiles::safe_name(p)).ok_or("Couldn't read which profile this client was started with.")?;
    crate::windowfix::queue_fixed_size(profile.clone(), width, height)?;
    let open = sharing_clients(&name, &profile).len() + 1;
    Ok(format!(
        "Saved for settings_{profile}. EVE rewrites that file as its clients close, so it's written once all {open} client{} using it {} closed; nothing closes now. A pop-up says when it's done.",
        if open == 1 { "" } else { "s" },
        if open == 1 { "has" } else { "have" }
    ))
}

/// 22 Nov: which windows we made frameless, kept on disk, so an app restart (an update) still knows
/// them from EVE's own Fixed Window (Tsa: "client is in window mode, our taskbar won't let me
/// switch to window mode").
static BARE_LOADED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static BARE_SAVED: Mutex<Option<Vec<(isize, u32, u32)>>> = Mutex::new(None);

fn bare_file(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_local_data_dir().ok().map(|d| d.join("frameless-clients.json"))
}

fn load_bare(app: &AppHandle, clients: &[(String, isize)]) {
    if BARE_LOADED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let Some(file) = bare_file(app) else { return };
    let Ok(text) = std::fs::read_to_string(&file) else { return };
    let Ok(list) = serde_json::from_str::<Vec<(isize, u32, u32)>>(&text) else { return };
    let mut guard = BARE.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    let given: HashSet<isize> = list.iter().map(|(h, ..)| *h).filter(|h| clients.iter().any(|(_, c)| c == h) && win::captioned(*h)).collect();
    *GIVEN_BACK.lock().unwrap() = Some(given);
    for (handle, bits, ex_bits) in list {
        // Still open and still without Windows' frame: still ours.
        if clients.iter().any(|(_, h)| *h == handle) && !win::captioned(handle) {
            map.entry(handle).or_insert((bits, ex_bits));
            log::info!("frameless client from before the restart: {handle}");
        }
    }
}

fn save_bare(app: &AppHandle) {
    let mut now: Vec<(isize, u32, u32)> = BARE.lock().unwrap().as_ref().map(|m| m.iter().map(|(h, (b, e))| (*h, *b, *e)).collect()).unwrap_or_default();
    now.sort_unstable();
    let mut saved = BARE_SAVED.lock().unwrap();
    if saved.as_ref() == Some(&now) {
        return;
    }
    if let Some(file) = bare_file(app) {
        if let Ok(text) = serde_json::to_string(&now) {
            let _ = std::fs::write(file, text);
        }
    }
    *saved = Some(now);
}

/// A client we made frameless changed size without us: EVE's own Display Mode menu (Fixed Window
/// at the size saved in its profile, or the whole screen) or its Window Size list. The picture
/// goes back to the size and spot it had, with our title bar round it (Tsa: "switch the
/// resolution of the fixed mode to the same resolution… automatically flip to Fixed").
fn eve_switch_while_bare(app: &AppHandle, name: &str, handle: isize) {
    let Some(now) = win::client_on_screen(handle) else { return };
    let last = BARE_SPOT.lock().unwrap().as_ref().and_then(|m| m.get(&handle).copied());
    let ours = just_restyled(handle) || ours_lately(handle) || DRAGGING.lock().unwrap().is_some();
    let changed = last.is_some_and(|l| (l.w, l.h) != (now.w, now.h));
    if ours || !changed {
        BARE_SPOT.lock().unwrap().get_or_insert_with(HashMap::new).insert(handle, now);
        return;
    }
    let Some(last) = last else { return };
    // WS_POPUP: EVE's own Fixed Window now (Windows' frame back is EVE's menu again).
    let (style, ex) = win::styles(handle);
    let eve_fixed = style & 0x8000_0000 != 0;
    log::info!("{name}: window style now {style:#x} / {ex:#x}");
    if eve_fixed {
        if let Some(m) = BARE.lock().unwrap().as_mut() {
            m.remove(&handle);
        }
    }
    log::info!("{name}: EVE changed it to {}×{} by itself ({}); back to {}×{} at {},{}", now.w, now.h, if eve_fixed { "its Fixed Window" } else { "its own size list" }, last.w, last.h, last.x, last.y);
    change(app, |s| {
        s.floating.remove(name);
    });
    mark_restyled(handle);
    win::restyle(handle, style, ex, last);
    BARE_SPOT.lock().unwrap().get_or_insert_with(HashMap::new).insert(handle, last);
    let name = name.to_string();
    remember_soon(name, handle);
}

/// 31 Dec: Windows' title bar under ours, or not, as the switch and the client's own style (Fixed /
/// Floating) want it now; the picture stays where it is. Once for a client that won't have it.
fn dress(wanted: &BarSettings, name: &str, handle: isize) {
    static TRIED: Mutex<Option<HashMap<isize, (bool, u8)>>> = Mutex::new(None);
    const POPUP: u32 = 0x8000_0000;
    if !is_bare(handle) || just_restyled(handle) || DRAGGING.lock().unwrap().is_some() || win::zoomed(handle) {
        return;
    }
    let (style, ex) = win::styles(handle);
    let profile = crate::startline::known_profile_of_window(handle).flatten();
    let floating = wanted.floating.contains(name) || profile.filter(|p| crate::groupsetup::is_group_profile(p)).is_some_and(|p| wanted.floating.contains(&format!("profile:{p}")));
    let want = wanted.keep_windows && !floating;
    // EVE's own Fixed Window is EVE's.
    if want == win::kept(handle) || style & POPUP != 0 {
        return;
    }
    {
        let mut guard = TRIED.lock().unwrap();
        let tried = guard.get_or_insert_with(HashMap::new);
        let entry = tried.entry(handle).or_insert((want, 0));
        if entry.0 != want {
            *entry = (want, 0);
        }
        if entry.1 >= 3 {
            return;
        }
        entry.1 += 1;
    }
    let Some(picture) = win::client_on_screen(handle) else { return };
    mark_restyled(handle);
    let done = win::restyle(handle, win::ours_style(style, want), ex & !win::EX_FRAME_BITS, picture);
    log::info!("{name}: Windows' title bar {} ours{}", if want { "kept under" } else { "taken off from under" }, if done { "" } else { " (Windows said no)" });
}

/// Whether a client that opens in EVE's Window mode gets our title bar: `by_profile` = its launch
/// group's profile says so; `read` = its start-up line is known (which profile it runs).
fn opens_with_ours(s: &BarSettings, name: &str, profile_key: Option<&str>, by_profile: bool, read: bool) -> bool {
    // Without a bar of ours it would have none at all.
    if !s.wants(name) || s.framed.contains(name) {
        return false;
    }
    let picked = s.bare.contains(name) || profile_key.is_some_and(|k| s.bare.contains(k));
    picked || (s.ours && (by_profile || (read && !profile_key.is_some_and(|k| s.framed.contains(k)))))
}

/// This program is closing: the follower keeps its hands off the frames given back.
static CLOSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Clients given Windows' frame back as this program closed last time: ours again, with the
/// picture exactly where it is (not moved by the difference between the two bars every restart).
static GIVEN_BACK: Mutex<Option<HashSet<isize>>> = Mutex::new(None);

/// 29 Dec (Tsa: "the normal windows bar is just gone for clients"): Windows' frame back on every
/// client we took it off, as this program closes or updates, so a client is never left without
/// any bar. The picture stays where it is: the frame goes in the gap our bar leaves. The next
/// start takes it off again.
pub fn give_frames_back() {
    CLOSING.store(true, std::sync::atomic::Ordering::SeqCst);
    let list: Vec<(isize, u32, u32)> = BARE.lock().unwrap().as_mut().map(|m| m.drain().map(|(h, (b, e))| (h, b, e)).collect()).unwrap_or_default();
    let done = list.iter().filter(|(h, bits, ex_bits)| win::frame_back(*h, *bits, *ex_bits)).count();
    if done > 0 {
        log::info!("closing: Windows' frame back on {done} client(s)");
    }
}

/// The same for a Peepshow that went away without closing properly (a crash, or an installer that
/// ended it): the Devils app looks every few seconds, and after a while without Peepshow gives
/// the clients it left without a frame theirs back.
pub fn start_frame_guard() {
    const GONE: Duration = Duration::from_secs(20);
    std::thread::spawn(|| {
        let mut gone_since: Option<Instant> = None;
        let mut done = false;
        loop {
            std::thread::sleep(Duration::from_secs(5));
            if crate::clienttools::held(crate::clienttools::PEEPSHOW_LOCK) || !crate::clienttools::peepshow_owns() {
                (gone_since, done) = (None, false);
                continue;
            }
            if done || gone_since.get_or_insert_with(Instant::now).elapsed() < GONE {
                continue;
            }
            done = true;
            let Some(list) = crate::shared::peepshow_local("frameless-clients.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str::<Vec<(isize, u32, u32)>>(&t).ok()) else { continue };
            let open: HashSet<isize> = crate::clipboard::open_eve_windows().into_iter().map(|(_, h)| h).collect();
            let back = list.iter().filter(|(h, bits, ex_bits)| open.contains(h) && !win::captioned(*h) && win::frame_back(*h, *bits, *ex_bits)).count();
            if back > 0 {
                log::info!("Peepshow is gone: Windows' frame back on {back} client(s)");
            }
        }
    });
}

/// The display-mode follower's part (main thread, every look): Windows' frame put back by EVE
/// itself (its own Display Mode menu): left alone, the bar says so; a remembered client that
/// opens in Window mode loses Windows' frame once, 2.5 s after it appeared.
fn keep_styles(app: &AppHandle, clients: &[(String, isize)]) {
    if CLOSING.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    load_bare(app, clients);
    save_bare(app);
    let wanted = settings(app);
    {
        let mut guard = FIRST_SEEN.lock().unwrap();
        let seen = guard.get_or_insert_with(HashMap::new);
        seen.retain(|h, _| clients.iter().any(|(_, c)| c == h));
        for (_, h) in clients {
            seen.entry(*h).or_insert_with(Instant::now);
        }
    }
    if let Some(m) = BARE.lock().unwrap().as_mut() {
        m.retain(|h, _| clients.iter().any(|(_, c)| c == h));
    }
    if let Some(m) = BARE_SPOT.lock().unwrap().as_mut() {
        m.retain(|h, _| is_bare(*h) && clients.iter().any(|(_, c)| c == h));
    }
    for (name, handle) in clients {
        let handle = *handle;
        // Starts reading each client's start-up line in the background (profile folder, account).
        let _ = crate::startline::known_profile_of_window(handle);
        if is_fullscreen(handle) {
            continue;
        }
        if !win::captioned(handle) && is_bare(handle) {
            eve_switch_while_bare(app, name, handle);
            dress(&wanted, name, handle);
            continue;
        }
        if !win::captioned(handle) || just_restyled(handle) || win::frame(handle).is_none() {
            continue;
        }
        if is_bare(handle) {
            if let Some(m) = BARE.lock().unwrap().as_mut() {
                m.remove(&handle);
            }
            log::info!("{name}: EVE put Windows' frame back");
            if let Some(bar) = app.get_webview_window(&label_for(name)) {
                let _ = bar.eval("window.notice && window.notice('eve-frame')");
            } else if crate::nativebar::hwnd_of(name).is_some() {
                let (app, name) = (app.clone(), name.clone());
                std::thread::spawn(move || open_bar_menu(&app, &name, "gear", true));
            }
            AUTO_DONE.lock().unwrap().get_or_insert_with(HashSet::new).insert((handle, name.clone()));
            continue;
        }
        let old_enough = FIRST_SEEN.lock().unwrap().as_ref().and_then(|m| m.get(&handle)).is_some_and(|t| t.elapsed() > Duration::from_millis(2500));
        // Only while it's just opened: a client switched to Window mode later (EVE's own menu)
        // keeps Windows' frame.
        let launching = FIRST_SEEN.lock().unwrap().as_ref().and_then(|m| m.get(&handle)).is_some_and(|t| t.elapsed() < Duration::from_secs(30));
        if !old_enough || !launching {
            continue;
        }
        // 1 Dec (Tsa: "all login screens should get the full bar now"): a launch group's own
        // profile opens with our title bar unless it was switched back to Windows' frame.
        let known = crate::startline::known_profile_of_window(handle);
        let read = known.is_some();
        let profile = known.flatten();
        let profile_key = profile.as_ref().map(|p| format!("profile:{p}"));
        let by_profile = match (&profile, &profile_key) {
            (Some(p), Some(k)) => wanted.bare.contains(k) || (!wanted.framed.contains(k) && crate::groupsetup::is_group_profile(p)),
            _ => false,
        };
        if !opens_with_ours(&wanted, name, profile_key.as_deref(), by_profile, read) {
            continue;
        }
        let first = {
            let mut guard = AUTO_DONE.lock().unwrap();
            let done = guard.get_or_insert_with(HashSet::new);
            if done.len() > 500 {
                done.clear();
            }
            done.insert((handle, name.clone()))
        };
        if !first {
            continue;
        }
        // 8 Dec: a client on a named profile (DailyLogin, PI1, Scan…) stays where and how big
        // that profile opens it; only accounts' own numbered profiles use a remembered spot. The
        // login screens' spots remembered during the 7 Dec launch were all 1918×1024 and resized
        // every DailyLogin client, which EVE then saved into the shared profile.
        let named_profile = profile.as_deref().is_some_and(|p| !p.is_empty() && !p.chars().all(|c| c.is_ascii_digit()));
        // 18 Dec (Tsa: settings_18 got DailyLogin's 1024×768 again): and only a spot remembered on
        // this same profile; a login screen keeps the size its profile opens it at.
        let given_back = GIVEN_BACK.lock().unwrap().as_mut().is_some_and(|s| s.remove(&handle));
        let at = if given_back {
            win::client_on_screen(handle)
        } else if named_profile || crate::launch::login_number(name).is_some() || !crate::clientwindows::size_fits_profile(app, name, profile.as_deref()) {
            None
        } else {
            crate::clientwindows::remembered_fixed(app, name)
        };
        let floating = wanted.floating.contains(name) || (by_profile && profile_key.as_ref().is_some_and(|k| wanted.floating.contains(k)));
        match make_bare(handle, floating, wanted.keep_windows, at.map(|s| (s.w, s.h)), at) {
            Ok(to) => log::info!("{name}: opened in Window mode, Windows' frame off as remembered ({}×{})", to.w, to.h),
            Err(err) => log::warn!("{name}: couldn't take Windows' frame off: {err}"),
        }
    }
}
