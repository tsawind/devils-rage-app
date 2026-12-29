//! Patch 62t / 63c: our own EVE-O Preview. One small borderless, always-on-top window per EVE
//! client, each showing that client's live picture (from capture.rs).
//!
//! - **Edit mode** (one switch for all): drag previews where you want them, resize from the
//!   corner, turn each one on or off, set its click-through and opacity. Positions and sizes
//!   are saved per character.
//! - **Locked** (edit mode off): previews stay put. Clicking one brings that client forward,
//!   unless that client is set to **click-through**: then clicks go straight to whatever is
//!   underneath (the game) and you switch with the pedal / hotkeys only.
//! - **Import** an EVE-O Preview config: thumbnail positions / sizes and its cycle groups
//!   (which become launch groups with their pedal hotkeys).
//!
//! Nothing is sent anywhere and nothing touches the game.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::{
    AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};

/// Label every preview window shares a prefix, so we can find and close them together.
pub(crate) const PREFIX: &str = "preview-";
const DEFAULT_SIZE: (f64, f64) = (320.0, 200.0);
/// 27 Nov: small enough for one cell of a fine grid (was 80 × 45: two cells at least on 64×64; 27 Nov: the snap also had 80 × 45 written in).
pub(crate) const MIN_SIZE: (f64, f64) = (12.0, 8.0);

pub(crate) fn label_for(name: &str) -> String {
    // Keep it to a safe window label (letters and digits); the page gets the real name.
    format!("{PREFIX}{}", crate::shared::window_slug(name))
}

// ---- A preview window: the old web page or the one Peepshow draws (8 Dec) -------------------

#[derive(Clone)]
pub(crate) enum Pv {
    Web(WebviewWindow),
    Native(String),
}

impl Pv {
    pub(crate) fn name(&self) -> Option<String> {
        match self {
            Pv::Web(w) => name_of_window(w),
            Pv::Native(n) => Some(n.clone()),
        }
    }

    pub(crate) fn label(&self) -> String {
        match self {
            Pv::Web(w) => w.label().to_string(),
            Pv::Native(n) => label_for(n),
        }
    }

    /// Its spot on screen (outer), physical px.
    pub(crate) fn rect(&self) -> Option<crate::clientwindows::Spot> {
        match self {
            Pv::Web(w) => crate::previewtools::preview_rect(w),
            Pv::Native(n) => crate::nativepreview::rect_of(n).map(|(x, y, w, h)| crate::clientwindows::Spot { x, y, w, h }),
        }
    }

    pub(crate) fn set_rect(&self, x: i32, y: i32, w: u32, h: u32) {
        match self {
            Pv::Web(win) => {
                let _ = win.set_position(PhysicalPosition::new(x, y));
                let _ = win.set_size(PhysicalSize::new(w, h));
            }
            Pv::Native(n) => crate::nativepreview::set_rect(n, x, y, w as i32, h as i32),
        }
    }

    pub(crate) fn set_size(&self, w: u32, h: u32) {
        match self {
            Pv::Web(win) => {
                let _ = win.set_size(PhysicalSize::new(w, h));
            }
            Pv::Native(n) => {
                if let Some(r) = self.rect() {
                    crate::nativepreview::set_rect(n, r.x, r.y, w as i32, h as i32);
                }
            }
        }
    }

    pub(crate) fn show(&self) {
        match self {
            Pv::Web(w) => {
                let _ = w.show();
            }
            Pv::Native(n) => crate::nativepreview::show(n, true),
        }
    }

    pub(crate) fn hide(&self) {
        match self {
            Pv::Web(w) => {
                let _ = w.hide();
            }
            Pv::Native(n) => crate::nativepreview::show(n, false),
        }
    }

    pub(crate) fn visible(&self) -> bool {
        match self {
            Pv::Web(w) => w.is_visible().unwrap_or(false),
            Pv::Native(n) => crate::nativepreview::visible(n),
        }
    }

    pub(crate) fn hwnd(&self) -> Option<isize> {
        match self {
            Pv::Web(w) => crate::clientbar::our_hwnd(w),
            Pv::Native(n) => crate::nativepreview::hwnd_of(n),
        }
    }

    /// Place clients: the others fade (Some(alpha)) or come back (None).
    pub(crate) fn ghost(&self, alpha: Option<f64>) {
        match self {
            Pv::Web(w) => {
                let arg = alpha.map_or("null".to_string(), |a| a.to_string());
                let _ = w.eval(format!("window.__placeGhost && window.__placeGhost({arg});"));
            }
            Pv::Native(n) => crate::nativepreview::update(n, |l| l.ghost = alpha.unwrap_or(1.0)),
        }
    }
}

/// Previews drawn by Peepshow (on by default; Windows only).
pub(crate) fn native_on(app: &AppHandle) -> bool {
    cfg!(windows) && with_layout(app, |layout| layout.native)
}

/// Every open preview, of either kind.
pub(crate) fn all_open(app: &AppHandle) -> Vec<Pv> {
    let mut out: Vec<Pv> = app.webview_windows().into_iter().filter(|(l, _)| l.starts_with(PREFIX)).map(|(_, w)| Pv::Web(w)).collect();
    out.extend(crate::nativepreview::names().into_iter().map(Pv::Native));
    out
}

/// One client's open preview, of either kind.
pub(crate) fn preview_of(app: &AppHandle, name: &str) -> Option<Pv> {
    if crate::nativepreview::hwnd_of(name).is_some() {
        return Some(Pv::Native(name.to_string()));
    }
    app.get_webview_window(&label_for(name)).map(Pv::Web)
}

/// What a drawn preview shows now (from the same settings the page used).
fn native_look(app: &AppHandle, name: &str) -> crate::nativepreview::Look {
    let prefs = prefs_for(app, name);
    let marks = with_layout(app, |layout| layout.group_marks);
    let login = crate::clipboard::is_login_label(name);
    let stacks = if marks && !login { crate::launch::stacks_for(app, name) } else { Vec::new() };
    let stacks = stacks
        .iter()
        .map(|s| crate::nativepreview::Square {
            id: s["id"].as_str().map(str::to_string).or_else(|| s["id"].as_u64().map(|n| n.to_string())).unwrap_or_default(),
            color: s["color"].as_str().and_then(crate::nativepreview::parse_color).unwrap_or(0xff8c1a),
            state: s["state"].as_str().unwrap_or("out").to_string(),
        })
        .collect();
    let enter = if login { crate::lastlogin::enter_character(app.clone(), name.to_string()).map(|c| format!(" · ⏎ {c}")).unwrap_or_default() } else { String::new() };
    let old = crate::nativepreview::look_of(name);
    let front = LAST_FRONT.lock().unwrap().clone();
    let no_picture = crate::previewgpu::state(&label_for(name)) == Some(false);
    crate::nativepreview::Look {
        name: name.to_string(),
        enter,
        login,
        mark: crate::incognito::character_mark(name.to_string()).map(str::to_string),
        edit: edit_mode(app),
        enabled: prefs.enabled,
        click_through: prefs.click_through,
        active: front.as_deref() == Some(name),
        stacks,
        msg: no_picture.then(|| "No picture from the graphics card".to_string()),
        ghost: old.map_or(1.0, |l| l.ghost),
    }
}

/// 8 Dec: something happened on a drawn preview (nativepreview.rs; on a thread of its own).
pub fn native_event(ev: crate::nativepreview::Event) {
    use crate::nativepreview::Event;
    let Some(app) = crate::mainthread::app().cloned() else { return };
    match ev {
        Event::Focus(name) => {
            crate::capture::focus_client(&name);
        }
        Event::Menu(name) => crate::previewtools::preview_menu_open(app, name),
        Event::Hover(name) => preview_hover(name),
        Event::Square(name, group, on) => {
            if let Err(err) = set_preview_group(app.clone(), name.clone(), group, on) {
                log::info!("previews: {name}'s stack square: {err}");
                refresh_modes(&app);
            }
        }
        Event::Close(name) => close_preview_named(&app, &name),
        Event::Placed(name, x, y, w, h) => {
            if !edit_mode(&app) {
                return;
            }
            with_layout(&app, |layout| {
                let prefs = layout.clients.entry(name.clone()).or_default();
                prefs.x = Some(x);
                prefs.y = Some(y);
                prefs.w = Some(w.max(1) as u32);
                prefs.h = Some(h.max(1) as u32);
            });
            save_soon(&app);
            crate::mainthread::run(move |app| crate::previewtools::on_preview_changed(app, &name));
        }
    }
}

// ---- Saved layout --------------------------------------------------------------------------

fn yes() -> bool {
    true
}
fn one() -> f64 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClientPrefs {
    /// Shown when previews are open (edit mode shows hidden ones too, dimmed).
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Clicks pass through to the game (switch with the pedal only).
    #[serde(default)]
    pub click_through: bool,
    /// 0.2 – 1.0.
    #[serde(default = "one")]
    pub opacity: f64,
    /// Screen position and size in physical pixels (None = let Windows place it).
    #[serde(default)]
    pub x: Option<i32>,
    #[serde(default)]
    pub y: Option<i32>,
    #[serde(default)]
    pub w: Option<u32>,
    #[serde(default)]
    pub h: Option<u32>,
}

