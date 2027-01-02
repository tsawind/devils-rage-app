//! Devil's Peepshow (22 Nov; was "Client Tools", 20 Nov): its own program with what you need to
//! fly: previews, client bars and window modes, client window spots, the cycle hotkeys and
//! Setups. No mapper, no SeAT, nothing that leaves this PC, so it keeps working when the Devils
//! app, SeAT, the mapper or an EVE patch breaks something, and anyone can use it.
//!
//! It's the same code as the app (this library), started with Peepshow's own identifier, so it
//! has its own settings folders. It reads what the app knows (SeAT groups and accounts, this
//! PC's group keys, incognito characters) from the app's folder (shared.rs) and asks the app
//! for cameras, pop-outs and the app's pages through the mailbox (mailbox.rs). The Devils app
//! starts Peepshow when it opens and leaves the previews, bars and hotkeys to it.

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

/// Peepshow's program name (its own installer puts it in its own folder).
pub const EXE: &str = "devils-peepshow.exe";
/// The second program as dev.227–249 installed it next to the app (closed when found).
pub const OLD_EXES: [&str; 2] = ["devils-rage-client-tools.exe", "Devils Rage Client Tools.exe"];
/// The app's own program name (installed as devils-rage-app.exe).
pub const APP_EXE: &str = "devils-rage-app.exe";
/// Peepshow's main window.
pub const WINDOW: &str = "peepshow";

/// The Devils app started Peepshow (or found it running) and left it the previews, bars,
/// spots and hotkeys.
static OWNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn peepshow_owns() -> bool {
    OWNED.load(std::sync::atomic::Ordering::SeqCst)
}

static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// This process is Devil's Peepshow (set before it starts).
pub fn set_on() {
    ON.store(true, std::sync::atomic::Ordering::SeqCst);
}

pub fn on() -> bool {
    ON.load(std::sync::atomic::Ordering::SeqCst)
}

/// 21 Nov: one copy of each program at a time. Two copies of the app (or the app and Client
/// Tools) each draw their own client bars and keep stacking them just above the client, so the
/// bars flip back and forth. Each program holds a named lock while it runs.
pub const APP_LOCK: &str = "DevilsRageApp";
pub const PEEPSHOW_LOCK: &str = "DevilsPeepshow";
/// The old Client Tools' lock (dev.227–249).
pub const OLD_TOOLS_LOCK: &str = "DevilsRageClientTools";

/// Take this program's lock for as long as it runs. False: another copy already holds it.
#[cfg(windows)]
pub fn claim(lock: &str) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name: Vec<u16> = format!("Local\\{lock}").encode_utf16().chain([0]).collect();
    // SAFETY: a named mutex; the handle is kept (never closed) while this program runs.
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            return true;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(handle);
            return false;
        }
    }
    true
}

#[cfg(not(windows))]
pub fn claim(_lock: &str) -> bool {
    true
}

/// Whether another program holds this lock right now.
#[cfg(windows)]
pub fn held(lock: &str) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    let name: Vec<u16> = format!("Local\\{lock}").encode_utf16().chain([0]).collect();
    // SAFETY: opens (and closes again) a named mutex, only to see that it exists.
    unsafe {
        let handle = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr());
        if handle.is_null() {
            return false;
        }
        CloseHandle(handle);
    }
    true
}

#[cfg(not(windows))]
pub fn held(_lock: &str) -> bool {
    false
}

/// A second copy of the app was started: bring the running one's window forward instead.
#[cfg(windows)]
pub fn show_running_app() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId, SetForegroundWindow, ShowWindow, SW_RESTORE};
    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> i32 {
        let mut buf = [0u16; 128];
        // SAFETY: reads a window's title into our buffer.
        let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        let mut pid = 0u32;
        // SAFETY: the window's process id.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if title.starts_with("Devil's Rage — ") && pid != std::process::id() {
            // SAFETY: restore and focus the running app's main window.
            unsafe {
                ShowWindow(hwnd, SW_RESTORE);
                SetForegroundWindow(hwnd);
            }
            return 0;
        }
        1
    }
    // SAFETY: walks the top-level windows with the callback above.
    unsafe { EnumWindows(Some(each), 0) };
}

#[cfg(not(windows))]
pub fn show_running_app() {}

