//! The scanner pop-out window: the mapper's Patch 39 pop-out, drawn by the mapper
//! into an app window that sits on top of EVE, without a Windows title bar.
//! It reopens where (and as big as) it was last time, per pop-out: the main
//! window's pop-out and each extra character's pop-out keep their own spot.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use tauri::{
    webview::NewWindowFeatures, AppHandle, Manager, PhysicalPosition, PhysicalSize, Url,
    WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};

use crate::settings;

static NEXT: AtomicUsize = AtomicUsize::new(1);

/// (scanner window label, the window it was popped out from).
static PARENTS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Brings up the pop-out that `parent` popped out (asking for a character's
/// pop-out again shows the one already open).
pub fn focus_for(app: &AppHandle, parent: &str) {
    let scanners: Vec<String> = PARENTS
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, p)| p == parent)
        .map(|(s, _)| s.clone())
        .collect();
    for label in scanners {
        if let Some(window) = app.get_webview_window(&label) {
            wake(&window);
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
    }
}

/// Patch 51b: the characters whose pop-outs live in windows of their own (a character's hidden
/// host or own window), for the main page's character tabs. The main page's own pop-out it
/// knows about itself.
pub fn hosted_characters() -> Vec<i64> {
    let mut ids: Vec<i64> = PARENTS
        .lock()
        .unwrap()
        .iter()
        .filter_map(|(_, parent)| {
            parent
                .strip_prefix("pophost-")
                .or_else(|| parent.strip_prefix("solo-"))
                .and_then(|id| id.parse().ok())
        })
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Tells the main page which characters have a pop-out in a window of their own.
pub fn announce(app: &AppHandle) {
    let ids = serde_json::to_string(&hosted_characters()).unwrap_or_else(|_| "[]".into());
    if let Some(view) = crate::main_view(app) {
        let _ = view.eval(format!(
            "window.dispatchEvent(new CustomEvent('devils-rage-app:popouts', {{ detail: {{ characters: {ids} }} }}));"
        ));
    }
}

/// 31 Dec (Tsa: "shrunk down to just a taskbar, then maybe we have one on each client ... click
/// through ... a little hitbox, and a lock box"): what a pop-out is doing, by its window label.
#[derive(Debug, Clone, Default, PartialEq)]
struct Extra {
    /// Folded up into its top bar: its whole height, to go back to.
    folded: Option<u32>,
    /// Not moved or resized with the mouse.
    locked: bool,
    /// Clicks go through to EVE. `hitbox`: the part that still takes them.
    through: bool,
    hitbox: Option<Hitbox>,
    /// Whether it takes clicks right now (the mouse is over the hitbox).
    open: bool,
    /// Stuck to this character's client: (dx, dy) from the client's top-left.
    client: Option<String>,
    offset: Option<(i32, i32)>,
    /// Where the client was and where we put the pop-out last: anything else was you, dragging.
    seen_client: Option<(i32, i32)>,
    put: Option<(i32, i32)>,
    hidden: bool,
}

/// The clickable part of a click-through pop-out: from its top-right corner, in page pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Hitbox {
    right: f64,
    top: f64,
    w: f64,
    h: f64,
}

impl Hitbox {
    /// Whether a point on screen is on it: `window` = the pop-out's x, y and width.
    fn has(&self, window: (i32, i32, u32), scale: f64, at: (f64, f64)) -> bool {
        let right = window.0 as f64 + window.2 as f64 - self.right * scale;
        let top = window.1 as f64 + self.top * scale;
        at.0 >= right - self.w * scale && at.0 < right && at.1 >= top && at.1 < top + self.h * scale
    }
}

/// Where a stuck pop-out goes now: (its offset, a new place for it or None to leave it).
fn stick_step(offset: Option<(i32, i32)>, seen_client: Option<(i32, i32)>, put: Option<(i32, i32)>, client: (i32, i32), popout: (i32, i32), dragging: bool) -> (Option<(i32, i32)>, Option<(i32, i32)>) {
    if dragging {
        return (offset, None);
    }
    // First look, or you dragged it while its client stayed where it was: that's its place now.
    let here = Some((popout.0 - client.0, popout.1 - client.1));
    let offset = match offset {
        None => here,
        Some(_) if put.is_some() && put != Some(popout) && seen_client == Some(client) => here,
        kept => kept,
    };
    let to = offset.map(|(dx, dy)| (client.0 + dx, client.1 + dy));
    (offset, to.filter(|t| *t != popout))
}