impl Default for ClientPrefs {
    fn default() -> Self {
        ClientPrefs {
            enabled: true,
            click_through: false,
            opacity: 1.0,
            x: None,
            y: None,
            w: None,
            h: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Layout {
    #[serde(default)]
    pub edit: bool,
    #[serde(default)]
    pub clients: BTreeMap<String, ClientPrefs>,
    /// Master opacity for every preview (multiplies each client's own), 0.1 – 1.0.
    #[serde(default = "one")]
    pub opacity: f64,
    /// Patch 70: open the previews by themselves when EVE clients start.
    #[serde(default = "yes")]
    pub auto_open: bool,
    /// Hide the preview of the client in front (you're looking at it already).
    #[serde(default)]
    pub hide_active: bool,
    /// Snap grid in pixels when edit mode ends (0 = off): spots and sizes round to it, and
    /// edges within a few pixels of another preview's line up with it.
    #[serde(default = "ten")]
    pub snap: u32,
    /// Previews for clients still at the login / character-select screen (off: a big batch of
    /// alts at character select would otherwise each get a live window).
    #[serde(default)]
    pub login_previews: bool,
    /// 23 Nov: snap mode while arranging: each monitor becomes a grid of `snap_cols` x
    /// `snap_rows` cells and a dropped preview fills the cells it's over.
    #[serde(default)]
    pub snap_on: bool,
    #[serde(default = "eight")]
    pub snap_cols: u32,
    #[serde(default = "eight")]
    pub snap_rows: u32,
    /// Patch 114: the square on each preview (in / out of the pedal's hotkey group) and the
    /// orange frame round the ones that are in it.
    #[serde(default = "yes")]
    pub group_marks: bool,
    /// 28 Nov: previews drawn by the graphics card (Windows' live thumbnails, previewgpu.rs)
    /// instead of pictures made by the app.
    #[serde(default = "yes")]
    pub gpu: bool,
    /// 8 Dec: the previews' top layer (name, marks, squares, frame, clicks) drawn by Peepshow
    /// itself (nativepreview.rs) instead of a WebView2 page each. Off: the old web previews.
    #[serde(default = "yes")]
    pub native: bool,
}

/// At most this many previews open by themselves (more can still be opened by hand).
/// 23 Nov: was 16, and Tsa runs 20+ clients: past 16 no new client got a preview.
const AUTO_MAX: usize = 48;

fn ten() -> u32 {
    10
}
fn eight() -> u32 {
    8
}

impl Default for Layout {
    fn default() -> Self {
        Layout {
            edit: false,
            clients: BTreeMap::new(),
            opacity: 1.0,
            auto_open: true,
            hide_active: false,
            snap: 10,
            login_previews: false,
            snap_on: false,
            snap_cols: 8,
            snap_rows: 8,
            group_marks: true,
            gpu: true,
            native: true,
        }
    }
}

static LAYOUT: Mutex<Option<Layout>> = Mutex::new(None);
static SAVE_PENDING: AtomicBool = AtomicBool::new(false);

fn layout_path(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("previews.json"))
}

pub(crate) fn with_layout<T>(app: &AppHandle, f: impl FnOnce(&mut Layout) -> T) -> T {
    let mut guard = LAYOUT.lock().unwrap();
    if guard.is_none() {
        let loaded = layout_path(app)
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        *guard = Some(loaded);
    }
    f(guard.as_mut().expect("layout loaded"))
}

/// Save soon (window moves fire many times while dragging; one write after they stop).
pub(crate) fn save_soon(app: &AppHandle) {
    if SAVE_PENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = app;
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(600));
        SAVE_PENDING.store(false, Ordering::SeqCst);
        let Some(app) = crate::mainthread::app() else { return };
        let text = with_layout(app, |layout| {
            serde_json::to_string_pretty(layout).unwrap_or_default()
        });
        if let Some(path) = layout_path(app) {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    });
}

pub(crate) fn prefs_for(app: &AppHandle, name: &str) -> ClientPrefs {
    with_layout(app, |layout| {
        layout.clients.get(name).cloned().unwrap_or_default()
    })
}

pub(crate) fn edit_mode(app: &AppHandle) -> bool {
    with_layout(app, |layout| layout.edit)
}

/// What a preview page needs to draw itself (sent on open and after every change).
fn mode_json(app: &AppHandle, name: &str) -> serde_json::Value {
    let prefs = prefs_for(app, name);
    let (master, marks) = with_layout(app, |layout| (layout.opacity, layout.group_marks));
    // One square per stack (group with a pedal key); none when squares are off.
    let stacks = if marks && !crate::clipboard::is_login_label(name) { crate::launch::stacks_for(app, name) } else { Vec::new() };
    serde_json::json!({
        "edit": edit_mode(app),
        "enabled": prefs.enabled,
        "clickThrough": prefs.click_through,
        "opacity": prefs.opacity,
        "master": master,
        "stacks": stacks,
    })
}

/// Push the mode to one preview: click-through (locked mode only) and what it shows.
pub(crate) fn apply_mode(app: &AppHandle, pv: &Pv, name: &str) {
    let window = match pv {
        Pv::Web(w) => w,
        Pv::Native(_) => {
            crate::nativepreview::set_look(name, native_look(app, name));
            return;
        }
    };
    let prefs = prefs_for(app, name);
    let edit = edit_mode(app);
    let _ = window.set_ignore_cursor_events(!edit && prefs.click_through);
    HOVER_OPEN.lock().unwrap().retain(|l| l != window.label());
    let _ = window.eval(format!(
        "window.__previewMode && window.__previewMode({});",
        mode_json(app, name)
    ));
}

// ---- Commands -------------------------------------------------------------------------------

/// The EVE clients open right now (character name + whether it's minimized).
#[tauri::command]
pub fn preview_clients() -> Vec<serde_json::Value> {
    crate::clipboard::open_clients()
        .into_iter()
        .map(|(name, handle)| serde_json::json!({ "name": name, "minimized": crate::capture::minimized_handle(handle) }))
        .collect()
}

/// 28 Nov (dev.307): when each preview last asked for a picture (by client name). A preview
/// that stops asking while its client is open has died (Login 5's froze, full opacity, and
/// outlived its client): it's closed and opened again.
static LAST_FRAME: Mutex<Option<std::collections::HashMap<String, std::time::Instant>>> = Mutex::new(None);
/// When each preview window was first seen by the watcher (by label).
static FIRST_SEEN: Mutex<Option<std::collections::HashMap<String, std::time::Instant>>> = Mutex::new(None);

/// 28 Nov: whether this preview is drawn by the graphics card (true), uses pictures (false), or
/// isn't decided yet (null: ask again in a moment).
#[tauri::command]
pub fn preview_gpu(name: String) -> Option<bool> {
    crate::previewgpu::state(&label_for(&name))
}

/// 8 Dec: the mouse came onto a client's preview: wake that client (client power) so a click
/// switches to a client already running at full speed.
#[tauri::command]
pub fn preview_hover(name: String) {
    if let Some((_, handle)) = crate::clipboard::open_clients().into_iter().find(|(n, _)| *n == name) {
        crate::clientpower::hover(handle);
    }
}

/// A graphics-card preview saying it's alive (it asks for no pictures).
#[tauri::command]
pub fn preview_alive(name: String) {
    LAST_FRAME.lock().unwrap().get_or_insert_with(std::collections::HashMap::new).insert(name, std::time::Instant::now());
}

/// On / off: previews drawn by the graphics card. Open previews are opened again to switch.
#[tauri::command]
pub fn set_previews_gpu(app: AppHandle, on: bool) {
    with_layout(&app, |layout| layout.gpu = on);
    save_soon(&app);
    let windows = all_open(&app);
    destroy_all(&app, windows);
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(800));
        if let Some(app) = crate::mainthread::app() {
            let _ = open_previews(app.clone());
        }
    });
}