/// Whether a program with this file name is running (other than this process).
#[cfg(windows)]
fn running(exe: &str) -> bool {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let me = std::process::id().to_string();
    std::process::Command::new("tasklist")
        .raw_arg(format!("/FO CSV /NH /FI \"IMAGENAME eq {exe}\""))
        .creation_flags(NO_WINDOW)
        .output()
        .map(|out| others_in_tasklist(&String::from_utf8_lossy(&out.stdout), exe, &me))
        .unwrap_or(false)
}

/// Whether `tasklist /FO CSV /NH` output lists `exe` with a process id other than `me`.
#[cfg_attr(not(windows), allow(dead_code))]
fn others_in_tasklist(output: &str, exe: &str, me: &str) -> bool {
    let start = format!("\"{}\"", exe.to_lowercase());
    output
        .lines()
        .filter(|line| line.to_lowercase().starts_with(&start))
        .any(|line| line.split(',').nth(1).map(|pid| pid.trim_matches('"')) != Some(me))
}

#[cfg(not(windows))]
fn running(_exe: &str) -> bool {
    false
}

/// Close the old Client Tools (dev.227–249) if it's still open: Peepshow replaces it.
pub fn close_old_client_tools() {
    #[cfg(windows)]
    std::thread::spawn(|| {
        use std::os::windows::process::CommandExt;
        if held(OLD_TOOLS_LOCK) || OLD_EXES.iter().any(|exe| running(exe)) {
            for exe in OLD_EXES {
                let _ = std::process::Command::new("taskkill").raw_arg(format!("/IM \"{exe}\" /F")).creation_flags(0x0800_0000).status();
            }
            log::info!("closed the old Client Tools: Devil's Peepshow replaces it");
        }
    });
}

/// The Devils app is starting: start Peepshow (unless it's running already) and leave it the
/// previews, bars, spots and hotkeys. False: Peepshow isn't installed, the app does them itself.
pub fn start_peepshow() -> bool {
    crate::clientbar::start_frame_guard();
    if held(PEEPSHOW_LOCK) {
        OWNED.store(true, std::sync::atomic::Ordering::SeqCst);
        log::info!("Devil's Peepshow is running: it shows the previews, bars and hotkeys");
        return true;
    }
    let Some(exe) = crate::shared::find_exe(true) else {
        log::info!("Devil's Peepshow isn't installed: the app shows the previews, bars and hotkeys itself");
        return false;
    };
    OWNED.store(true, std::sync::atomic::Ordering::SeqCst);
    // A few seconds in: the app's own window loads first (two programs starting WebView2 at the
    // same moment is one guess for the black window Tsa saw, 22 Nov).
    std::thread::spawn(move || {
        // 19 Dec: started with Windows, Peepshow's own "Start with Windows" may be starting it
        // too (slowly, at sign-in): wait up to 20 s for it before starting a copy.
        let waits = if crate::started_with_windows() { 20 } else { 3 };
        for _ in 0..waits {
            std::thread::sleep(std::time::Duration::from_secs(1));
            if held(PEEPSHOW_LOCK) {
                return;
            }
        }
        match spawn_detached(&exe, &["--hidden"]) {
            Ok(()) => log::info!("started Devil's Peepshow ({}): it shows the previews, bars and hotkeys", exe.display()),
            Err(err) => log::warn!("couldn't start Devil's Peepshow ({}): {err}", exe.display()),
        }
    });
    true
}

/// Start the other program on its own: not a child that goes when this one closes (Tsa's
/// Peepshow went with the app twice, 22 Nov: likely Windows ending the app's job with it).
pub fn spawn_detached(exe: &std::path::Path, args: &[&str]) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        let first = std::process::Command::new(exe).args(args).creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB).spawn();
        if first.is_ok() {
            return Ok(());
        }
        // A job that doesn't allow breaking away: at least its own process group.
        std::process::Command::new(exe).args(args).creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP).spawn().map(|_| ())
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new(exe).args(args).spawn().map(|_| ())
    }
}

/// Home's Peepshow card: is it installed and running?
#[tauri::command]
pub fn peepshow_status() -> serde_json::Value {
    let installed = crate::shared::find_exe(true);
    serde_json::json!({
        "installed": installed.is_some(),
        "running": held(PEEPSHOW_LOCK),
        "owns": peepshow_owns(),
        "path": installed.map(|p| p.display().to_string()),
    })
}

