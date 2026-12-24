//! 19 Dec (watch-sessions-plan, 30 Nov: "recordings of every watching go to his video folder,
//! one folder per character … clipboard copies are logged into the same session: d-scans, show
//! info on someone, local"): while a client's 👁 Watch / cameras are on, the app keeps a watch
//! session for it in `Videos\Sessions\<character>\<date time> <system>\`:
//!
//! - the client recorded in 5-minute pieces (the graphics card's encoder, as surveillance);
//! - `log.jsonl`: one line per event: started, jumped (from the Local chat logs), each copy made
//!   in that client (d-scan with its ship counts, local with how many pilots, probe scan, show
//!   info / short copies), stopped;
//! - each copy's text in `copies\`, so a d-scan can be read again later.
//!
//! Sessions older than 4 days are removed (a `keep` file in the folder keeps one). Nothing
//! leaves the PC. Decided without Tsa (he was away; the plan's open questions): sessions record
//! the whole watch at the surveillance rate, keep 4 days (Tsa, 24 Dec), and post nothing to Discord yet.

use crate::camrec::{self, Purpose};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use tauri::AppHandle;

const PART: Duration = Duration::from_secs(300);
/// 24 Dec (Tsa: "more like 3-4 days should be fine unless we mark a job").
const KEEP_DAYS: u64 = 4;

struct Session {
    dir: PathBuf,
    started: Instant,
    system: Option<String>,
    events: u32,
}

static ACTIVE: Mutex<Option<HashMap<String, Session>>> = Mutex::new(None);

fn root(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(crate::devrec::kind_dir(app, crate::devrec::Kind::Videos)?.join("Sessions"))
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn append(dir: &Path, event: serde_json::Value) {
    let line = format!("{}\n", event);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("log.jsonl")) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Started with the app: follows which clients are watching (every 3 s).
pub fn start(app: AppHandle) {
    let _ = std::thread::Builder::new().name("sessions".into()).spawn(move || {
        let mut tidied: Option<Instant> = None;
        loop {
            std::thread::sleep(Duration::from_secs(3));
            let app2 = app.clone();
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| look(&app2))).is_err() {
                log::warn!("sessions: a look failed; carrying on");
            }
            if tidied.is_none_or(|t| t.elapsed() > Duration::from_secs(600)) {
                tidied = Some(Instant::now());
                if let Ok(r) = root(&app) {
                    tidy(&r, SystemTime::now());
                }
            }
        }
    });
}

fn look(app: &AppHandle) {
    let watching = crate::clientbar::camera_on_list();
    let mut guard = ACTIVE.lock().unwrap();
    let active = guard.get_or_insert_with(HashMap::new);
    // Ended: cameras off.
    let ended: Vec<String> = active.keys().filter(|n| !watching.contains(n)).cloned().collect();
    for name in ended {
        if let Some(s) = active.remove(&name) {
            camrec::stop_background(&name, Purpose::Session);
            append(&s.dir, serde_json::json!({ "t": now_secs(), "kind": "stopped", "secs": s.started.elapsed().as_secs(), "events": s.events }));
            log::info!("session: {name}'s watch ended ({} min, {} events) in {}", s.started.elapsed().as_secs() / 60, s.events, s.dir.display());
        }
    }
    for name in &watching {
        let system = crate::location::system_of(name);
        if let Some(s) = active.get_mut(name) {
            // Jumped.
            if system.is_some() && system != s.system {
                append(&s.dir, serde_json::json!({ "t": now_secs(), "kind": "jump", "from": s.system, "to": system }));
                s.system = system;
                s.events += 1;
            }
            // Its recording stopped (client restarted, drive floor): start it again.
            if !camrec::is_running(name, Purpose::Session) && !crate::replay::drive_too_full(&s.dir) {
                let fps = crate::replay::prefs(app).watch_fps;
                let _ = camrec::start_background(app, name, Purpose::Session, fps, s.dir.clone(), PART);
            }
            continue;
        }
        let Ok(r) = root(app) else { continue };
        let folder = format!("{} {}", stamp(), system.as_deref().map(camrec::safe_name).unwrap_or_default());
        let dir = camrec::unused_path(&r.join(camrec::safe_name(name)), folder.trim());
        if std::fs::create_dir_all(dir.join("copies")).is_err() {
            continue;
        }
        append(&dir, serde_json::json!({ "t": now_secs(), "kind": "started", "character": name, "system": system }));
        let fps = crate::replay::prefs(app).watch_fps;
        if let Err(e) = camrec::start_background(app, name, Purpose::Session, fps, dir.clone(), PART) {
            append(&dir, serde_json::json!({ "t": now_secs(), "kind": "note", "text": format!("not recorded: {e}") }));
        }
        log::info!("session: {name} is watching: {}", dir.display());
        active.insert(name.clone(), Session { dir, started: Instant::now(), system, events: 0 });
    }
}