/// One client's picture as a data URL, for its preview window to draw. The capture and JPEG
/// encode run on a blocking thread so a preview never stalls the UI thread.
#[tauri::command]
pub async fn preview_frame(
    name: String,
    width: Option<u32>,
    quality: Option<u8>,
) -> Result<String, String> {
    let w = width.unwrap_or(480).clamp(120, 1280);
    let q = quality.unwrap_or(70).clamp(30, 90);
    LAST_FRAME.lock().unwrap().get_or_insert_with(std::collections::HashMap::new).insert(name.clone(), std::time::Instant::now());
    tauri::async_runtime::spawn_blocking(move || {
        let jpeg = crate::capture::client_jpeg(&name, w, q)?;
        Ok(format!("data:image/jpeg;base64,{}", base64_encode(&jpeg)))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Bring a client to the front (its preview was clicked).
#[tauri::command]
pub fn preview_focus(name: String) -> bool {
    crate::capture::focus_client(&name)
}

/// The EVE client in front (a character or "Login N"), so its preview can light up.
#[tauri::command]
pub fn active_client() -> Option<String> {
    crate::clipboard::foreground_client()
}

/// A preview page asking how to show itself (edit mode, on/off, click-through, opacity).
#[tauri::command]
pub fn preview_mode(app: AppHandle, name: String) -> serde_json::Value {
    mode_json(&app, &name)
}

/// The saved layout (for Home: edit mode on/off, which clients are hidden / click-through).
#[tauri::command]
pub fn preview_layout(app: AppHandle) -> Layout {
    with_layout(&app, |layout| layout.clone())
}

/// Open (or refocus) a preview for every open EVE client that's turned on (in edit mode:
/// every open client, so hidden ones can be turned back on). Idempotent.
///
/// The windows are built off the main thread (building them inside the command would block the
/// UI thread until each webview is ready, which froze the whole app), so this returns at once.
#[tauri::command]
pub fn open_previews(app: AppHandle) -> Result<usize, String> {
    AUTO_PAUSED.store(false, std::sync::atomic::Ordering::Relaxed);
    let clients = crate::clipboard::open_clients();
    if clients.is_empty() {
        return Err("No EVE clients are open.".to_string());
    }
    // 22 Nov: Devil's Peepshow shows the previews when it runs.
    if crate::clienttools::peepshow_owns() {
        crate::mailbox::send(crate::mailbox::To::Peepshow, serde_json::json!({ "do": "open_previews" }));
        return Ok(clients.len());
    }
    let edit = edit_mode(&app);
    let logins = with_layout(&app, |layout| layout.login_previews);
    let wanted: Vec<String> = clients
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| edit || prefs_for(&app, name).enabled)
        .filter(|name| logins || !crate::clipboard::is_login_label(name))
        .collect();
    let count = wanted.len();
    for name in &wanted {
        if let Some(existing) = preview_of(&app, name) {
            existing.show();
            apply_mode(&app, &existing, name);
        }
    }
    tauri::async_runtime::spawn(async move {
        let mut built = Vec::new();
        for name in wanted {
            let label = label_for(&name);
            // 28 Nov (dev.313): claimed first, so two of these running at once (a batch of
            // new clients and "a preview died, open them again") can't both build the same
            // preview: the second one's window replaced the first in Tauri's list and the first
            // stayed on screen for good (7 of them after every client closed).
            if !BUILDING.lock().unwrap().insert(label.clone()) {
                continue;
            }
            if preview_of(&app, &name).is_none() {
                build_preview(&app, &name);
                built.push(name);
            }
            BUILDING.lock().unwrap().remove(&label);
        }
        log::info!("previews opened{}", if built.is_empty() { String::new() } else { format!(": new ones for {}", built.join(", ")) });
    });
    Ok(count)
}

/// Preview labels being built right now.
static BUILDING: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());

pub(crate) fn build_preview(app: &AppHandle, name: &str) {
    let label = label_for(name);
    // 7 Dec (Tsa): a login screen that was a character a moment ago (logged out) opens where that
    // character's preview was; a fresh login screen opens in its own spot.
    let was = crate::clipboard::is_login_label(name)
        .then(|| crate::clipboard::open_clients().into_iter().find(|(n, _)| n == name).map(|(_, h)| h))
        .flatten()
        .and_then(crate::clipboard::character_before);
    let prefs = match &was {
        Some(character) => prefs_for(app, character),
        None => prefs_for(app, name),
    };
    if native_on(app) {
        build_native(app, name, &prefs);
        return;
    }
    let init = format!(
        "window.__PREVIEW_NAME__ = {};",
        serde_json::Value::String(name.to_string())
    );
    let url = format!("preview.html?name={}", urlencode(name));
    let built = WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url.into()))
        .initialization_script(init)
        .title(format!("{name} · preview"))
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .shadow(false)
        .resizable(true)
        .inner_size(DEFAULT_SIZE.0, DEFAULT_SIZE.1)
        .min_inner_size(MIN_SIZE.0, MIN_SIZE.1)
        // Hidden until it's in its saved spot (no flash in the default corner).
        .visible(false)
        .build();
    let window = match built {
        Ok(window) => window,
        Err(err) => {
            log::warn!("couldn't open preview for {name}: {err}");
            return;
        }
    };
    crate::clientbar::tool_window(&window);
    if let Some(hwnd) = crate::clientbar::our_hwnd(&window) {
        let _ = app.run_on_main_thread(move || tiny::allow(hwnd));
    }
    if let (Some(w), Some(h)) = (prefs.w, prefs.h) {
        let _ = window.set_size(PhysicalSize::new(
            w.max(MIN_SIZE.0 as u32),
            h.max(MIN_SIZE.1 as u32),
        ));
    }
    if let (Some(x), Some(y)) = (prefs.x, prefs.y) {
        let _ = window.set_position(PhysicalPosition::new(x, y));
    }
    let _ = window.show();
    apply_mode(app, &Pv::Web(window.clone()), name);
    // 28 Nov: the picture from the graphics card (Windows' live thumbnail), made on the main
    // thread right under this window.
    if with_layout(app, |layout| layout.gpu) {
        let source = crate::clipboard::open_clients().into_iter().find(|(n, _)| n == name).map(|(_, h)| h);
        match (crate::clientbar::our_hwnd(&window), source) {
            (Some(overlay), Some(source)) => {
                let label = label.clone();
                let _ = app.run_on_main_thread(move || crate::previewgpu::attach(&label, overlay, source));
            }
            _ => crate::previewgpu::no_thumb(&label),
        }
    }

    // In edit mode, remember where it's dragged and how big it's made.
    let app_for_events = app.clone();
    let name_for_events = name.to_string();
    let label_for_events = label.clone();
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            crate::previewgpu::detach(&label_for_events);
            return;
        }
        // Only while arranging (23 Nov: login screen previews too; they were movable any time).
        if !edit_mode(&app_for_events) {
            return;
        }
        match event {
            WindowEvent::Moved(pos) => {
                with_layout(&app_for_events, |layout| {
                    let prefs = layout.clients.entry(name_for_events.clone()).or_default();
                    prefs.x = Some(pos.x);
                    prefs.y = Some(pos.y);
                });
                save_soon(&app_for_events);
                crate::previewtools::on_preview_changed(&app_for_events, &name_for_events);
            }
            WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => {
                with_layout(&app_for_events, |layout| {
                    let prefs = layout.clients.entry(name_for_events.clone()).or_default();
                    prefs.w = Some(size.width);
                    prefs.h = Some(size.height);
                });
                save_soon(&app_for_events);
                crate::previewtools::on_preview_changed(&app_for_events, &name_for_events);
            }
            _ => {}
        }
    });
}

/// 8 Dec: a preview drawn by Peepshow (nativepreview.rs), with the graphics card's thumbnail under
/// it. Not on the main thread (it waits a moment for the window).
fn build_native(app: &AppHandle, name: &str, prefs: &ClientPrefs) {
    let w = prefs.w.unwrap_or(DEFAULT_SIZE.0 as u32).max(MIN_SIZE.0 as u32) as i32;
    let h = prefs.h.unwrap_or(DEFAULT_SIZE.1 as u32).max(MIN_SIZE.1 as u32) as i32;
    // Never placed: a step down and right of the last new one (not all on one spot).
    let (x, y) = match (prefs.x, prefs.y) {
        (Some(x), Some(y)) => (x, y),
        _ => {
            let n = crate::nativepreview::names().len() as i32;
            (120 + (n % 12) * 24, 120 + (n % 12) * 24)
        }
    };
    let look = native_look(app, name);
    let Some(overlay) = crate::nativepreview::open(name, (x, y, w, h), look) else {
        log::warn!("couldn't open the drawn preview for {name}");
        return;
    };
    crate::nativepreview::show(name, true);
    let label = label_for(name);
    let source = crate::clipboard::open_clients().into_iter().find(|(n, _)| n == name).map(|(_, h)| h);
    match source {
        Some(source) => {
            let (app2, name2) = (app.clone(), name.to_string());
            let _ = app.run_on_main_thread(move || {
                crate::previewgpu::attach(&label, overlay, source);
                if crate::previewgpu::state(&label) == Some(false) {
                    crate::nativepreview::set_look(&name2, native_look(&app2, &name2));
                }
            });
        }
        None => crate::previewgpu::no_thumb(&label),
    }
}

/// 28 Nov: a preview window Tauri lost track of (closed and opened again in a moment while a
/// dozen clients started) stayed on screen saying "failed to acquire webview reference", with
/// nothing to close it. Every few seconds: any visible tool window of ours that Tauri doesn't
/// know is hidden and closed.
mod orphans {
    #[cfg(windows)]
    pub fn sweep(app: &tauri::AppHandle) {
        sweep_with(app, false);
    }

    /// Close every preview window of ours by its window, known to Tauri or not (Close previews).
    #[cfg(windows)]
    pub fn close_every(app: &tauri::AppHandle) {
        sweep_with(app, true);
    }

    #[cfg(windows)]
    fn sweep_with(app: &tauri::AppHandle, every: bool) {
        use tauri::Manager;
        use windows_sys::Win32::Foundation::{HWND, LPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, ShowWindow, GWL_EXSTYLE, SW_HIDE, WM_CLOSE, WS_EX_TOOLWINDOW};
        let known: Vec<isize> = app.webview_windows().values().filter_map(crate::clientbar::our_hwnd).collect();
        // 28 Nov (dev.308): a preview Tauri still lists but can't reach ("failed to acquire
        // webview reference") is closed too once its client is gone.
        let open: Vec<String> = crate::clipboard::open_clients().into_iter().map(|(n, _)| n).collect();
        let me = std::process::id();
        let mut found: Vec<isize> = Vec::new();
        let mut lost: Vec<isize> = Vec::new();
        unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> i32 {
            // SAFETY: `data` is the Vec passed below, alive for the whole EnumWindows call.
            let list = unsafe { &mut *(data as *mut Vec<isize>) };
            list.push(hwnd as isize);
            1
        }
        // SAFETY: the callback only pushes handles into the Vec.
        unsafe { EnumWindows(Some(each), &mut found as *mut Vec<isize> as LPARAM) };
        for h in found {
            let hwnd = h as HWND;
            let mut pid = 0u32;
            // SAFETY: plain queries on a window handle.
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            if pid != me || unsafe { IsWindowVisible(hwnd) } == 0 {
                continue;
            }
            let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
            if !every && ex & WS_EX_TOOLWINDOW == 0 {
                continue;
            }
            // 28 Nov (dev.294): only a lost *preview* counts, known by its title ("Login 8 ·
            // preview"). dev.292–293 also closed Tauri's own hidden "Tao Thread Event Target"
            // window, which every window of the program needs: Peepshow stopped answering a few
            // seconds after it started (its window wouldn't open, the pedal key couldn't be
            // recorded).
            let mut title = [0u16; 256];
            let n = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) };
            let title = String::from_utf16_lossy(&title[..n.max(0) as usize]);
            let mut class = [0u16; 64];
            let n = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
            let class = String::from_utf16_lossy(&class[..n.max(0) as usize]);
            if every && title.ends_with(" · preview") {
                log::info!("previews: Close previews: window {title:?} class {class:?}, tool window: {}, known to Tauri: {}", ex & WS_EX_TOOLWINDOW != 0, known.contains(&h));
            }
            if !is_lost_preview(&title, &class) {
                continue;
            }
            if !every && known.contains(&h) && title.strip_suffix(" · preview").is_none_or(|name| open.iter().any(|n| n == name)) {
                continue;
            }
            if !every {
                log::info!("previews: closed a leftover window Tauri had lost ({title})");
            }
            // SAFETY: hide it at once; ask it to close.
            unsafe {
                ShowWindow(hwnd, SW_HIDE);
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
            lost.push(h);
        }
        // dev.313: and destroy it on the thread that owns it (a lost window ignored WM_CLOSE:
        // Tauri no longer knew which window it was).
        if !lost.is_empty() {
            let _ = app.run_on_main_thread(move || {
                for h in lost {
                    // SAFETY: our own windows, destroyed on the main thread that made them.
                    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(h as HWND) };
                }
            });
        }
    }

    #[cfg(not(windows))]
    pub fn sweep(_app: &tauri::AppHandle) {}

    #[cfg(not(windows))]
    pub fn close_every(_app: &tauri::AppHandle) {}

    /// A window of ours Tauri lost that the sweep may close: a preview (by its title), never
    /// Tauri's or Windows' own windows.
    pub(crate) fn is_lost_preview(title: &str, class: &str) -> bool {
        // dev.313: Tauri's hidden helper by its exact name (a "Tao…" prefix could also match
        // the previews' own window class, and the sweep never closed one).
        title.ends_with(" · preview") && class != "Tao Thread Event Target" && !class.starts_with('#')
    }

    #[cfg(test)]
    mod tests {
        use super::is_lost_preview;

        #[test]
        fn only_previews_are_swept() {
            assert!(is_lost_preview("Login 8 · preview", "Window Class"));
            assert!(is_lost_preview("Login 8 · preview", "Tao Window"));
            assert!(!is_lost_preview("", "Tao Thread Event Target"));
            assert!(!is_lost_preview("Login 8 · preview", "Tao Thread Event Target"));
            assert!(!is_lost_preview("Devil's Peepshow", "Window Class"));
            assert!(!is_lost_preview("", "#32768"));
        }
    }
}