/// 22 Nov (Tsa): closing the Devils app asks whether Devil's Peepshow should close too (it keeps
/// the previews, bars and hotkeys going on its own otherwise).
pub fn quit_app(app: &AppHandle) {
    if on() || !held(PEEPSHOW_LOCK) {
        app.exit(0);
        return;
    }
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    app.dialog()
        .message("Devil's Peepshow is still running: your client bars, previews, window spots and hotkeys.\n\nClose it too, or keep it running without the app?")
        .title("Closing Devil's Rage")
        .kind(MessageDialogKind::Info)
        .buttons(MessageDialogButtons::OkCancelCustom("Close Peepshow too".into(), "Keep Peepshow running".into()))
        .show(|close_both| {
            if close_both {
                crate::mailbox::send(crate::mailbox::To::Peepshow, serde_json::json!({ "do": "quit" }));
            }
            log::info!("closing the app ({})", if close_both { "Peepshow too" } else { "Peepshow keeps running" });
            if let Some(app) = crate::mainthread::app() {
                app.exit(0);
            }
        });
}

/// Peepshow's window: is the Devils app on this PC (its button shows only then)?
#[tauri::command]
pub fn peepshow_app_installed() -> bool {
    crate::shared::find_exe(false).is_some()
}

/// The app's "Open Devil's Peepshow": bring its window up (start it first if needed).
#[tauri::command]
pub fn open_peepshow(page: Option<String>) -> Result<String, String> {
    let page = page.filter(|p| ["peepshow.html", "previews.html", "setups.html", "same.html", "launch.html", "link.html"].contains(&p.as_str()));
    if held(PEEPSHOW_LOCK) {
        crate::mailbox::send(crate::mailbox::To::Peepshow, serde_json::json!({ "do": "show", "page": page }));
        return Ok("Opened Devil's Peepshow.".into());
    }
    let exe = crate::shared::find_exe(true).ok_or("Devil's Peepshow isn't installed. Reinstall the Devils Rage app (it brings Peepshow along).")?;
    spawn_detached(&exe, &[]).map_err(|e| format!("Couldn't start Devil's Peepshow: {e}"))?;
    OWNED.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Some(page) = page {
        // Its window opens by itself; the page follows once it's listening.
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(3));
            crate::mailbox::send(crate::mailbox::To::Peepshow, serde_json::json!({ "do": "show", "page": page }));
        });
    }
    Ok("Started Devil's Peepshow.".into())
}