static EXTRAS: Mutex<BTreeMap<String, Extra>> = Mutex::new(BTreeMap::new());

fn extra<T>(label: &str, f: impl FnOnce(&mut Extra) -> T) -> T {
    f(EXTRAS.lock().unwrap().entry(label.to_string()).or_default())
}

fn extra_of(label: &str) -> Extra {
    EXTRAS.lock().unwrap().get(label).cloned().unwrap_or_default()
}

/// Asked for from the mapper (its tab or pin): a click-through or hidden pop-out can be used again.
fn wake(window: &WebviewWindow) {
    let label = window.label().to_string();
    let was = extra(&label, |e| std::mem::take(&mut e.through));
    if was {
        let _ = window.set_ignore_cursor_events(false);
        extra(&label, |e| e.open = false);
        let _ = window.eval("document.dispatchEvent(new CustomEvent('dr-popout:awake'));");
        log::info!("pop-out {label}: takes clicks again (asked for from the mapper)");
    }
}

/// Looks after click-through and stuck pop-outs while there are any (10 times a second).
fn follow() {
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new().name("pop-outs".into()).spawn(|| loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let wanted = EXTRAS.lock().unwrap().values().any(|e| (e.through && e.hitbox.is_some()) || e.client.is_some());
        if !wanted {
            RUNNING.store(false, Ordering::SeqCst);
            // One switched on just now started no thread of its own: stay for it.
            let again = EXTRAS.lock().unwrap().values().any(|e| (e.through && e.hitbox.is_some()) || e.client.is_some());
            if again && !RUNNING.swap(true, Ordering::SeqCst) {
                continue;
            }
            return;
        }
        crate::mainthread::run(look);
    });
    if spawned.is_err() {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

fn look(app: &AppHandle) {
    let all: Vec<(String, Extra)> = EXTRAS.lock().unwrap().iter().map(|(l, e)| (l.clone(), e.clone())).collect();
    let cursor = app.cursor_position().ok();
    for (label, now) in all {
        let Some(window) = app.get_webview_window(&label) else { continue };
        let (Ok(pos), Ok(size)) = (window.outer_position(), window.outer_size()) else { continue };
        if let (true, Some(hitbox)) = (now.through, now.hitbox) {
            let scale = window.scale_factor().unwrap_or(1.0);
            let over = cursor.is_some_and(|c| hitbox.has((pos.x, pos.y, size.width), scale, (c.x, c.y)));
            if over != now.open {
                let _ = window.set_ignore_cursor_events(!over);
                extra(&label, |e| e.open = over);
            }
        }
        let Some(name) = &now.client else { continue };
        match crate::clientbar::client_seen(name, (pos.x + size.width as i32 / 2, pos.y + size.height as i32 / 2)) {
            // Its client is closed: it stays where it is, usable.
            crate::clientbar::Seen::Closed => show(&window, &label, now.hidden, true),
            // Minimised, or another client is over it there.
            crate::clientbar::Seen::Covered => show(&window, &label, now.hidden, false),
            crate::clientbar::Seen::At(client) => {
                let (offset, to) = stick_step(now.offset, now.seen_client, now.put, client, (pos.x, pos.y), crate::clientbar::mouse_down());
                if let Some((x, y)) = to {
                    let _ = window.set_position(PhysicalPosition::new(x, y));
                }
                if !crate::clientbar::mouse_down() {
                    extra(&label, |e| {
                        e.offset = offset;
                        e.seen_client = Some(client);
                        e.put = Some(to.unwrap_or((pos.x, pos.y)));
                    });
                }
                show(&window, &label, now.hidden, true);
            }
        }
    }
}

/// Show or hide a stuck pop-out without taking the keyboard from EVE.
fn show(window: &WebviewWindow, label: &str, hidden: bool, visible: bool) {
    if hidden != visible {
        return;
    }
    if visible {
        crate::clientbar::show_no_focus(window);
    } else {
        let _ = window.hide();
    }
    extra(label, |e| e.hidden = !visible);
}

fn fold(window: &WebviewWindow, on: bool, css_height: f64) {
    let label = window.label().to_string();
    let scale = window.scale_factor().unwrap_or(1.0);
    let Ok(size) = window.inner_size() else { return };
    let locked = extra_of(&label).locked;
    if on {
        let bar = (css_height * scale).round().clamp(18.0, 200.0);
        // Only its height is ours: the width can still be dragged (unless it's locked).
        extra(&label, |e| e.folded = Some(e.folded.unwrap_or(size.height)));
        let _ = window.set_min_size(Some(PhysicalSize::new(200.0 * scale, bar)));
        let _ = window.set_max_size(Some(PhysicalSize::new(16_000.0, bar)));
        let _ = window.set_size(PhysicalSize::new(size.width, bar as u32));
    } else {
        let Some(height) = extra(&label, |e| e.folded.take()) else { return };
        let _ = window.set_max_size(None::<PhysicalSize<u32>>);
        let _ = window.set_size(PhysicalSize::new(size.width, height.max((160.0 * scale) as u32)));
        let _ = window.set_min_size(Some(PhysicalSize::new(260.0 * scale, 160.0 * scale)));
    }
    let _ = window.set_resizable(!locked);
}

fn scanners_of_character(character: &str) -> Vec<String> {
    let host = format!("pophost-{character}");
    let solo = format!("solo-{character}");
    PARENTS
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, parent)| *parent == host || *parent == solo)
        .map(|(scanner, _)| scanner.clone())
        .collect()
}