/// "2026-12-19 03-14-07", as the recordings are named.
fn stamp() -> String {
    crate::camrec::local_stamp()
}

/// What a copy made in EVE is, and a one-line summary of it.
pub fn classify(text: &str) -> (&'static str, String) {
    let lines: Vec<&str> = text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
    let probes = crate::clipboard::probe_scan_lines(text);
    if probes > 0 {
        return ("probe", format!("probe scan: {probes} signature(s)"));
    }
    // D-scan rows: "typeID<tab>name<tab>type<tab>distance".
    let dscan: Vec<Vec<&str>> = lines.iter().map(|l| l.split('\t').collect::<Vec<_>>()).filter(|c| c.len() >= 4 && c[0].trim().chars().all(|ch| ch.is_ascii_digit()) && !c[0].trim().is_empty()).collect();
    if !dscan.is_empty() && dscan.len() * 2 >= lines.len() {
        let mut counts: HashMap<&str, u32> = HashMap::new();
        for c in &dscan {
            *counts.entry(c[2].trim()).or_default() += 1;
        }
        let mut list: Vec<(&str, u32)> = counts.into_iter().collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let top: Vec<String> = list.iter().take(8).map(|(t, n)| format!("{n} {t}")).collect();
        return ("dscan", format!("d-scan: {} things · {}{}", dscan.len(), top.join(" · "), if list.len() > 8 { " …" } else { "" }));
    }
    // Local: names only, one a line.
    let names = lines.iter().filter(|l| !l.contains('\t') && (3..=37).contains(&l.trim().chars().count())).count();
    if lines.len() >= 2 && names == lines.len() {
        return ("local", format!("local: {} pilots", lines.len()));
    }
    let short: String = text.trim().chars().take(80).collect();
    ("copy", format!("copied: {short}"))
}

/// A copy made in `name`'s client (clipboard.rs): logged into its session, if it's watching.
pub fn note_copy(name: &str, text: &str) {
    let mut guard = ACTIVE.lock().unwrap();
    let Some(s) = guard.as_mut().and_then(|a| a.get_mut(name)) else { return };
    let (kind, summary) = classify(text);
    let file = format!("{} {kind}.txt", crate::camrec::local_stamp());
    let path = camrec::unused_path(&s.dir.join("copies"), &file);
    let _ = std::fs::write(&path, text);
    append(&s.dir, serde_json::json!({ "t": now_secs(), "kind": kind, "summary": summary, "system": s.system, "file": path.file_name().map(|f| f.to_string_lossy().to_string()) }));
    s.events += 1;
}

/// Something the hole watch saw on `name`'s client (an activation, ships in or out): logged
/// into its session, if it's watching.
pub fn note_event(name: &str, kind: &str) {
    let mut guard = ACTIVE.lock().unwrap();
    let Some(s) = guard.as_mut().and_then(|a| a.get_mut(name)) else { return };
    append(&s.dir, serde_json::json!({ "t": now_secs(), "kind": "camera", "summary": format!("camera: {kind}"), "system": s.system }));
    s.events += 1;
}

/// Remove sessions older than KEEP_DAYS (by their newest file), unless they have a `keep` file
/// or are running now.
fn tidy(root: &Path, now: SystemTime) {
    let running: Vec<PathBuf> = ACTIVE.lock().unwrap().as_ref().map(|a| a.values().map(|s| s.dir.clone()).collect()).unwrap_or_default();
    let Ok(people) = std::fs::read_dir(root) else { return };
    for person in people.flatten().filter(|e| e.path().is_dir()) {
        let Ok(sessions) = std::fs::read_dir(person.path()) else { continue };
        for s in sessions.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
            if running.contains(&s) || s.join("keep").exists() {
                continue;
            }
            let newest = newest_in(&s).unwrap_or(now);
            if now.duration_since(newest).unwrap_or_default() > Duration::from_secs(KEEP_DAYS * 86400) {
                if std::fs::remove_dir_all(&s).is_ok() {
                    log::info!("session: removed {} (older than {KEEP_DAYS} days)", s.display());
                }
            }
        }
        let _ = std::fs::remove_dir(person.path());
    }
}