/// The Devils app's side of the mailbox: Peepshow asks for cameras, pop-outs and its pages.
pub fn app_message(_app: &AppHandle, message: serde_json::Value) {
    let what = message.get("do").and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
    let text = |key: &str| message.get(key).and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
    match what.as_str() {
        // 6 Dec: the Launch groups page in Peepshow saves to Your accounts through the app (it holds
        // the SeAT sign-in); the page picks the new list up from the shared files.
        "seat-group-members" => {
            let name = text("name");
            let ids = |key: &str| message.get(key).and_then(serde_json::Value::as_array).map(|a| a.iter().filter_map(serde_json::Value::as_u64).collect::<Vec<u64>>()).unwrap_or_default();
            let (chars, logins) = (ids("character_ids"), ids("login_account_ids"));
            crate::mainthread::run(move |app| {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    match crate::groupsetup::seat_group_set_members(app, name, chars, logins).await {
                        Ok(said) => log::info!("from Peepshow: {said}"),
                        Err(err) => log::warn!("group members from Peepshow: {err}"),
                    }
                });
            });
        }
        "seat-group-edit" => {
            let id = message.get("id").and_then(serde_json::Value::as_u64).unwrap_or(0);
            let action = text("action");
            let name = message.get("name").and_then(serde_json::Value::as_str).map(str::to_string);
            crate::mainthread::run(move |app| {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    match crate::groupsetup::seat_group_edit(app, id, action, name).await {
                        Ok(said) => log::info!("from Peepshow: {said}"),
                        Err(err) => log::warn!("group change from Peepshow: {err}"),
                    }
                });
            });
        }
        "seat-refresh" => {
            crate::mainthread::run(|app| {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(err) = crate::launch::seat_refresh(app).await {
                        log::warn!("Your accounts refresh from Peepshow: {err}");
                    }
                });
            });
        }
        // 28 Dec: Peepshow's watching saw something: into the Share a camera page.
        "watch-event" => crate::nativewatch::deliver(&text("event"), message.get("detail").unwrap_or(&serde_json::Value::Null)),
        "camera" => {
            let (name, on) = (text("name"), message.get("on").and_then(serde_json::Value::as_bool).unwrap_or(true));
            crate::mainthread::run(move |app| {
                if let Err(err) = crate::clientbar::clientbar_camera(app.clone(), name, on) {
                    log::warn!("camera from Peepshow: {err}");
                }
            });
        }
        "share-show" => {
            crate::mainthread::run(|app| {
                if let Err(err) = crate::clientbar::clientbar_share_show(app.clone()) {
                    log::warn!("Share a camera from Peepshow: {err}");
                }
            });
        }
        "boxes" => {
            let name = text("name");
            crate::mainthread::run(move |app| {
                if let Err(err) = crate::clientbar::clientbar_boxes(app.clone(), name) {
                    log::warn!("boxes from Peepshow: {err}");
                }
            });
        }
        "watch" => {
            let name = text("name");
            let at = |k: &str| message.get(k).and_then(serde_json::Value::as_i64).map(|v| v as i32);
            let (x, y) = (at("x"), at("y"));
            crate::mainthread::run(move |app| {
                if let Err(err) = crate::clientbar::clientbar_watch(app.clone(), name, x, y) {
                    log::warn!("watch from Peepshow: {err}");
                }
            });
        }
        "popout" => {
            let (name, id) = (text("name"), message.get("id").and_then(serde_json::Value::as_i64).unwrap_or(0));
            crate::mainthread::run(move |app| {
                if let Err(err) = crate::clientbar::clientbar_popout(app.clone(), id, name) {
                    log::warn!("pop-out from Peepshow: {err}");
                }
            });
        }
        "page" => {
            let page = text("page");
            crate::mainthread::run(move |app| {
                let _ = crate::clientbar::clientbar_open_page(app.clone(), page);
            });
        }
        "show" => {
            crate::mainthread::run(|app| {
                if let Some(window) = app.get_window(crate::MAIN_WINDOW) {
                    let _ = window.show();
                    let _ = window.unminimize();
                    let _ = window.set_focus();
                }
            });
        }
        other => log::info!("unknown message for the app: {other}"),
    }
}

/// Peepshow's side of the mailbox.
fn peepshow_message(_app: &AppHandle, message: serde_json::Value) {
    let what = message.get("do").and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
    match what.as_str() {
        "show" => open_window(message.get("page").and_then(serde_json::Value::as_str).map(str::to_string)),
        "pause_hotkeys" => {
            crate::mainthread::run(|app| crate::launch::pause_cycle_hotkeys(app.clone()));
        }
        "resume_hotkeys" => {
            crate::mainthread::run(|app| crate::launch::resume_cycle_hotkeys(app.clone()));
        }
        // 28 Dec: the cameras' triggers and clips run here (nativewatch.rs).
        "native-watch" => crate::nativewatch::asked(message.get("list").cloned().unwrap_or_default()),
        "watch-clip" => {
            let text = |k: &str| message.get(k).and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
            let id: String = text("id").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(60).collect();
            crate::nativewatch::cut(&text("name"), &id, message.get("ago").and_then(serde_json::Value::as_u64).unwrap_or(0));
        }
        "camera-state" => {
            let names: Vec<String> = message.get("names").and_then(serde_json::Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
            crate::clientbar::set_camera_on(names);
        }
        // 19 Dec: the hole watch saw something on a client: keep its instant replay (replay.rs).
        "replay-save" => {
            if let Some(name) = message.get("name").and_then(serde_json::Value::as_str) {
                crate::replay::save_after_event(name.to_string());
            }
        }
        "open_previews" => {
            crate::mainthread::run(|app| {
                let _ = crate::previews::open_previews(app.clone());
            });
        }
        "quit" => {
            log::info!("the Devils app is closing and asked Peepshow to close too");
            crate::mainthread::run(|app| app.exit(0));
        }
        other => log::info!("unknown message for Peepshow: {other}"),
    }
}

/// 1 Jan: another PC wants to pair: its digits are on the Other PCs page.
pub fn open_link_page() {
    std::thread::spawn(|| open_window(Some("link.html".into())));
}

/// Peepshow's own window (peepshow.html, or `page`): shown, or built (call from a thread of its
/// own: building a window inside main-thread work can lock up on Windows).
pub fn open_window(page: Option<String>) {
    let Some(app) = crate::mainthread::app() else { return };
    let page = page.unwrap_or_else(|| "peepshow.html".into());
    let shown = crate::mainthread::run({
        let page = page.clone();
        move |app| {
            let Some(window) = app.get_webview_window(WINDOW) else { return false };
            let _ = window.eval(format!("location.href = {};", serde_json::Value::String(page)));
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
            true
        }
    });
    if shown == Some(true) {
        return;
    }
    let spot = spot::load(app);
    let built = WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::App(page.into()))
        .title("Devil's Peepshow")
        .inner_size(860.0, 720.0)
        .min_inner_size(620.0, 480.0)
        .visible(spot.is_none())
        .initialization_script("window.__PEEPSHOW__ = true;")
        .disable_drag_drop_handler()
        .build();
    match built {
        Ok(window) => {
            if let Some(spot) = spot {
                spot::put(&window, spot);
                let _ = window.show();
                let _ = window.set_focus();
            }
            let handle = window.clone();
            window.on_window_event(move |event| {
                if matches!(event, tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_) | tauri::WindowEvent::CloseRequested { .. }) {
                    spot::remember(&handle);
                }
            });
        }
        Err(err) => log::warn!("couldn't open Peepshow's window: {err}"),
    }
}