/// Closes a character's pop-out (its hidden host window goes with it).
pub fn close_for_character(app: &AppHandle, character: &str) {
    for label in scanners_of_character(character) {
        if let Some(window) = app.get_webview_window(&label) {
            let _ = window.close();
        }
    }
}

/// The page in window `parent` is loading another page (Settings, SeAT, Home, Reload...): the
/// pop-outs it drew would stay on screen as a frozen picture that can't be moved or closed,
/// since the page that drew them is gone. They close instead (their spot is remembered).
///
/// Patch 54: a character's hidden pop-out window that reloads (after a deploy) pops its character
/// out again by itself, so it must stay open: the pop-outs are taken off the list first, which
/// tells their Destroyed handler not to close the window that hosted them.
pub fn close_for_parent(app: &AppHandle, parent: &str) {
    let scanners: Vec<String> = {
        let mut parents = PARENTS.lock().unwrap();
        let mine: Vec<String> = parents.iter().filter(|(_, p)| p == parent).map(|(s, _)| s.clone()).collect();
        parents.retain(|(_, p)| p != parent);
        mine
    };
    for label in scanners {
        if let Some(window) = app.get_webview_window(&label) {
            log::info!("{parent} is loading another page: closing its pop-out {label}");
            let _ = window.close();
        }
    }
}

