//! Instant location: follows EVE's Local chat logs (chatlog.rs) and tells the mapper the
//! moment one of your characters changes system, instead of waiting for ESI.
//!
//! The app holds no EVE login: it hands each change to a mapper page open in the app
//! (an event the page listens for), and the page reports it to the mapper with your own
//! session. With no mapper page open, the latest systems are kept and sent as soon as one is.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use crate::chatlog::{self, ChatEvent, Watcher};
use crate::settings;

/// Latest system per character id (what the logs say right now).
static LATEST: Mutex<Option<HashMap<i64, String>>> = Mutex::new(None);
/// Character ids by name (from the log file names), for the clipboard watcher.
static IDS: Mutex<Option<HashMap<String, i64>>> = Mutex::new(None);
/// What Settings shows: the folder, and how many characters the logs cover.
static STATUS: Mutex<Option<(Option<String>, usize)>> = Mutex::new(None);
/// Patch 54: the last "who writes chat logs" report sent to the mapper (JSON), resent when a
/// mapper page opens.
static CHAT_LOG_REPORT: Mutex<Option<String>> = Mutex::new(None);

/// An EVE window must be open this long before a missing chat log counts as "Log Chat to File
/// off" (EVE writes the Local log a few seconds after you log in).
const SETTLE: Duration = Duration::from_secs(60);

/// A character's id from its name, when its chat logs were seen (case doesn't matter).
pub fn character_id(name: &str) -> Option<i64> {
    let ids = IDS.lock().unwrap();
    let ids = ids.as_ref()?;
    ids.get(name).copied().or_else(|| {
        ids.iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, id)| *id)
    })
}

/// 19 Dec: the system a character is in now, as its Local chat log last said (watch sessions).
pub fn system_of(name: &str) -> Option<String> {
    let id = character_id(name)?;
    LATEST.lock().unwrap().as_ref()?.get(&id).cloned()
}

/// 1 Jan: where everyone is now, by character id, as their Local chat logs say.
pub fn places() -> Vec<(i64, String)> {
    LATEST.lock().unwrap().as_ref().map(|m| m.iter().map(|(id, s)| (*id, s.clone())).collect()).unwrap_or_default()
}

/// 1 Jan: every character with chat logs here, and its id.
pub fn characters_by_name() -> Vec<(String, i64)> {
    IDS.lock().unwrap().as_ref().map(|m| m.iter().map(|(n, id)| (n.clone(), *id)).collect()).unwrap_or_default()
}

/// 31 Dec: every character whose chat logs are on this PC.
pub fn characters_with_logs() -> Vec<String> {
    IDS.lock().unwrap().as_ref().map(|ids| ids.keys().cloned().collect()).unwrap_or_default()
}

pub fn status() -> (Option<String>, usize) {
    STATUS.lock().unwrap().clone().unwrap_or((None, 0))
}

pub fn start(app: AppHandle) {
    std::thread::spawn(move || {
        let mut watcher: Option<Watcher> = None;
        // Patch 54: when each open EVE window was first seen, and when we last looked.
        let mut windows_seen: HashMap<String, Instant> = HashMap::new();
        let mut windows_checked = Instant::now() - Duration::from_secs(60);
        // Patch 54: how many Local logs were found last time (logged when it changes).
        let mut last_found: Option<usize> = None;
        loop {
            std::thread::sleep(Duration::from_secs(1));
            // Off in Settings, or switched off for everyone by the directors.
            let wanted = settings::load(&app).chat_log_location()
                && crate::appconfig::feature_on("chat_log_location");
            if !wanted {
                watcher = None;
                *STATUS.lock().unwrap() = Some((None, 0));
                continue;
            }
            if watcher.is_none() {
                match chatlog::default_dir() {
                    Some(dir) => {
                        log::info!("following EVE chat logs in {}", dir.display());
                        watcher = Some(Watcher::new(dir));
                    }
                    None => {
                        *STATUS.lock().unwrap() = Some((None, 0));
                        // Look again in a while (EVE may not have written logs yet).
                        std::thread::sleep(Duration::from_secs(30));
                        continue;
                    }
                }
            }
            let Some(w) = watcher.as_mut() else { continue };
            let events = match w.poll() {
                Ok(events) => events,
                Err(err) => {
                    log::warn!("couldn't read the chat logs: {err}");
                    watcher = None;
                    continue;
                }
            };

            if last_found != Some(w.found()) {
                last_found = Some(w.found());
                log::info!(
                    "chat logs: {} Local log(s) from the last day in {} (and its subfolders)",
                    w.found(),
                    w.dir().display()
                );
            }
            for event in &events {
                if let ChatEvent::Jumped { character, from, to } = event {
                    log::info!("{character} jumped to {to}");
                    crate::nativewatch::own_jump(from, to);
                    crate::nativewatch::left_system(character);
                }
            }

            // Where everyone is now, by character id (from the log file names, newer
            // EVE clients). Send only what changed since the last look.
            let current: HashMap<i64, String> = w
                .locations()
                .filter_map(|(_, system, id)| id.map(|id| (id, system.to_string())))
                .collect();
            *STATUS.lock().unwrap() = Some((Some(w.dir().display().to_string()), current.len()));
            *IDS.lock().unwrap() = Some(
                w.locations()
                    .filter_map(|(name, _, id)| id.map(|id| (name.to_string(), id)))
                    .collect(),
            );

            let changed: Vec<(i64, String)> = {
                let mut latest = LATEST.lock().unwrap();
                let latest = latest.get_or_insert_with(HashMap::new);
                let changed: Vec<(i64, String)> = current
                    .iter()
                    .filter(|(id, system)| latest.get(id) != Some(system))
                    .map(|(id, system)| (*id, system.clone()))
                    .collect();
                for (id, system) in &changed {
                    latest.insert(*id, system.clone());
                }
                changed
            };
            if !changed.is_empty() {
                deliver(&app, &changed);
            }

            if windows_checked.elapsed() >= Duration::from_secs(15) {
                windows_checked = Instant::now();
                report_chat_logs(&app, w, &mut windows_seen);
            }
        }
    });
}