/// 28 Nov: Peepshow's own window opens where it was last closed, at the same size
/// (peepshow-window.json in Peepshow's settings folder). A spot that's no longer on any screen
/// is ignored.
mod spot {
    use serde::{Deserialize, Serialize};
    use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

    const FILE: &str = "peepshow-window.json";

    #[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
    pub struct Spot {
        pub x: i32,
        pub y: i32,
        pub width: u32,
        pub height: u32,
    }

    fn path(app: &AppHandle) -> Option<std::path::PathBuf> {
        app.path().app_config_dir().ok().map(|d| d.join(FILE))
    }

    pub fn load(app: &AppHandle) -> Option<Spot> {
        let text = std::fs::read_to_string(path(app)?).ok()?;
        let spot: Spot = serde_json::from_str(&text).ok()?;
        let screens: Vec<(i32, i32, i32, i32)> = app
            .available_monitors()
            .ok()?
            .iter()
            .map(|m| (m.position().x, m.position().y, m.size().width as i32, m.size().height as i32))
            .collect();
        on_a_screen(spot, &screens).then_some(spot)
    }

    /// Its title bar (the top 40 px, at least 120 px of it) is on one of the screens.
    pub fn on_a_screen(spot: Spot, screens: &[(i32, i32, i32, i32)]) -> bool {
        if spot.width < 200 || spot.height < 150 {
            return false;
        }
        screens.iter().any(|&(x, y, w, h)| {
            let left = spot.x.max(x);
            let right = (spot.x + spot.width as i32).min(x + w);
            right - left >= 120 && spot.y >= y && spot.y + 40 <= y + h
        })
    }

    pub fn put(window: &WebviewWindow, spot: Spot) {
        let _ = window.set_size(PhysicalSize::new(spot.width, spot.height));
        let _ = window.set_position(PhysicalPosition::new(spot.x, spot.y));
    }

    pub fn remember(window: &WebviewWindow) {
        if window.is_minimized().unwrap_or(false) || window.is_maximized().unwrap_or(false) {
            return;
        }
        let (Ok(at), Ok(size)) = (window.outer_position(), window.inner_size()) else { return };
        let spot = Spot { x: at.x, y: at.y, width: size.width, height: size.height };
        // Minimized windows report -32000; never keep that.
        if spot.x <= -30000 || spot.y <= -30000 {
            return;
        }
        let Some(file) = path(window.app_handle()) else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = crate::safefile::save(file, serde_json::to_string(&spot).unwrap_or_default());
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn spot_must_be_on_a_screen() {
            let screens = [(0, 0, 1920, 1080), (1920, 0, 2560, 1440)];
            let at = |x, y| Spot { x, y, width: 860, height: 720 };
            assert!(on_a_screen(at(100, 100), &screens));
            assert!(on_a_screen(at(2500, 200), &screens));
            assert!(!on_a_screen(at(5000, 100), &screens));
            assert!(!on_a_screen(at(100, -500), &screens));
            assert!(!on_a_screen(Spot { x: 10, y: 10, width: 50, height: 50 }, &screens));
        }
    }
}