fn newest_in(dir: &Path) -> Option<SystemTime> {
    let mut newest: Option<SystemTime> = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).ok()?.flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                stack.push(e.path());
            } else if let Ok(t) = m.modified() {
                newest = Some(newest.map_or(t, |n| n.max(t)));
            }
        }
    }
    newest
}

/// The latest sessions, for the Recordings page: character, folder, started, events, size, kept.
#[tauri::command]
pub fn sessions_list(app: AppHandle) -> Vec<serde_json::Value> {
    let Ok(r) = root(&app) else { return Vec::new() };
    let running: Vec<PathBuf> = ACTIVE.lock().unwrap().as_ref().map(|a| a.values().map(|s| s.dir.clone()).collect()).unwrap_or_default();
    let mut out = Vec::new();
    for person in std::fs::read_dir(&r).into_iter().flatten().flatten().filter(|e| e.path().is_dir()) {
        for s in std::fs::read_dir(person.path()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
            let log = std::fs::read_to_string(s.join("log.jsonl")).unwrap_or_default();
            let events: Vec<serde_json::Value> = log.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
            let summary: Vec<String> = events.iter().rev().filter_map(|e| e["summary"].as_str().map(str::to_string)).take(3).collect();
            let bytes: u64 = walk_size(&s);
            out.push(serde_json::json!({
                "character": person.file_name().to_string_lossy(),
                "folder": s.file_name().map(|f| f.to_string_lossy().to_string()),
                "path": s.display().to_string(),
                "events": events.iter().filter(|e| !matches!(e["kind"].as_str(), Some("started" | "stopped"))).count(),
                "jumps": events.iter().filter(|e| e["kind"] == "jump").count(),
                "latest": summary,
                "mb": bytes >> 20,
                "running": running.contains(&s),
                "kept": s.join("keep").exists(),
            }));
        }
    }
    out.sort_by(|a, b| b["folder"].as_str().cmp(&a["folder"].as_str()));
    out.truncate(60);
    out
}

fn walk_size(dir: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            match e.metadata() {
                Ok(m) if m.is_dir() => stack.push(e.path()),
                Ok(m) => total += m.len(),
                Err(_) => {}
            }
        }
    }
    total
}

/// Open a session's folder, or star / unstar it (kept past 14 days).
#[tauri::command]
pub fn sessions_act(app: AppHandle, path: String, what: String) -> Result<(), String> {
    let r = root(&app)?;
    let dir = PathBuf::from(&path);
    // Only folders inside Sessions.
    if !dir.starts_with(&r) || !dir.is_dir() {
        return Err("not a session folder".into());
    }
    match what.as_str() {
        "keep" => std::fs::write(dir.join("keep"), b"kept from the Recordings page").map_err(|e| e.to_string()),
        "unkeep" => std::fs::remove_file(dir.join("keep")).map_err(|e| e.to_string()),
        _ => {
            use tauri_plugin_opener::OpenerExt;
            app.opener().open_path(dir.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_copies_apart() {
        let dscan = "16213\tTower\tAmarr Control Tower Large\t4 AU\n587\tA Rifter\tRifter\t3.1 AU\n587\tB Rifter\tRifter\t2 AU\n24690\tX\tVindicator\t-";
        let (kind, summary) = classify(dscan);
        assert_eq!(kind, "dscan");
        assert!(summary.starts_with("d-scan: 4 things · 2 Rifter"), "{summary}");
        assert_eq!(classify("Tsawind\nLuigiSquirrel\nDarkness Holder").0, "local");
        assert_eq!(classify("ABC-123\tCosmic Signature\t\t\t0.0%\t1 AU").0, "probe");
        assert_eq!(classify("J145735 - Old-Daisy").0, "copy");
    }

    #[test]
    fn old_sessions_go_but_kept_ones_stay() {
        let root = std::env::temp_dir().join(format!("dr-sessions-{}", std::process::id()));
        let old = root.join("Tsawind").join("old");
        let kept = root.join("Tsawind").join("kept");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(old.join("log.jsonl"), b"{}").unwrap();
        std::fs::write(kept.join("log.jsonl"), b"{}").unwrap();
        std::fs::write(kept.join("keep"), b"").unwrap();
        tidy(&root, SystemTime::now() + Duration::from_secs(30 * 86400));
        assert!(!old.exists());
        assert!(kept.exists());
        tidy(&root, SystemTime::now());
        assert!(kept.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