/// Patch 54: for each EVE client open on this PC, whether its character writes chat logs
/// (EVE's "Log Chat to File"). Sent to the mapper when it changes; Your accounts warns about
/// the ones that don't.
fn report_chat_logs(app: &AppHandle, w: &Watcher, seen: &mut HashMap<String, Instant>) {
    let open = crate::clipboard::open_eve_characters();
    seen.retain(|name, _| open.contains(name));
    let logging: Vec<String> = w.locations().map(|(name, _, _)| name.to_lowercase()).collect();
    let mut rows: Vec<(String, bool)> = Vec::new();
    for name in open {
        let first = *seen.entry(name.clone()).or_insert_with(Instant::now);
        let has_log = logging.contains(&name.to_lowercase());
        // A fresh login gets a minute for EVE to start its Local log.
        if (has_log || first.elapsed() >= SETTLE) && crate::incognito::is_public_name(&name) {
            rows.push((name, has_log));
        }
    }
    rows.sort();
    // 1 Jan: said again every two minutes (the map shows pilots by it, also ones without an EVE
    // login), and who closed since: with two PCs, the other one's pilots aren't ours to take off.
    let names: Vec<String> = rows.iter().map(|(n, _)| n.clone()).collect();
    static SAID: Mutex<Option<(Instant, Vec<String>)>> = Mutex::new(None);
    let mut said = SAID.lock().unwrap();
    let (when, before) = said.clone().unwrap_or((Instant::now(), Vec::new()));
    let closed: Vec<String> = before.iter().filter(|n| !names.contains(n)).cloned().collect();
    if rows.is_empty() && closed.is_empty() {
        return;
    }
    let json = serde_json::to_string(
        &rows
            .iter()
            .map(|(name, logging)| serde_json::json!({ "name": name, "logging": logging }))
            .collect::<Vec<_>>(),
    )
    .unwrap_or_else(|_| "[]".into());
    {
        let mut last = CHAT_LOG_REPORT.lock().unwrap();
        let news = last.as_deref() != Some(json.as_str());
        if !news && when.elapsed() < SAY_AGAIN {
            return;
        }
        if news {
            for (name, _) in rows.iter().filter(|(_, logging)| !logging) {
                log::info!("{name} has EVE's Log Chat to File off (no Local chat log)");
            }
        }
        *last = Some(json.clone());
    }
    *said = Some((Instant::now(), names));
    drop(said);
    send_chat_logs(app, &json, &closed);
}

/// How often the mapper hears again whose clients are open (it forgets after 5 minutes).
const SAY_AGAIN: Duration = Duration::from_secs(120);

fn send_chat_logs(app: &AppHandle, json: &str, closed: &[String]) {
    let closed = serde_json::to_string(closed).unwrap_or_else(|_| "[]".into());
    send_to_mapper(
        app,
        &format!("window.dispatchEvent(new CustomEvent('devils-rage-app:chat-logs', {{ detail: {{ characters: {json}, closed: {closed} }} }}));"),
    );
}

/// A mapper page just opened somewhere in the app: send it where everyone is.
pub fn resend_all(app: &AppHandle) {
    let all: Vec<(i64, String)> = LATEST
        .lock()
        .unwrap()
        .as_ref()
        .map(|m| m.iter().map(|(id, s)| (*id, s.clone())).collect())
        .unwrap_or_default();
    if !all.is_empty() {
        deliver(app, &all);
    }
    let report = CHAT_LOG_REPORT.lock().unwrap().clone();
    if let Some(json) = report {
        send_chat_logs(app, &json, &[]);
    }
}

/// Hands the changes to one mapper page in the app.
fn deliver(app: &AppHandle, changes: &[(i64, String)]) {
    let mut js = String::new();
    // Patch 74: incognito characters' locations stay on this PC.
    for (id, system) in changes.iter().filter(|(id, _)| *id > 0 && crate::incognito::is_public_id(*id as u64)) {
        let system = serde_json::to_string(system).unwrap_or_else(|_| "\"\"".into());
        js.push_str(&format!(
            "window.dispatchEvent(new CustomEvent('devils-rage-app:location', {{ detail: {{ character_id: {id}, solarsystem: {system} }} }}));"
        ));
    }
    send_to_mapper(app, &js);
}

/// Runs `js` in one mapper page open in the app: a map page first (the main window's, then
/// any other), else any mapper page. Never in a scanner pop-out (it's drawn by its parent).
pub fn send_to_mapper(app: &AppHandle, js: &str) {
    // The pages are looked up on the main thread (mainthread.rs).
    let _ = app;
    let js = js.to_string();
    crate::mainthread::run(move |app| send_now(app, &js));
}

fn send_now(app: &AppHandle, js: &str) {
    let mut windows: Vec<_> = app
        .webviews()
        .into_iter()
        .filter(|(label, _)| !label.starts_with("scanner-") && label != "bar")
        .filter_map(|(label, w)| {
            let url = w.url().ok()?;
            crate::is_mapper(&url).then(|| (label, url.path().starts_with("/maps/"), w))
        })
        .collect();
    // Map pages first, the main window first among equals.
    windows.sort_by_key(|(label, on_map, _)| (!*on_map, label != "main"));
    if let Some((_, _, window)) = windows.into_iter().next() {
        let _ = window.eval(js.to_string());
    }
}