/// 27 Nov: Windows wouldn't let a preview be dragged smaller than 136 × 39 (its default smallest
/// window, which Tauri's minimum size didn't lower): a preview couldn't be resized by hand to one
/// cell of a 64×64 grid. The preview's window now answers that question itself.
mod tiny {
    #[cfg(windows)]
    mod imp {
        use std::collections::HashMap;
        use std::sync::Mutex;
        use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::{CallWindowProcW, SetWindowLongPtrW, GWLP_WNDPROC, MINMAXINFO, WM_GETMINMAXINFO, WM_NCDESTROY, WNDPROC};

        /// Each preview window's own handler from before, to pass everything else on to.
        static BEFORE: Mutex<Option<HashMap<isize, isize>>> = Mutex::new(None);

        unsafe extern "system" fn handler(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            let before = BEFORE.lock().unwrap().as_ref().and_then(|m| m.get(&(hwnd as isize)).copied()).unwrap_or(0);
            // SAFETY: `before` is the window's previous handler, saved when we replaced it.
            let proc_: WNDPROC = unsafe { std::mem::transmute::<isize, WNDPROC>(before) };
            // SAFETY: passing the message on to that handler, as Windows would have.
            let result = unsafe { CallWindowProcW(proc_, hwnd, msg, w, l) };
            if msg == WM_GETMINMAXINFO && l != 0 {
                // SAFETY: Windows passes a MINMAXINFO for this message.
                let info = unsafe { &mut *(l as *mut MINMAXINFO) };
                info.ptMinTrackSize = POINT { x: 8, y: 6 };
            }
            if msg == WM_NCDESTROY {
                if let Some(map) = BEFORE.lock().unwrap().as_mut() {
                    map.remove(&(hwnd as isize));
                }
            }
            result
        }

        pub fn allow(hwnd: isize) {
            let mut guard = BEFORE.lock().unwrap();
            let map = guard.get_or_insert_with(HashMap::new);
            if map.contains_key(&hwnd) {
                return;
            }
            // SAFETY: our own window, on the thread that owns it (called on the main thread).
            let before = unsafe { SetWindowLongPtrW(hwnd as HWND, GWLP_WNDPROC, handler as usize as isize) };
            if before != 0 {
                map.insert(hwnd, before);
            }
        }
    }

    #[cfg(windows)]
    pub fn allow(hwnd: isize) {
        imp::allow(hwnd);
    }

    #[cfg(not(windows))]
    pub fn allow(_hwnd: isize) {}
}

/// Edit mode on / off for every preview. On: every open client gets a preview (hidden ones
/// dimmed), all can be moved and nothing clicks through. Off: hidden ones close, the rest
/// lock in place and the click-through ones let clicks through.
#[tauri::command]
pub fn set_preview_edit(app: AppHandle, on: bool) -> Result<(), String> {
    with_layout(&app, |layout| layout.edit = on);
    save_soon(&app);
    let snap = with_layout(&app, |layout| layout.snap_on);
    crate::previewtools::show_grid(&app, on && snap);
    if on {
        // Make sure every open client has a preview to arrange.
        let _ = open_previews(app.clone());
    }
    for pv in all_open(&app) {
        let Some(name) = pv.name() else {
            continue;
        };
        if !on && !prefs_for(&app, &name).enabled {
            destroy_all(&app, vec![pv]);
            continue;
        }
        apply_mode(&app, &pv, &name);
    }
    Ok(())
}

/// Change one client's preview: shown, click-through, opacity.
#[tauri::command]
pub fn set_preview_client(
    app: AppHandle,
    name: String,
    enabled: Option<bool>,
    click_through: Option<bool>,
    opacity: Option<f64>,
) -> Result<(), String> {
    with_layout(&app, |layout| {
        let prefs = layout.clients.entry(name.clone()).or_default();
        if let Some(enabled) = enabled {
            prefs.enabled = enabled;
        }
        if let Some(click_through) = click_through {
            prefs.click_through = click_through;
        }
        if let Some(opacity) = opacity {
            prefs.opacity = opacity.clamp(0.2, 1.0);
        }
    });
    save_soon(&app);
    if let Some(pv) = preview_of(&app, &name) {
        if !edit_mode(&app) && !prefs_for(&app, &name).enabled {
            destroy_all(&app, vec![pv]);
        } else {
            apply_mode(&app, &pv, &name);
        }
    } else if enabled == Some(true) && crate::clipboard::open_clients().iter().any(|(n, _)| *n == name) {
        // 23 Nov: Shown ticked again: its preview was closed when it was unticked, so open it.
        let app2 = app.clone();
        tauri::async_runtime::spawn(async move { build_preview(&app2, &name) });
    }
    Ok(())
}

/// Patch 70: open previews by themselves when EVE clients start (Home's switch).
/// On / off: hide the preview of the client in front.
#[tauri::command]
pub fn set_previews_hide_active(app: AppHandle, on: bool) {
    with_layout(&app, |layout| layout.hide_active = on);
    save_soon(&app);
    if !on {
        let windows = all_open(&app);
        let _ = app.run_on_main_thread(move || {
            for window in windows {
                window.show();
            }
        });
    } else {
        push_active(&app, crate::clipboard::foreground_client().as_deref());
    }
}

/// On / off: previews for clients at the login / character-select screen.
#[tauri::command]
pub fn set_previews_logins(app: AppHandle, on: bool) {
    with_layout(&app, |layout| layout.login_previews = on);
    save_soon(&app);
    if !on {
        let gone: Vec<Pv> = all_open(&app).into_iter().filter(|p| p.name().is_some_and(|n| crate::clipboard::is_login_label(&n))).collect();
        destroy_all(&app, gone);
    }
}

/// How often each preview should ask for a picture: twice a second with a few previews,
/// slower as there are more (the total stays around 16 pictures a second).
#[tauri::command]
pub fn preview_interval(app: AppHandle) -> u64 {
    let open = app.webview_windows().keys().filter(|l| l.starts_with(PREFIX)).count() as u64;
    (open * 1000 / 16).clamp(500, 3000)
}

/// The snap grid in pixels (0 = off), for arranging EVE windows too.
#[allow(dead_code)]
pub fn snap_grid(app: &AppHandle) -> u32 {
    with_layout(app, |layout| layout.snap)
}

/// The snap grid in pixels (0 = off).
#[tauri::command]
pub fn set_previews_snap(app: AppHandle, grid: u32) {
    with_layout(&app, |layout| layout.snap = grid.min(100));
    save_soon(&app);
}

/// One rectangle snapped: round to the grid, then edges within `pull` px of another
/// rectangle's edge line up with it (side by side or flush).
pub fn snap_rect(rect: (i32, i32, i32, i32), others: &[(i32, i32, i32, i32)], grid: i32, pull: i32) -> (i32, i32, i32, i32) {
    let round = |v: i32| if grid > 1 { ((v as f64 / grid as f64).round() as i32) * grid } else { v };
    let (mut x, mut y, mut w, mut h) = (round(rect.0), round(rect.1), round(rect.2).max(MIN_SIZE.0 as i32), round(rect.3).max(MIN_SIZE.1 as i32));
    for &(ox, oy, ow, oh) in others {
        for target in [ox, ox + ow] {
            if (x - target).abs() <= pull {
                x = target;
            } else if (x + w - target).abs() <= pull {
                x = target - w;
            }
        }
        for target in [oy, oy + oh] {
            if (y - target).abs() <= pull {
                y = target;
            } else if (y + h - target).abs() <= pull {
                y = target - h;
            }
        }
    }
    (x, y, w, h)
}