/// Start Devil's Peepshow: previews, bars, spots, hotkeys, its tray icon and window.
pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    log::info!("Devil's Peepshow {} starting", app.package_info().version);
    wait_for_old_copy();
    if !claim(PEEPSHOW_LOCK) {
        // Already running: bring its window up instead. 19 Dec (Maggie: Peepshow started twice at
        // sign-in, its own "Start with Windows" and the Devils app's): a quiet start (from the
        // Devils app, or with Windows) closes without showing anything.
        let quiet = std::env::args().any(|a| a == "--hidden") || crate::started_with_windows();
        log::info!("Devil's Peepshow is already running: this copy {}closes", if quiet { "quietly " } else { "shows its window and " });
        if !quiet {
            crate::mailbox::send(crate::mailbox::To::Peepshow, serde_json::json!({ "do": "show" }));
        }
        app.exit(0);
        return Ok(());
    }
    close_old_client_tools();
    stay_quick();
    crate::shared::note_own_exe(true);
    crate::shared::copy_app_settings_once(app);
    crate::incognito::load(app);
    crate::launch::load_account_logins(app);
    #[cfg(desktop)]
    crate::launch::register_cycle_hotkeys(app);
    crate::previews::start_watch(app.clone());
    crate::lastlogin::start();
    crate::clientbar::start(app.clone());
    watch_for_freeze();
    tray(app)?;
    crate::mailbox::start(crate::mailbox::To::Peepshow, peepshow_message);
    follow_app_files();
    // 1 Jan: your other PCs (off until switched on).
    crate::link::start(app);
    let _ = crate::previews::open_previews(app.clone());
    // "--hidden": the Devils app started it (it runs alongside, in the tray). Started with
    // Windows: in the tray too unless Settings → Start minimized is off (17 Dec).
    let hidden = std::env::args().any(|a| a == "--hidden") || (crate::started_with_windows() && crate::settings::load(app).start_minimized());
    if !hidden {
        std::thread::spawn(|| open_window(None));
    }
    crate::refresh_autostart(app);
    #[cfg(desktop)]
    crate::updates::start(app.clone());
    Ok(())
}

/// 31 Dec (29 Dec's freeze: bars, previews and pedal all stopped, the bars still lying over the
/// clients' tops): a Peepshow whose windows haven't answered for about 20 s closes itself, which
/// frees everything under its bars at once, and starts again.
const FREEZE_LOOK: std::time::Duration = std::time::Duration::from_secs(2);
const FREEZE_LOOKS: u32 = 8;

/// How many looks in a row it hasn't answered, and whether that's a freeze. `answers`: only asked
/// once the looks are used up.
fn freeze_step(count: u32, hung: bool, answers: impl FnOnce() -> bool) -> (u32, bool) {
    if !hung {
        return (0, false);
    }
    if count + 1 < FREEZE_LOOKS {
        return (count + 1, false);
    }
    if answers() {
        (0, false)
    } else {
        (count + 1, true)
    }
}

#[cfg(windows)]
fn watch_for_freeze() {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    use windows_sys::Win32::UI::WindowsAndMessaging::IsHungAppWindow;
    let _ = std::thread::Builder::new().name("freeze-watch".into()).spawn(|| {
        let started = std::time::Instant::now();
        let mut count = 0;
        loop {
            std::thread::sleep(FREEZE_LOOK);
            // SAFETY: a plain question about our own window. A menu or dialog of ours that's open
            // still answers; only a main thread that's really stuck doesn't.
            let hung = crate::nativebar::any_window().is_some_and(|h| unsafe { IsHungAppWindow(h as _) } != 0);
            let (next, frozen) = freeze_step(count, hung, || crate::mainthread::run(|_| ()).is_some());
            count = next;
            if !frozen {
                continue;
            }
            // On its own thread: the log may be stuck too.
            let again = started.elapsed() > std::time::Duration::from_secs(120);
            std::thread::spawn(move || {
                log::error!("Peepshow stopped answering: closing it{}", if again { " and starting it again" } else { "" });
                log::logger().flush();
            });
            std::thread::sleep(std::time::Duration::from_millis(500));
            if again {
                if let Ok(exe) = std::env::current_exe() {
                    let _ = spawn_detached(&exe, &["--hidden", "--after", &std::process::id().to_string()]);
                }
            }
            // SAFETY: ends this program; its own way of closing needs the thread that's stuck.
            unsafe { TerminateProcess(GetCurrentProcess(), 3) };
        }
    });
}