/// Brings a character's pop-out to the front.
pub fn focus_for_character(app: &AppHandle, character: &str) {
    for label in scanners_of_character(character) {
        if let Some(window) = app.get_webview_window(&label) {
            wake(&window);
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
    }
}

/// Opens the window the mapper's pop-out draws into (pip.js asked for about:blank).
pub fn open(
    app: &AppHandle,
    marker: &str,
    url: Url,
    features: NewWindowFeatures,
    parent: &str,
) -> Option<WebviewWindow> {
    let label = format!("scanner-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let window = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(url))
        .window_features(features)
        .disable_drag_drop_handler()
        .title("Devil's Rage · scanner")
        .decorations(false)
        .always_on_top(settings::load(app).pop_out_on_top())
        .min_inner_size(260.0, 160.0)
        // Hidden until it's in its saved spot (no flash in the default corner).
        .visible(false)
        .on_new_window(crate::new_window_handler(
            app.clone(),
            marker.to_string(),
            label.clone(),
        ))
        .build()
        .map_err(|e| log::warn!("couldn't open the scanner window: {e}"))
        .ok()?;
    log::info!("scanner pop-out opened ({label}, from {parent})");
    PARENTS
        .lock()
        .unwrap()
        .push((label.clone(), parent.to_string()));

    restore_bounds(app, &window, parent);
    remember_bounds(app, &window, parent);
    let _ = window.show();
    let _ = window.set_focus();
    announce(app);
    Some(window)
}

/// The scanner asking for something (pip.js opened https://dr-app.invalid/<what>).
pub fn signal(app: &AppHandle, me: &str, url: &Url) {
    if !me.starts_with("scanner-") {
        return;
    }
    let Some(window) = app.get_webview_window(me) else {
        return;
    };
    match url.path() {
        // Mouse is down on the pop-out's top bar: let Windows move the window.
        "/drag" => {
            if !extra_of(me).locked {
                let _ = window.start_dragging();
            }
        }
        // 31 Dec: folded up into its top bar (h = the bar's height), or whole again.
        "/fold" => fold(&window, query_number(url, "on") > 0.0, query_number(url, "h")),
        "/lock" => {
            let on = query_number(url, "on") > 0.0;
            extra(me, |e| e.locked = on);
            let _ = window.set_resizable(!on);
        }
        // Clicks go through to EVE, except on the hitbox (w = 0: nowhere).
        "/through" => {
            let on = query_number(url, "on") > 0.0;
            let hitbox = Hitbox { right: query_number(url, "right"), top: query_number(url, "top"), w: query_number(url, "w"), h: query_number(url, "h") };
            extra(me, |e| {
                e.through = on;
                e.hitbox = Some(hitbox).filter(|b| on && b.w > 0.0 && b.h > 0.0);
                e.open = false;
            });
            let _ = window.set_ignore_cursor_events(on);
            follow();
        }
        "/stick" => {
            let on = query_number(url, "on") > 0.0;
            let name = url.query_pairs().find(|(k, _)| k == "name").map(|(_, v)| v.to_string()).filter(|n| on && !n.is_empty() && n.len() <= 60);
            let parent = PARENTS.lock().unwrap().iter().find(|(s, _)| s == me).map(|(_, p)| p.clone()).unwrap_or_default();
            // Reopened (first = 1): the place it had on its client; just switched on: where it is.
            let kept = if query_number(url, "first") > 0.0 { settings::load(app).scanner_stuck_by.get(&parent).map(|[x, y]| (*x, *y)) } else { None };
            extra(me, |e| {
                e.client = name;
                e.offset = kept;
                e.seen_client = None;
                e.put = None;
            });
            if !on {
                show(&window, me, extra_of(me).hidden, true);
            }
            follow();
        }
        "/close" => {
            tauri::async_runtime::spawn(async move {
                let _ = window.close();
            });
        }
        // The mapper folding the map away / bringing it back (CSS pixels).
        // The map is on the left, so the window grows and shrinks on its LEFT
        // edge: the signature panel stays where it is on screen and the map
        // folds into it.
        "/resize-by" => {
            let dx = query_number(url, "dx");
            let dy = query_number(url, "dy");
            let scale = window.scale_factor().unwrap_or(1.0);
            if let (Ok(size), Ok(pos)) = (window.inner_size(), window.outer_position()) {
                let width = (size.width as f64 + dx * scale).max(260.0 * scale);
                let height = if extra_of(me).folded.is_some() { size.height as f64 } else { (size.height as f64 + dy * scale).max(160.0 * scale) };
                let moved_by = width - size.width as f64;
                let _ = window.set_size(PhysicalSize::new(width as u32, height as u32));
                let _ = window.set_position(PhysicalPosition::new(
                    pos.x - moved_by.round() as i32,
                    pos.y,
                ));
            }
        }
        _ => {}
    }
}

fn query_number(url: &Url, key: &str) -> f64 {
    url.query_pairs()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| v.parse::<f64>().ok())
        .unwrap_or(0.0)
}

/// Puts the window back where it was, if that spot is still on a screen.
fn restore_bounds(app: &AppHandle, window: &WebviewWindow, parent: &str) {
    let s = settings::load(app);
    let saved = s
        .scanner_bounds_by
        .get(parent)
        .copied()
        .or(if parent == "main" {
            s.scanner_bounds
        } else {
            None
        });
    let Some([x, y, w, h]) = saved else {
        return;
    };
    let on_screen = window
        .available_monitors()
        .map(|monitors| {
            monitors.iter().any(|m| {
                let p = m.position();
                let s = m.size();
                // The top-left corner (a little inside it) must be on this screen.
                let (cx, cy) = (x + 40, y + 10);
                cx >= p.x && cy >= p.y && cx < p.x + s.width as i32 && cy < p.y + s.height as i32
            })
        })
        .unwrap_or(false);
    if !on_screen {
        return;
    }
    let _ = window.set_size(PhysicalSize::new(w.max(200) as u32, h.max(120) as u32));
    let _ = window.set_position(PhysicalPosition::new(x, y));
}

/// Keeps track of the window's place while it's open; saves it when it closes.
fn remember_bounds(app: &AppHandle, window: &WebviewWindow, parent: &str) {
    let app = app.clone();
    let me = window.clone();
    let parent = parent.to_string();
    let last = Mutex::new(None::<[i32; 4]>);
    window.on_window_event(move |event| match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
            if let (Ok(p), Ok(s)) = (me.outer_position(), me.inner_size()) {
                if s.width > 0 && s.height > 0 {
                    // Folded up: its whole height is the one to come back to.
                    let height = extra_of(me.label()).folded.unwrap_or(s.height);
                    *last.lock().unwrap() = Some([p.x, p.y, s.width as i32, height as i32]);
                }
            }
        }
        WindowEvent::Destroyed => {
            let gone = EXTRAS.lock().unwrap().remove(me.label());
            if let Some(bounds) = *last.lock().unwrap() {
                let mut s = settings::load(&app);
                s.scanner_bounds_by.insert(parent.clone(), bounds);
                if let Some((x, y)) = gone.filter(|e| e.client.is_some()).and_then(|e| e.offset) {
                    s.scanner_stuck_by.insert(parent.clone(), [x, y]);
                }
                let _ = settings::save(&app, &s);
            }
            let label = me.label().to_string();
            // Still listed = you closed it (not its page reloading, see close_for_parent).
            let closed_by_you = {
                let mut parents = PARENTS.lock().unwrap();
                let listed = parents.iter().any(|(s, _)| *s == label);
                parents.retain(|(s, _)| *s != label);
                listed
            };
            announce(&app);
            // A pop-out's hidden window has no other job: close it too.
            if closed_by_you && parent.starts_with("pophost-") {
                if let Some(host) = app.get_webview_window(&parent) {
                    let _ = host.close();
                }
            }
        }
        _ => {}
    });
}