/// Not used for now (patch 119: no snapping by itself on Done); kept for the coming snap settings.
#[allow(dead_code)]
fn snap_all(app: &AppHandle) {
    let grid = with_layout(app, |layout| layout.snap) as i32;
    if grid == 0 {
        return;
    }
    let windows: Vec<(String, WebviewWindow)> = app.webview_windows().into_iter().filter(|(l, _)| l.starts_with(PREFIX)).filter_map(|(_, w)| name_of_window(&w).map(|n| (n, w))).collect();
    let mut placed: Vec<(i32, i32, i32, i32)> = Vec::new();
    for (name, window) in windows {
        let (Ok(pos), Ok(size)) = (window.outer_position(), window.inner_size()) else { continue };
        let (x, y, w, h) = snap_rect((pos.x, pos.y, size.width as i32, size.height as i32), &placed, grid, 12);
        placed.push((x, y, w, h));
        let _ = window.set_position(PhysicalPosition::new(x, y));
        let _ = window.set_size(PhysicalSize::new(w as u32, h as u32));
        with_layout(app, |layout| {
            let prefs = layout.clients.entry(name).or_default();
            prefs.x = Some(x);
            prefs.y = Some(y);
            prefs.w = Some(w as u32);
            prefs.h = Some(h as u32);
        });
    }
    save_soon(app);
}

#[tauri::command]
pub fn set_previews_auto(app: AppHandle, on: bool) {
    with_layout(&app, |layout| layout.auto_open = on);
    save_soon(&app);
}

/// Patch 70: watch the client in front and the clients open. The client in front is pushed to
/// every preview the moment it changes (the green border no longer waits for a picture), and
/// new EVE clients get their previews without anyone pressing a button.
pub fn start_watch(_app: AppHandle) {
    std::thread::spawn(move || {
        // Each look runs on the main thread (mainthread.rs: Tauri's window handles must not be
        // cloned on this thread).
        let state: std::sync::Arc<Mutex<WatchState>> = Default::default();
        loop {
            std::thread::sleep(std::time::Duration::from_millis(80));
            let state = state.clone();
            crate::mainthread::run(move |app| watch_tick(app, &mut state.lock().unwrap()));
        }
    });
}

#[derive(Default)]
struct WatchState {
    front: Option<String>,
    front_handle: isize,
    known: std::collections::BTreeSet<String>,
    last_open: std::collections::BTreeSet<String>,
    tick: u32,
    /// The first look at the clients has been taken (the ones open then were already running).
    primed: bool,
}

/// 8 Dec (Tsa: "Peepshow kept pushing me out of the game in fullscreen"): previews hidden
/// because a fullscreen client is in front on their screen.
static FULLSCREEN_HIDDEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether two rectangles share any pixels.
fn overlaps(a: crate::clientwindows::Spot, b: crate::clientwindows::Spot) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// A fullscreen client in front gets its screen to itself: the previews on that screen hide
/// (anything of ours on top drops a fullscreen game back to the desktop) and come back as soon
/// as something else is in front.
fn fullscreen_guard(app: &AppHandle, front: isize) {
    // 28 Dec (Tsa: "all of the previews disappear when I click my windows desktop"): EVE only.
    let screen = (front != 0 && crate::clipboard::is_eve_window(front) && crate::clientbar::is_fullscreen(front)).then(|| crate::clientwindows::window_spot(front)).flatten();
    let windows = all_open(app);
    let mut hidden = FULLSCREEN_HIDDEN.lock().unwrap();
    let (hide, show): (Vec<Pv>, Vec<Pv>) = match screen {
        Some(screen) => {
            let hide: Vec<Pv> = windows.into_iter().filter(|w| w.rect().is_some_and(|r| overlaps(r, screen)) && w.name().is_some_and(|n| !hidden.contains(&n))).collect();
            hidden.extend(hide.iter().filter_map(Pv::name));
            (hide, Vec::new())
        }
        None if !hidden.is_empty() => {
            let back: Vec<String> = std::mem::take(&mut *hidden);
            (Vec::new(), windows.into_iter().filter(|w| w.name().is_some_and(|n| back.contains(&n))).collect())
        }
        None => return,
    };
    drop(hidden);
    if hide.is_empty() && show.is_empty() {
        return;
    }
    let _ = app.run_on_main_thread(move || {
        for window in hide {
            window.hide();
        }
        for window in show {
            window.show();
        }
    });
}

/// Whether a preview is hidden for a fullscreen client (nothing else shows it meanwhile).
fn hidden_for_fullscreen(name: Option<&str>) -> bool {
    name.is_some_and(|n| FULLSCREEN_HIDDEN.lock().unwrap().iter().any(|h| h == n))
}

fn watch_tick(app: &AppHandle, st: &mut WatchState) {
    let handle = crate::clipboard::foreground_handle();
    if handle != st.front_handle {
        st.front_handle = handle;
        fullscreen_guard(app, handle);
        let now = crate::clipboard::foreground_client();
        if now.is_some() && now != st.front {
            st.front = now.clone();
            *LAST_FRONT.lock().unwrap() = now.clone();
            push_active(app, st.front.as_deref());
        }
    }
    st.tick += 1;
    // 8 Dec: drawn previews: the marks and the character Enter logs into, every ~5 s (the page
    // asked by itself every 5 / 30 s).
    if st.tick % 60 == 30 {
        for name in crate::nativepreview::names() {
            crate::nativepreview::set_look(&name, native_look(app, &name));
        }
    }
    hover_square(app);
    sync_gpu(app);
    if st.tick % 40 == 0 {
        orphans::sweep(app);
    }
    if st.tick % 12 == 0 && !crate::arrange::arranging() {
        crate::clientwindows::hold(app);
    }
    if st.tick % 5 != 0 {
        return;
    }
    // Every 0.4 s: a client that has closed takes its preview with it (gone two checks in
    // a row, so a title change while logging in doesn't count). Not in edit mode; the
    // preview comes back by itself when that client starts again.
    let open: std::collections::BTreeSet<String> = crate::clipboard::open_clients()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    if !with_layout(app, |layout| layout.edit) {
        let gone: Vec<Pv> = all_open(app)
            .into_iter()
            .filter(|pv| {
                // 28 Nov (dev.307): by its label, not its title: a dead preview's title can't
                // be read, and it stayed after its client closed.
                let label = pv.label();
                !open.iter().chain(st.last_open.iter()).any(|n| label_for(n) == label)
            })
            .collect();
        if !gone.is_empty() {
            // Windows are closed on the main thread: closing one from this watcher
            // thread left its frame on screen with a dead page inside.
            destroy_all(app, gone);
        }
    }
    // 8 Dec: a client closed: its profile's files are written now (a new launcher profile's
    // first ones too), so one look for profiles left in EVE's Fullscreen.
    if open.len() < st.last_open.len() {
        crate::windowfix::sweep_fullscreen_soon(std::time::Duration::from_secs(10));
    }
    st.last_open = open.clone();
    // Every 2 s: a preview that hasn't asked for a picture for 20 s while its client is open
    // (and that's been open 20 s) has died: close it and open it again.
    if st.tick % 25 == 12 && !with_layout(app, |layout| layout.edit) {
        let now = std::time::Instant::now();
        let mut first = FIRST_SEEN.lock().unwrap();
        let first = first.get_or_insert_with(std::collections::HashMap::new);
        let windows: Vec<(String, WebviewWindow)> = app.webview_windows().into_iter().filter(|(l, _)| l.starts_with(PREFIX)).collect();
        first.retain(|l, _| windows.iter().any(|(w, _)| w == l));
        let last = LAST_FRAME.lock().unwrap().clone().unwrap_or_default();
        let mut dead: Vec<Pv> = Vec::new();
        for (label, window) in windows {
            let since = *first.entry(label.clone()).or_insert(now);
            // A hidden preview ("hide the one in front", unticked) doesn't ask: not dead.
            if !window.is_visible().unwrap_or(false) {
                first.insert(label.clone(), now);
                continue;
            }
            let Some(name) = open.iter().find(|n| label_for(n) == label) else { continue };
            let asked = last.get(name).copied().unwrap_or(since);
            if now.duration_since(since) > std::time::Duration::from_secs(20) && now.duration_since(asked) > std::time::Duration::from_secs(20) {
                log::info!("previews: {name}'s preview stopped updating: opening it again");
                first.remove(&label);
                dead.push(Pv::Web(window));
            }
        }
        if !dead.is_empty() {
            destroy_all(app, dead);
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(1500));
                if let Some(app) = crate::mainthread::app() {
                    let _ = open_previews(app.clone());
                }
            });
        }
    }
    // Every 2 s: new clients get their previews.
    if st.tick % 25 == 0 {
        let new_names: Vec<String> = open.iter().filter(|name| !st.known.contains(*name)).cloned().collect();
        let fresh = new_names.iter().any(|n| !crate::clipboard::is_login_label(n));
        // 23 Nov: a new login screen opens previews too (when login previews are on); before,
        // only a logged-in client did, so a batch of login screens got none.
        let logins = with_layout(app, |layout| layout.login_previews);
        let wants_preview = fresh || (logins && new_names.iter().any(|n| crate::clipboard::is_login_label(n)));
        st.known = open;
        if !new_names.is_empty() {
            log::info!("new clients: {}", new_names.join(", "));
        }
        // 27 Nov: clients already running when the app (or Peepshow) starts aren't new: they stay
        // where they are (restarting Peepshow moved LuigiSquirrel to an old spot).
        let first = !st.primed;
        st.primed = true;
        if fresh && first {
            log::info!("clients open at start-up stay where they are");
        } else if fresh {
            // A new client (or one that just logged in) goes to its remembered spot.
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(2));
                if let Some(app) = crate::mainthread::app() {
                    crate::clientwindows::on_new_clients(app, &new_names);
                }
            });
        }
        if wants_preview {
            let paused = AUTO_PAUSED.load(std::sync::atomic::Ordering::Relaxed);
            let auto = with_layout(app, |layout| layout.auto_open);
            let app = app.clone();
            // Give a new client a moment to draw something before its preview opens.
            let open_now = all_open(&app).len();
            if paused || !auto {
                log::info!("no previews for them: {}", if paused { "previews were closed by hand (Open previews starts them again)" } else { "Open by themselves is off" });
            } else if open_now >= AUTO_MAX {
                log::info!("no previews for them: {open_now} previews open already (the most that open by themselves)");
            } else {
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    let _ = open_previews(app);
                });
            }
        }
    }
}