#[cfg(not(windows))]
fn watch_for_freeze() {}

/// Started by a Peepshow that froze ("--after <its process number>"): wait until that one is gone.
fn wait_for_old_copy() {
    let args: Vec<String> = std::env::args().collect();
    let Some(pid) = args.iter().position(|a| a == "--after").and_then(|i| args.get(i + 1)).and_then(|p| p.parse::<u32>().ok()) else { return };
    log::info!("started again after a freeze: waiting for the old copy ({pid})");
    for _ in 0..60 {
        if !held(PEEPSHOW_LOCK) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// 29 Dec (Tsa: "pedal feels a little squishy, I know I am out of ram and CPU"): this program's
/// main thread (it answers the pedal) goes before the clients when the CPU is full, and Windows
/// keeps this program's own 48 MB in memory when that is full.
#[cfg(windows)]
fn stay_quick() {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
    #[link(name = "kernel32")]
    extern "system" {
        fn SetProcessWorkingSetSizeEx(process: *mut std::ffi::c_void, min: usize, max: usize, flags: u32) -> i32;
    }
    const KEEP_MIN: u32 = 1;
    const NO_MAX: u32 = 8;
    // SAFETY: our own process and thread only; a refusal changes nothing.
    let (thread, memory) = unsafe { (SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) != 0, SetProcessWorkingSetSizeEx(GetCurrentProcess(), 48 << 20, 512 << 20, KEEP_MIN | NO_MAX) != 0) };
    log::info!("quick pedal: main thread first {}, own memory kept {}", if thread { "yes" } else { "no" }, if memory { "yes" } else { "no" });
}

#[cfg(not(windows))]
fn stay_quick() {}

/// The app's pages change its group keys, launch groups, accounts and incognito characters:
/// reload them here when their files change (every 2 s). 7 Dec: by content, and only what each
/// changed file feeds (a launch rewrites pc-account-info.json per client; that one only reloads
/// the accounts, not the pedal keys).
fn follow_app_files() {
    std::thread::spawn(|| {
        let mut last: Option<Vec<u64>> = None;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let Some(app) = crate::mainthread::app() else { continue };
            let now = crate::shared::followed_fingerprints(app);
            if let Some(before) = last.as_ref() {
                let changed = crate::shared::changed_files(before, &now);
                if !changed.is_empty() {
                    log::info!("the Devils app changed {}: reloading what they feed", changed.join(", "));
                    let incognito = changed.iter().any(|f| matches!(*f, "incognito.json" | "seat-groups.json" | "pc-accounts.json" | "your-accounts.json"));
                    let accounts = changed.iter().any(|f| matches!(*f, "pc-account-info.json" | "pc-accounts.json" | "seat-groups.json" | "your-accounts.json"));
                    let keys = changed.iter().any(|f| !matches!(*f, "incognito.json" | "pc-accounts.json" | "pc-account-info.json" | "home-launch.json" | "square-order.json" | "square-hide.json" | "square-show.json"));
                    crate::mainthread::run(move |app| {
                        if incognito {
                            crate::incognito::load(app);
                        }
                        if accounts {
                            crate::launch::load_account_logins(app);
                        }
                        #[cfg(desktop)]
                        if keys {
                            crate::launch::register_cycle_hotkeys(app);
                        }
                    });
                }
            }
            last = Some(now);
            #[cfg(desktop)]
            crate::launch::keep_pedal_ready(app);
        }
    });
}