/// Settings → "Keep on top of EVE": applies to scanner windows already open too.
pub fn set_on_top(app: &AppHandle, on_top: bool) {
    for (label, window) in app.webview_windows() {
        if label.starts_with("scanner-") || label.starts_with("solo-") {
            let _ = window.set_always_on_top(on_top);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hitbox_is_measured_from_the_top_right() {
        let box_ = Hitbox { right: 4.0, top: 3.0, w: 100.0, h: 22.0 };
        let window = (1000, 500, 400);
        assert!(box_.has(window, 1.0, (1390.0, 510.0)));
        assert!(!box_.has(window, 1.0, (1398.0, 510.0)));
        assert!(!box_.has(window, 1.0, (1290.0, 510.0)));
        assert!(!box_.has(window, 1.0, (1390.0, 530.0)));
        // At 200 %, twice as big.
        assert!(box_.has((1000, 500, 800), 2.0, (1600.0, 540.0)));
        assert!(!box_.has((1000, 500, 800), 2.0, (1580.0, 540.0)));
    }

    #[test]
    fn a_stuck_pop_out_follows_its_client_and_your_drag() {
        let client = (100, 200);
        // Switched on: where it is now is its place.
        let (offset, to) = stick_step(None, None, None, client, (300, 210), false);
        assert_eq!((offset, to), (Some((200, 10)), None));
        // The client moves: it goes along.
        let (offset, to) = stick_step(offset, Some(client), Some((300, 210)), (500, 600), (300, 210), false);
        assert_eq!((offset, to), (Some((200, 10)), Some((700, 610))));
        // You drag it: nothing while the button is down, then that's its new place.
        assert_eq!(stick_step(offset, Some((500, 600)), Some((700, 610)), (500, 600), (900, 640), true), (offset, None));
        let (offset, to) = stick_step(offset, Some((500, 600)), Some((700, 610)), (500, 600), (900, 640), false);
        assert_eq!((offset, to), (Some((400, 40)), None));
        // Reopened somewhere else with a place on its client from before: back to it.
        assert_eq!(stick_step(Some((5, 6)), None, None, client, (0, 0), false), (Some((5, 6)), Some((105, 206))));
    }
}