/// The EVE client that was in front last (stays when you switch to another program).
static LAST_FRONT: Mutex<Option<String>> = Mutex::new(None);

#[tauri::command]
pub fn last_eve_client() -> Option<String> {
    LAST_FRONT.lock().unwrap().clone()
}

/// Tell every preview which client is in front now (and, with "hide the one in front", hide
/// that client's preview and bring the others back).
pub fn push_active(app: &AppHandle, name: Option<&str>) {
    let arg = serde_json::to_string(&name).unwrap_or_else(|_| "null".into());
    let (hide, edit) = with_layout(app, |layout| (layout.hide_active, layout.edit));
    if hide && !edit {
        let front = name.map(str::to_string);
        let windows = all_open(app);
        let _ = app.run_on_main_thread(move || {
            for window in windows {
                let is_front = front.is_some() && window.name() == front;
                if is_front {
                    window.hide();
                } else if !hidden_for_fullscreen(window.name().as_deref()) {
                    window.show();
                }
            }
        });
    }
    for n in crate::nativepreview::names() {
        let active = name == Some(n.as_str());
        crate::nativepreview::update(&n, |l| l.active = active);
    }
    for (label, window) in app.webview_windows() {
        if label.starts_with(PREFIX) {
            let _ = window.eval(format!(
                "window.__previewActive && window.__previewActive({arg});"
            ));
        }
    }
}

/// The master opacity for every preview at once (Home's slider).
#[tauri::command]
pub fn set_previews_opacity(app: AppHandle, opacity: f64) {
    with_layout(&app, |layout| layout.opacity = opacity.clamp(0.1, 1.0));
    save_soon(&app);
    for pv in all_open(&app) {
        if let Some(name) = pv.name() {
            apply_mode(&app, &pv, &name);
        }
    }
}

/// Patch 116: a stack's square on a preview: that client joins or leaves that stack.
#[tauri::command]
pub fn set_preview_group(app: AppHandle, name: String, group: String, on: bool) -> Result<(), String> {
    crate::launch::set_stack_member(&app, &group, &name, on)?;
    refresh_modes(&app);
    Ok(())
}

/// Home's switch: the hotkey-group square and orange frame on every preview.
#[tauri::command]
pub fn set_previews_group_marks(app: AppHandle, on: bool) {
    with_layout(&app, |layout| layout.group_marks = on);
    save_soon(&app);
    refresh_modes(&app);
}

/// Send every open preview its mode again (after a group or a setting changed).
pub fn refresh_modes(app: &AppHandle) {
    for pv in all_open(app) {
        if let Some(name) = pv.name() {
            apply_mode(app, &pv, &name);
        }
    }
}

/// Patch 114: every preview this size (physical pixels), open ones and the saved spots of the rest.
#[tauri::command]
pub fn set_previews_size(app: AppHandle, width: u32, height: u32) {
    let (w, h) = (width.clamp(MIN_SIZE.0 as u32, 4000), height.clamp(MIN_SIZE.1 as u32, 4000));
    resize_all(&app, |_| (w, h));
}

/// Patch 114: every preview bigger or smaller by `factor` (e.g. 1.1 or 0.9).
#[tauri::command]
pub fn scale_previews(app: AppHandle, factor: f64) {
    let factor = factor.clamp(0.25, 4.0);
    resize_all(&app, |(w, h)| (((w as f64) * factor).round() as u32, ((h as f64) * factor).round() as u32));
}

fn resize_all(app: &AppHandle, size: impl Fn((u32, u32)) -> (u32, u32)) {
    let fit = |(w, h): (u32, u32)| (w.clamp(MIN_SIZE.0 as u32, 4000), h.clamp(MIN_SIZE.1 as u32, 4000));
    let open: Vec<(String, Pv)> = all_open(app).into_iter().filter_map(|p| p.name().map(|n| (n, p))).collect();
    with_layout(app, |layout| {
        for prefs in layout.clients.values_mut() {
            if let (Some(w), Some(h)) = (prefs.w, prefs.h) {
                let (w, h) = fit(size((w, h)));
                prefs.w = Some(w);
                prefs.h = Some(h);
            }
        }
    });
    for (name, window) in open {
        let now = window.rect().map(|r| (r.w as u32, r.h as u32)).unwrap_or((DEFAULT_SIZE.0 as u32, DEFAULT_SIZE.1 as u32));
        let saved = with_layout(app, |layout| layout.clients.get(&name).and_then(|p| p.w.zip(p.h)));
        // Saved ones were sized above; an open one with no saved size is sized from what it is now.
        let (w, h) = saved.unwrap_or_else(|| fit(size(now)));
        window.set_size(w, h);
        with_layout(app, |layout| {
            let prefs = layout.clients.entry(name).or_default();
            prefs.w = Some(w);
            prefs.h = Some(h);
        });
    }
    save_soon(app);
}

/// Patch 114: drag a preview by hand (login screen previews, outside edit mode).
#[tauri::command]
pub fn preview_start_drag(window: WebviewWindow) {
    let _ = window.start_dragging();
}

/// 23 Nov: resize a preview from any edge or corner with Windows' own resize (smooth): the
/// same as pressing on that edge of a normal window.
#[tauri::command]
pub fn preview_start_resize(window: WebviewWindow, edge: String) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, WM_NCLBUTTONDOWN};
        let hit = match edge.as_str() {
            "n" => HTTOP,
            "s" => HTBOTTOM,
            "e" => HTRIGHT,
            "w" => HTLEFT,
            "ne" => HTTOPRIGHT,
            "nw" => HTTOPLEFT,
            "se" => HTBOTTOMRIGHT,
            "sw" => HTBOTTOMLEFT,
            _ => return,
        };
        let Some(hwnd) = crate::clientbar::our_hwnd(&window) else { return };
        // SAFETY: our own window; the press on its edge starts Windows' resize loop.
        unsafe {
            ReleaseCapture();
            PostMessageW(hwnd as _, WM_NCLBUTTONDOWN, hit as usize, 0);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (window, edge);
    }
}

/// Click-through previews let every click through to the game, so their square couldn't be
/// clicked: while the pointer is over a click-through preview's square, that window takes
/// clicks again (labels here are the ones currently taking them).
static HOVER_OPEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn hover_square(app: &AppHandle) {
    let (edit, marks) = with_layout(app, |layout| (layout.edit, layout.group_marks));
    let cursor = if marks && !edit { app.cursor_position().ok() } else { None };
    for (label, window) in app.webview_windows() {
        if !label.starts_with(PREFIX) {
            continue;
        }
        let Some(name) = name_of_window(&window) else { continue };
        if edit || !prefs_for(app, &name).click_through {
            continue;
        }
        // The squares: 18 css px each, 4 apart, 4 from the right, 2 from the top (preview.html).
        let near = |c: &tauri::PhysicalPosition<f64>, squares: f64| {
            let (Ok(pos), Ok(size), Ok(scale)) = (window.outer_position(), window.outer_size(), window.scale_factor()) else { return false };
            let right = pos.x as f64 + size.width as f64;
            let left = right - (6.0 + 22.0 * squares) * scale;
            c.x >= left && c.x <= right && c.y >= pos.y as f64 && c.y <= pos.y as f64 + 24.0 * scale
        };
        // Cheap test first (room for 8 squares), then the real number of stacks.
        let over = cursor.is_some_and(|c| {
            if !near(&c, 8.0) {
                return false;
            }
            let stacks = crate::launch::stacks_for(app, &name).iter().filter(|s| s["state"] != "out").count();
            stacks > 0 && near(&c, stacks as f64)
        });
        let mut taking = HOVER_OPEN.lock().unwrap();
        let was = taking.contains(&label);
        if over != was {
            let _ = window.set_ignore_cursor_events(!over);
            if over {
                taking.push(label);
            } else {
                taking.retain(|l| *l != label);
            }
        }
    }
}

/// Patch 119: a preview's spot and size typed on the Preview settings page (physical pixels).
#[tauri::command]
pub fn set_preview_spot(app: AppHandle, name: String, x: i32, y: i32, w: u32, h: u32) {
    let (w, h) = (w.clamp(MIN_SIZE.0 as u32, 4000), h.clamp(MIN_SIZE.1 as u32, 4000));
    with_layout(&app, |layout| {
        let prefs = layout.clients.entry(name.clone()).or_default();
        prefs.x = Some(x);
        prefs.y = Some(y);
        prefs.w = Some(w);
        prefs.h = Some(h);
    });
    save_soon(&app);
    if let Some(pv) = preview_of(&app, &name) {
        pv.set_rect(x, y, w, h);
    }
}