fn tray(app: &AppHandle) -> tauri::Result<()> {
    let window = MenuItem::with_id(app, "window", "Open Devil's Peepshow", true, None::<&str>)?;
    let open = MenuItem::with_id(app, "open-previews", "Open previews", true, None::<&str>)?;
    let close = MenuItem::with_id(app, "close-previews", "Close previews", true, None::<&str>)?;
    let edit = MenuItem::with_id(app, "edit-previews", "Move / resize previews", true, None::<&str>)?;
    let done = MenuItem::with_id(app, "done-previews", "Lock previews in place", true, None::<&str>)?;
    let place = MenuItem::with_id(app, "place-clients", "Put EVE windows back", true, None::<&str>)?;
    let full = MenuItem::with_id(app, "full-app", "Open the Devils Rage app", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Devil's Peepshow", true, None::<&str>)?;
    let line = PredefinedMenuItem::separator(app)?;
    let line2 = PredefinedMenuItem::separator(app)?;
    let line3 = PredefinedMenuItem::separator(app)?;
    let mut items: Vec<&dyn tauri::menu::IsMenuItem<tauri::Wry>> = vec![&window, &line, &open, &close, &edit, &done, &place, &line2];
    // The Devils app is the corp's: only offered where it's installed.
    let has_app = crate::shared::find_exe(false).is_some();
    if has_app {
        items.push(&full);
    }
    items.push(&line3);
    items.push(&quit);
    let menu = Menu::with_items(app, &items)?;
    let mut builder = TrayIconBuilder::with_id("devils-peepshow")
        .tooltip("Devil's Peepshow (previews, client bars, hotkeys)")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|_tray, event| {
            if let tauri::tray::TrayIconEvent::Click { button: tauri::tray::MouseButton::Left, button_state: tauri::tray::MouseButtonState::Up, .. } = event {
                std::thread::spawn(|| open_window(None));
            }
        })
        .on_menu_event(|app, event| match event.id.as_ref() {
            "window" => {
                std::thread::spawn(|| open_window(None));
            }
            "open-previews" => {
                let _ = crate::previews::open_previews(app.clone());
            }
            "close-previews" => crate::previews::close_previews(app.clone()),
            "edit-previews" => {
                let _ = crate::previews::set_preview_edit(app.clone(), true);
            }
            "done-previews" => {
                let _ = crate::previews::set_preview_edit(app.clone(), false);
            }
            "place-clients" => {
                let _ = crate::clientwindows::client_windows_place(app.clone());
            }
            "full-app" => open_full_app(app),
            "quit" => app.exit(0),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// Start the Devils app (or bring it forward if it's open).
#[tauri::command]
pub fn open_devils_app(app: AppHandle) -> Result<String, String> {
    if held(APP_LOCK) {
        crate::mailbox::send(crate::mailbox::To::App, serde_json::json!({ "do": "show" }));
        return Ok("Opened the Devils Rage app.".into());
    }
    let exe = crate::shared::find_exe(false).ok_or("The Devils Rage app isn't installed on this PC.")?;
    let _ = app;
    spawn_detached(&exe, &[]).map_err(|e| format!("Couldn't start the app: {e}"))?;
    Ok("Starting the Devils Rage app…".into())
}

fn open_full_app(app: &AppHandle) {
    if let Err(err) = open_devils_app(app.clone()) {
        log::warn!("{err}");
        use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
        app.dialog().message(err).kind(MessageDialogKind::Error).show(|_| {});
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_long_silence_counts_as_a_freeze() {
        let mut count = 0;
        for _ in 0..FREEZE_LOOKS - 1 {
            let (next, frozen) = freeze_step(count, true, || panic!("not asked yet"));
            assert!(!frozen);
            count = next;
        }
        // It answers after all: from the start again.
        assert_eq!(freeze_step(count, true, || true), (0, false));
        assert!(freeze_step(count, true, || false).1);
        // One look that's fine clears it.
        assert_eq!(freeze_step(count, false, || false), (0, false));
    }

    #[test]
    fn tasklist_shows_another_copy_but_not_this_one() {
        let out = "\"devils-rage-app.exe\",\"4412\",\"Console\",\"1\",\"210,112 K\"\r\n";
        assert!(others_in_tasklist(out, "devils-rage-app.exe", "999"));
        assert!(!others_in_tasklist(out, "devils-rage-app.exe", "4412"));
        assert!(!others_in_tasklist("INFO: No tasks are running which match the specified criteria.", "devils-rage-app.exe", "1"));
        assert!(others_in_tasklist("\"Devils Rage Client Tools.exe\",\"77\",\"Console\"", OLD_EXES[1], "1"));
        assert!(others_in_tasklist("\"devils-rage-client-tools.exe\",\"78\",\"Console\"", OLD_EXES[0], "1"));
        assert!(others_in_tasklist("\"devils-peepshow.exe\",\"79\",\"Console\"", EXE, "1"));
    }
}
