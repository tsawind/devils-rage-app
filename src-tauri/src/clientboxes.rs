//! 28 Dec (Tsa: no Share a camera screen): a client's camera boxes (its hole, overview, probe
//! scanner, local, what to black out) are drawn on the EVE client itself. This lays a see-through
//! window of ours over the client; EVE gets nothing from it. The boxes are kept by the mapper's
//! hidden camera page: it's asked for them, and gets each change back.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindowBuilder};

use crate::clientwindows::Spot;

pub const WINDOW: &str = "clientboxes";

/// The client the boxes are open on.
static OPEN: Mutex<Option<String>> = Mutex::new(None);
/// Each client's boxes, as the camera page last sent them.
static BOXES: Mutex<Option<HashMap<String, Value>>> = Mutex::new(None);
static ASKED: Mutex<Option<Instant>> = Mutex::new(None);

/// Where a small window of ours goes when it opens at (x, y): on the screen that point is on,
/// pulled back inside it. (28 Dec, Tsa: the 👁 list opened at the edge of the left screen ended
/// up on the main one, where most of it would have been.)
pub fn keep_on_screen_of(screens: &[Spot], x: i32, y: i32, w: i32, h: i32) -> (i32, i32) {
    let point = Spot { x, y, w: 1, h: 1 };
    let Some(screen) = crate::previewtools::monitor_of(screens, point).map(|i| screens[i]) else { return (x, y) };
    (x.min(screen.x + screen.w - w).max(screen.x), y.min(screen.y + screen.h - h).max(screen.y))
}

/// The camera page's answer: this client's boxes.
pub fn from_page(client: &str, list: Value) {
    if list.is_array() && crate::incognito::is_public_name(client) {
        BOXES.lock().unwrap().get_or_insert_with(HashMap::new).insert(client.to_string(), list);
    }
}

fn tell_page(app: &AppHandle, event: &str, detail: &Value) -> bool {
    let Some(page) = app.get_webview("cameras") else { return false };
    page.eval(format!("window.dispatchEvent(new CustomEvent('devils-rage-app:{event}', {{ detail: {detail} }}));")).is_ok()
}

fn put_over(window: &tauri::WebviewWindow, at: Spot) {
    let _ = window.set_position(PhysicalPosition::new(at.x, at.y));
    let _ = window.set_size(PhysicalSize::new(at.w as u32, at.h as u32));
}

/// Lays the boxes over this client (its window comes to the front first).
pub fn open(app: &AppHandle, name: &str) -> Result<String, String> {
    if !crate::incognito::is_public_name(name) {
        return Err(format!("{name} is incognito (not on your SeAT accounts or mapper login), so it isn't shared with the mapper's cameras."));
    }
    let handle = crate::clientbar::handle_of(name).ok_or("That client isn't open.")?;
    let at = crate::clientbar::picture_on_screen(handle).ok_or("Restore the client first (it's minimised).")?;
    crate::camera_share(app)?;
    // The page may have changed them since: ask again.
    if let Some(boxes) = BOXES.lock().unwrap().as_mut() {
        boxes.remove(name);
    }
    *ASKED.lock().unwrap() = None;
    *OPEN.lock().unwrap() = Some(name.to_string());
    crate::capture::focus_client(name);
    if let Some(window) = app.get_webview_window(WINDOW) {
        put_over(&window, at);
        let _ = window.eval("location.reload()");
        let _ = window.show();
        let _ = window.set_focus();
        return Ok("Drag the boxes on the client.".into());
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let built = WebviewWindowBuilder::new(&app, WINDOW, WebviewUrl::App("clientboxes.html".into()))
            .title("Devil's Rage · boxes")
            .decorations(false)
            .transparent(true)
            .always_on_top(true)
            .skip_taskbar(true)
            .shadow(false)
            .resizable(false)
            .visible(false)
            .build();
        match built {
            Ok(window) => {
                crate::clientbar::tool_window(&window);
                put_over(&window, at);
                // Onto a screen with another scale, Windows resizes it on the way: once more.
                put_over(&window, at);
                let _ = window.show();
                let _ = window.set_focus();
            }
            Err(err) => log::warn!("couldn't open the boxes on the client: {err}"),
        }
    });
    Ok("Drag the boxes on the client.".into())
}

/// What the layer shows: whose boxes, and the boxes once the camera page sent them (null: still
/// loading). Asked every half second: it also keeps the layer on its client, and closes it when
/// the client closes or is minimised.
#[tauri::command]
pub fn clientboxes_state(app: AppHandle) -> Value {
    let Some(name) = OPEN.lock().unwrap().clone() else { return Value::Null };
    let at = crate::clientbar::handle_of(&name).and_then(crate::clientbar::picture_on_screen);
    let Some(window) = app.get_webview_window(WINDOW) else { return Value::Null };
    let Some(at) = at else {
        clientboxes_close(app);
        return Value::Null;
    };
    let here = window.inner_position().ok().zip(window.inner_size().ok());
    if here.is_none_or(|(p, s)| (p.x, p.y, s.width as i32, s.height as i32) != (at.x, at.y, at.w, at.h)) {
        put_over(&window, at);
    }
    let boxes = BOXES.lock().unwrap().as_ref().and_then(|b| b.get(&name).cloned());
    if boxes.is_none() {
        let mut asked = ASKED.lock().unwrap();
        if asked.is_none_or(|t| t.elapsed() > Duration::from_millis(900)) {
            *asked = Some(Instant::now());
            tell_page(&app, "boxes-ask", &serde_json::json!({ "client": name }));
        }
    }
    serde_json::json!({ "name": name, "boxes": boxes })
}

#[tauri::command]
pub fn clientboxes_save(app: AppHandle, name: String, boxes: Value) -> Result<(), String> {
    if OPEN.lock().unwrap().as_deref() != Some(name.as_str()) || !boxes.is_array() {
        return Err("Those boxes aren't open any more.".into());
    }
    let sent = tell_page(&app, "boxes-set", &serde_json::json!({ "client": name, "boxes": boxes }));
    if !sent {
        return Err("The cameras stopped: close this and open it again.".into());
    }
    from_page(&name, boxes);
    Ok(())
}

#[tauri::command]
pub fn clientboxes_close(app: AppHandle) {
    let name = OPEN.lock().unwrap().take();
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.destroy();
    }
    if let Some(name) = name {
        crate::capture::focus_client(&name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: Spot = Spot { x: -2560, y: 0, w: 2560, h: 1400 };
    const MAIN: Spot = Spot { x: 0, y: 0, w: 3840, h: 2100 };

    #[test]
    fn the_watch_list_stays_on_the_clients_screen() {
        // Luigi's 👁 near the right edge of the left screen: most of the list would be on the main one.
        assert_eq!(keep_on_screen_of(&[LEFT, MAIN], -130, 30, 360, 480), (-360, 30));
        assert_eq!(keep_on_screen_of(&[MAIN, LEFT], -130, 30, 360, 480), (-360, 30));
    }

    #[test]
    fn it_opens_at_the_button_when_it_fits() {
        assert_eq!(keep_on_screen_of(&[LEFT, MAIN], 1000, 30, 360, 480), (1000, 30));
        assert_eq!(keep_on_screen_of(&[LEFT, MAIN], 1000, 1900, 360, 480), (1000, 1620));
        assert_eq!(keep_on_screen_of(&[], 1000, 1900, 360, 480), (1000, 1900));
    }
}