/// Patch 119: every preview's settings and where its window is now, for the Preview settings page.
#[tauri::command]
pub fn preview_settings(app: AppHandle) -> serde_json::Value {
    let open: Vec<String> = crate::clipboard::open_clients().into_iter().map(|(n, _)| n).collect();
    let mut names: Vec<String> = with_layout(&app, |layout| layout.clients.keys().cloned().collect());
    // Every account's own login screen ("Login 1" for the first account), running or not.
    let account_logins = crate::clipboard::account_login_names();
    for name in open.iter().chain(&account_logins) {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    names.sort_by_key(|n| (crate::clipboard::is_login_label(n), n.to_lowercase()));
    let rows: Vec<serde_json::Value> = names
        .iter()
        .map(|name| {
            let prefs = prefs_for(&app, name);
            // Where its preview window really is now, when it's open.
            let live = preview_of(&app, name).and_then(|p| p.rect());
            let (x, y, w, h) = match live {
                Some(r) => (Some(r.x), Some(r.y), Some(r.w as u32), Some(r.h as u32)),
                None => (prefs.x, prefs.y, prefs.w, prefs.h),
            };
            serde_json::json!({
                "name": name,
                "running": open.contains(name),
                "previewOpen": live.is_some(),
                "enabled": prefs.enabled,
                "clickThrough": prefs.click_through,
                "opacity": prefs.opacity,
                "x": x, "y": y, "w": w, "h": h,
            })
        })
        .collect();
    serde_json::json!({ "clients": rows, "accountLogins": account_logins })
}

/// Resize the calling preview (its corner handle in edit mode), in physical pixels.
#[tauri::command]
pub fn preview_resize(window: WebviewWindow, width: u32, height: u32) {
    let _ = window.set_size(PhysicalSize::new(
        width.max(MIN_SIZE.0 as u32),
        height.max(MIN_SIZE.1 as u32),
    ));
}

/// Close one preview (its own ✕). In edit mode this also turns that client's preview off.
#[tauri::command]
pub fn close_preview(app: AppHandle, window: WebviewWindow) {
    if edit_mode(&app) {
        if let Some(name) = name_of_window(&window) {
            with_layout(&app, |layout| {
                layout.clients.entry(name).or_default().enabled = false
            });
            save_soon(&app);
        }
    }
    destroy_all(&app, vec![Pv::Web(window)]);
}

/// A drawn preview's ✕ (edit mode): that client's preview is turned off and closed.
fn close_preview_named(app: &AppHandle, name: &str) {
    if edit_mode(app) {
        with_layout(app, |layout| layout.clients.entry(name.to_string()).or_default().enabled = false);
        save_soon(app);
    }
    if let Some(pv) = preview_of(app, name) {
        destroy_all(app, vec![pv]);
    }
}

/// Close every preview window (and leave edit mode). New clients don't bring previews back
/// until Open previews is pressed again.
#[tauri::command]
pub fn close_previews(app: AppHandle) {
    AUTO_PAUSED.store(true, std::sync::atomic::Ordering::Relaxed);
    with_layout(&app, |layout| layout.edit = false);
    crate::previewtools::show_grid(&app, false);
    save_soon(&app);
    let all = all_open(&app);
    destroy_all(&app, all);
    crate::nativepreview::close_all();
    // A preview whose page died (e.g. Windows ran out of memory) is still a window but no
    // longer a webview window: close those by their window too.
    let frames: Vec<tauri::Window> = app.windows().into_iter().filter(|(label, _)| label.starts_with(PREFIX)).map(|(_, w)| w).collect();
    if !frames.is_empty() {
        let _ = app.run_on_main_thread(move || {
            for frame in frames {
                let _ = frame.hide();
                let _ = frame.destroy();
            }
        });
    }
    // dev.313: and any preview window Tauri lost track of.
    orphans::close_every(&app);
}

/// Set by Close previews, cleared by Open previews: stops new clients opening previews meanwhile.
static AUTO_PAUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Hide straight away, then destroy on the main thread (a destroy from elsewhere can leave the
/// frame up with "failed to acquire webview reference" inside).
/// Keep the graphics-card thumbnails under their previews (every watcher tick).
fn sync_gpu(app: &AppHandle) {
    let clients = crate::clipboard::open_clients();
    let (master, clients_prefs) = with_layout(app, |layout| (layout.opacity, layout.clients.clone()));
    let edit = edit_mode(app);
    let list: Vec<crate::previewgpu::Wanted> = all_open(app)
        .into_iter()
        .filter_map(|pv| {
            let label = pv.label();
            let overlay = pv.hwnd()?;
            let client = clients.iter().find(|(n, _)| label_for(n) == label);
            let opacity = client
                .and_then(|(n, _)| clients_prefs.get(n))
                .map(|p| if p.enabled { p.opacity * master } else { 0.25 })
                .unwrap_or(master);
            // A drawn preview's placing ghost fades its picture too.
            let ghost = match &pv {
                Pv::Native(n) => crate::nativepreview::look_of(n).map_or(1.0, |l| l.ghost),
                Pv::Web(_) => 1.0,
            };
            let through = !edit && client.and_then(|(n, _)| clients_prefs.get(n)).is_some_and(|p| p.click_through);
            Some(crate::previewgpu::Wanted { label, overlay, source: client.map(|c| c.1), opacity: opacity * ghost, through })
        })
        .collect();
    crate::previewgpu::sync(&list);
}

fn destroy_all(app: &AppHandle, windows: Vec<Pv>) {
    if windows.is_empty() {
        return;
    }
    for window in &windows {
        crate::previewgpu::detach(&window.label());
    }
    let mut web: Vec<WebviewWindow> = Vec::new();
    for window in windows {
        match window {
            Pv::Web(w) => {
                let _ = w.hide();
                web.push(w);
            }
            Pv::Native(n) => crate::nativepreview::close(&n),
        }
    }
    if web.is_empty() {
        return;
    }
    let _ = app.run_on_main_thread(move || {
        for window in web {
            let _ = window.destroy();
        }
    });
}

/// 8 Dec: drawn previews (on) or the old web ones (off): every open preview is opened again the
/// new way.
#[tauri::command]
pub fn set_previews_native(app: AppHandle, on: bool) {
    with_layout(&app, |layout| layout.native = on);
    save_soon(&app);
    let all = all_open(&app);
    destroy_all(&app, all);
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(800));
        if let Some(app) = crate::mainthread::app() {
            let _ = open_previews(app.clone());
        }
    });
}

/// Which character a preview window shows (from its title "Name · preview").
pub(crate) fn name_of_window(window: &WebviewWindow) -> Option<String> {
    window
        .title()
        .ok()
        .and_then(|title| title.strip_suffix(" · preview").map(str::to_string))
}

/// Pick an EVE-O Preview config file and bring in its thumbnail spots / sizes and its cycle
/// groups (as launch groups with their pedal hotkeys). Returns a short summary.
#[tauri::command]
pub async fn import_eveo(app: AppHandle) -> Result<String, String> {
    if crate::clienttools::peepshow_owns() {
        return Err("Previews are Devil's Peepshow's now: import EVE-O Preview from its window (Devil's Peepshow card → Import EVE-O Preview…).".into());
    }
    let app2 = app.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        app2.dialog()
            .file()
            .add_filter("EVE-O Preview settings", &["json"])
            .blocking_pick_file()
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(file) = picked else {
        return Ok("Nothing picked.".to_string());
    };
    let path = file.into_path().map_err(|e| e.to_string())?;
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("couldn't read {}: {e}", path.display()))?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("not an EVE-O Preview file: {e}"))?;
    let imported = parse_eveo(&value);

    let spots = imported.spots.len();
    with_layout(&app, |layout| {
        for spot in &imported.spots {
            let prefs = layout.clients.entry(spot.name.clone()).or_default();
            prefs.x = Some(spot.x);
            prefs.y = Some(spot.y);
            prefs.w = Some(spot.w);
            prefs.h = Some(spot.h);
        }
    });
    save_soon(&app);

    // 6 Dec: EVE-O's cycle groups are pedal cycles: they come in as stacks.
    let stacks: Vec<crate::launch::StackDef> = imported
        .groups
        .into_iter()
        .map(|g| crate::launch::StackDef {
            id: format!("stack-eveo-{}", g.number),
            name: format!("EVE-O cycle group {}", g.number),
            members: g.members,
            skipped: g.skipped,
            forward_hotkey: g.forward,
            backward_hotkey: g.backward,
            ..Default::default()
        })
        .collect();
    let group_count = stacks.len();
    crate::launch::import_stacks(&app, stacks)?;
    Ok(format!(
        "Imported {spots} preview spots and {group_count} cycle group(s) with their hotkeys."
    ))
}

// ---- EVE-O Preview import (pure, tested) -----------------------------------------------------

#[derive(Debug, PartialEq)]
pub struct Spot {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, PartialEq)]
pub struct CycleGroup {
    pub number: u32,
    pub forward: Option<String>,
    pub backward: Option<String>,
    pub members: Vec<String>,
    /// EVE-O "!Name" entries: in the group, switched off.
    pub skipped: Vec<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct EveoImport {
    pub spots: Vec<Spot>,
    pub groups: Vec<CycleGroup>,
}

/// "EVE - !Tsawind" -> "Tsawind"; plain "EVE" and placeholders -> None.
fn character_of(title: &str) -> Option<String> {
    let name = title
        .strip_prefix("EVE - ")?
        .trim()
        .trim_start_matches('!')
        .trim();
    let junk =
        name.is_empty() || name.starts_with("Example Toon") || name.starts_with("cycle group");
    (!junk).then(|| name.to_string())
}

/// "1311, 1767" -> (1311, 1767).
fn pair(text: &str) -> Option<(i64, i64)> {
    let mut parts = text.split(',').map(|part| part.trim().parse::<i64>());
    match (parts.next(), parts.next(), parts.next()) {
        (Some(Ok(a)), Some(Ok(b)), None) => Some((a, b)),
        _ => None,
    }
}

/// The first usable hotkey of a list ("" and dangling "Control+" are skipped).
fn hotkey(list: Option<&serde_json::Value>) -> Option<String> {
    list?
        .as_array()?
        .iter()
        .filter_map(|v| v.as_str())
        .map(str::trim)
        .find(|key| !key.is_empty() && !key.ends_with('+'))
        .map(str::to_string)
}

pub fn parse_eveo(config: &serde_json::Value) -> EveoImport {
    let mut out = EveoImport::default();

    let (default_w, default_h) = config
        .get("ThumbnailSize")
        .and_then(|v| v.as_str())
        .and_then(pair)
        .unwrap_or((320, 200));
    let sizes: BTreeMap<String, (i64, i64)> = config
        .get("PerClientThumbnailSize")
        .and_then(|v| v.as_object())
        .map(|map| {
            map.iter()
                .filter_map(|(title, size)| Some((character_of(title)?, pair(size.as_str()?)?)))
                .collect()
        })
        .unwrap_or_default();
    if let Some(flat) = config.get("FlatLayout").and_then(|v| v.as_object()) {
        for (title, spot) in flat {
            let (Some(name), Some((x, y))) = (character_of(title), spot.as_str().and_then(pair))
            else {
                continue;
            };
            if out.spots.iter().any(|known| known.name == name) {
                continue;
            }
            let (w, h) = sizes.get(&name).copied().unwrap_or((default_w, default_h));
            out.spots.push(Spot {
                name,
                x: x as i32,
                y: y as i32,
                w: w.max(MIN_SIZE.0 as i64) as u32,
                h: h.max(MIN_SIZE.1 as i64) as u32,
            });
        }
    }

    // EVE-O's single spot for a client at the login screen becomes our "Login 1" spot.
    if let Some((x, y)) = config
        .get("LoginThumbnailLocation")
        .and_then(|v| v.as_str())
        .and_then(pair)
    {
        let name = crate::clipboard::login_label(0);
        if !out.spots.iter().any(|known| known.name == name) {
            let (w, h) = (
                default_w.max(MIN_SIZE.0 as i64) as u32,
                default_h.max(MIN_SIZE.1 as i64) as u32,
            );
            out.spots.push(Spot {
                name,
                x: x as i32,
                y: y as i32,
                w,
                h,
            });
        }
    }

    // Same order whatever order the file's keys came in.
    out.spots.sort_by(|a, b| a.name.cmp(&b.name));

    let mut claimed: std::collections::HashSet<String> = std::collections::HashSet::new();
    for number in 1..=5u32 {
        let Some(order) = config
            .get(format!("CycleGroup{number}ClientsOrder"))
            .and_then(|v| v.as_object())
        else {
            continue;
        };
        let mut ranked: Vec<(i64, usize, String, bool)> = order
            .iter()
            .enumerate()
            .filter_map(|(i, (title, rank))| {
                // EVE-O's bare "EVE" entry = clients at the login / character-select screen.
                let name = if title.trim() == "EVE" {
                    crate::cycle::LOGIN_SCREENS.to_string()
                } else {
                    character_of(title)?
                };
                let off = title
                    .trim()
                    .strip_prefix("EVE - ")
                    .is_some_and(|rest| rest.trim_start().starts_with('!'));
                Some((rank.as_i64().unwrap_or(i64::MAX), i, name, off))
            })
            .collect();
        ranked.sort();
        let mut members: Vec<String> = Vec::new();
        let mut on: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (_, _, name, off) in ranked {
            if !off {
                on.insert(name.clone());
            }
            if !members.contains(&name) {
                members.push(name);
            }
        }
        // "!Name" switches a character off unless the group also lists it plainly.
        let skipped: Vec<String> = members
            .iter()
            .filter(|name| !on.contains(*name))
            .cloned()
            .collect();
        if members.is_empty() {
            continue;
        }
        // A key can only drive one group; the lower-numbered group keeps it (EVE-O's order).
        let mut claim =
            |key: Option<String>| key.filter(|k| claimed.insert(k.to_ascii_uppercase()));
        let forward = claim(hotkey(
            config.get(format!("CycleGroup{number}ForwardHotkeys")),
        ));
        let backward = claim(hotkey(
            config.get(format!("CycleGroup{number}BackwardHotkeys")),
        ));
        out.groups.push(CycleGroup {
            number,
            forward,
            backward,
            members,
            skipped,
        });
    }
    out
}

// ---- Small helpers ---------------------------------------------------------------------------

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn base64_encode(data: &[u8]) -> String {
    const CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(CHARS[(n >> 18 & 63) as usize] as char);
        out.push(CHARS[(n >> 12 & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            CHARS[(n >> 6 & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            CHARS[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_safe_and_stable() {
        assert_eq!(label_for("Luigi Squirrel"), "preview-Luigi_20_Squirrel");
        assert_eq!(label_for("Déjà'Vu 2"), "preview-D_e9_j_e0__27_Vu_20_2");
        assert_ne!(label_for("MyThai"), label_for("My-Thai"));
    }

    #[test]
    fn base64_matches_known_values() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"M"), "TQ==");
        assert_eq!(base64_encode(b"Ma"), "TWE=");
        assert_eq!(base64_encode(b"Man"), "TWFu");
        assert_eq!(base64_encode(b"EVE"), "RVZF");
    }

    #[test]
    fn urlencodes_names() {
        assert_eq!(urlencode("Luigi Squirrel"), "Luigi%20Squirrel");
        assert_eq!(urlencode("A-b_c.d~e"), "A-b_c.d~e");
    }

    #[test]
    fn old_layout_files_still_load() {
        let layout: Layout =
            serde_json::from_str(r#"{"clients":{"Tsawind":{"x":10,"y":20}}}"#).unwrap();
        let prefs = &layout.clients["Tsawind"];
        assert!(prefs.enabled);
        assert!(!prefs.click_through);
        assert_eq!(prefs.opacity, 1.0);
        assert_eq!((prefs.x, prefs.y), (Some(10), Some(20)));
        assert_eq!(layout.opacity, 1.0);
    }

    #[test]
    fn reads_character_names_from_eveo_titles() {
        assert_eq!(character_of("EVE - !Tsawind").as_deref(), Some("Tsawind"));
        assert_eq!(
            character_of("EVE - The NocnitsaZ").as_deref(),
            Some("The NocnitsaZ")
        );
        assert_eq!(character_of("EVE"), None);
        assert_eq!(character_of("EVE - Example Toon 1"), None);
        assert_eq!(character_of("EVE - cycle group 4"), None);
    }

    #[test]
    fn imports_spots_and_cycle_groups() {
        let config = serde_json::json!({
            "ThumbnailSize": "100, 50",
            "PerClientThumbnailSize": { "EVE - Example Toon 1": "200, 200", "EVE - Tsawind": "300, 160" },
            "FlatLayout": { "EVE - Tsawind": "1211, 1368", "EVE - LuigiSquirrel": "1311, 1767", "EVE": "1411, 1667" },
            "LoginThumbnailLocation": "900, 1100",
            "CycleGroup1ForwardHotkeys": ["F15", "Control+F15"],
            "CycleGroup1BackwardHotkeys": ["", "Control+"],
            "CycleGroup1ClientsOrder": { "EVE": 1 },
            "CycleGroup3ForwardHotkeys": ["F13"],
            "CycleGroup3BackwardHotkeys": [""],
            "CycleGroup3ClientsOrder": { "EVE - !Tsawind": 1, "EVE - !LuigiSquirrel": 10, "EVE - Darkness Holder": 2, "EVE - Tsawind": 1 }
        });
        let import = parse_eveo(&config);
        assert_eq!(
            import.spots,
            vec![
                Spot {
                    name: "Login 1".into(),
                    x: 900,
                    y: 1100,
                    w: 100,
                    h: 50
                },
                Spot {
                    name: "LuigiSquirrel".into(),
                    x: 1311,
                    y: 1767,
                    w: 100,
                    h: 50
                },
                Spot {
                    name: "Tsawind".into(),
                    x: 1211,
                    y: 1368,
                    w: 300,
                    h: 160
                },
            ]
        );
        // Group 1's bare "EVE" entry is the login screens, cycled with F15.
        assert_eq!(import.groups.len(), 2);
        assert_eq!(import.groups[0].members, vec![crate::cycle::LOGIN_SCREENS]);
        assert_eq!(import.groups[0].forward.as_deref(), Some("F15"));
        let group = &import.groups[1];
        assert_eq!(group.number, 3);
        assert_eq!(group.forward.as_deref(), Some("F13"));
        assert_eq!(group.backward, None);
        assert_eq!(
            group.members,
            vec!["Tsawind", "Darkness Holder", "LuigiSquirrel"]
        );
        // "!LuigiSquirrel" only: off. "!Tsawind" also listed plainly: on.
        assert_eq!(group.skipped, vec!["LuigiSquirrel"]);
    }

    #[test]
    fn reads_size_pairs() {
        assert_eq!(pair("1311, 1767"), Some((1311, 1767)));
        assert_eq!(pair("-7,0"), Some((-7, 0)));
        assert_eq!(pair("nope"), None);
        assert_eq!(pair("1,2,3"), None);
    }
}

#[cfg(test)]
mod snap_tests {
    use super::snap_rect;

    #[test]
    fn rounds_to_the_grid() {
        assert_eq!(snap_rect((13, 27, 318, 203), &[], 10, 12), (10, 30, 320, 200));
    }

    #[test]
    fn lines_up_with_a_neighbour() {
        // Right next to one at x 0..320: its left edge pulls flush to 320.
        assert_eq!(snap_rect((326, 4, 320, 200), &[(0, 0, 320, 200)], 1, 12), (320, 0, 320, 200));
    }

    #[test]
    fn grid_off_leaves_it() {
        assert_eq!(snap_rect((13, 27, 318, 203), &[], 0, 0), (13, 27, 318, 203));
    }
}
