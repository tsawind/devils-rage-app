//! 19 Dec (Tsa: "Surveillance should work somewhat like ShadowPlay"; "very stable, very very
//! responsive and latency sensitive, and very powerful"): two kinds of background recording per
//! chosen client, both through the graphics card's encoder (camrec.rs, mfrec.rs):
//!
//! - **Instant replay:** the client is recorded in 30-second parts into `Videos\Replay buffer\<name>`
//!   and only the last few minutes are kept. "Save replay" (hotkey, 📹's menu) finishes the part
//!   being written and copies the last N minutes into `Videos\Saved\<name> <time>\` with a
//!   playlist, so nothing is lost and the buffer keeps running.
//! - **Surveillance (always on):** 5-minute segments into `Videos\Surveillance\<name>\<date>\`,
//!   the oldest removed first once they're older than the age limit or above the space limit.
//!   Saved replays and 📹's own recordings are never removed by this.
//!
//! The drive is never filled: below the floor (10% free by default, never under 5 GB), the
//! oldest surveillance goes first; if that isn't enough, replay and surveillance stop until
//! there's room again, and any recording stops before a new part when the drive is that full.
//! Nothing leaves the PC. Nothing touches the game: the same pictures Windows shows.

use crate::camrec::{self, Purpose};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use tauri::AppHandle;

/// Instant replay parts: short, so a save is close to the moment and old minutes drop off soon.
const REPLAY_PART: Duration = Duration::from_secs(30);
/// Surveillance segments.
const WATCH_PART: Duration = Duration::from_secs(300);
/// Never go below this much free space, whatever the percentage says.
const FLOOR_MIN_BYTES: u64 = 5 << 30;
/// Below this, no recording starts a new part at all (📹's own included).
const HARD_FLOOR_BYTES: u64 = 2 << 30;

/// The settings, in one file both programs use (Peepshow's settings folder, replay.json): the
/// Devils app's Recordings page and Peepshow's camera menu see the same.
#[derive(Debug, Clone, PartialEq)]
pub struct Prefs {
    pub replay_minutes: u32,
    pub replay_fps: u32,
    pub watch_hours: u32,
    pub watch_gb: f64,
    pub watch_fps: u32,
    pub floor_pct: u32,
    pub replay_key: String,
    pub replay_clients: Vec<String>,
    pub watch_clients: Vec<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            replay_minutes: 5,
            replay_fps: 5,
            watch_hours: 48,
            watch_gb: 50.0,
            watch_fps: 2,
            floor_pct: 10,
            replay_key: "Ctrl+Shift+F10".into(),
            replay_clients: Vec::new(),
            watch_clients: Vec::new(),
        }
    }
}

impl Prefs {
    pub fn from_json(v: &serde_json::Value) -> Prefs {
        let d = Prefs::default();
        let r = &v["replay"];
        let w = &v["watch"];
        let names = |x: &serde_json::Value| -> Vec<String> {
            x.as_array().map(|a| a.iter().filter_map(|n| n.as_str()).map(|n| n.trim().chars().take(40).collect::<String>()).filter(|n| !n.is_empty()).collect()).unwrap_or_default()
        };
        Prefs {
            replay_minutes: r["minutes"].as_u64().map_or(d.replay_minutes, |m| (m as u32).clamp(1, 30)),
            replay_fps: r["fps"].as_u64().map_or(d.replay_fps, |f| (f as u32).clamp(1, 30)),
            watch_hours: w["hours"].as_u64().map_or(d.watch_hours, |h| (h as u32).clamp(1, 24 * 30)),
            watch_gb: w["gb"].as_f64().map_or(d.watch_gb, |g| g.clamp(1.0, 4000.0)),
            watch_fps: w["fps"].as_u64().map_or(d.watch_fps, |f| (f as u32).clamp(1, 15)),
            floor_pct: v["floor_pct"].as_u64().map_or(d.floor_pct, |p| (p as u32).clamp(2, 50)),
            replay_key: r["key"].as_str().map_or(d.replay_key, |k| k.trim().to_string()),
            replay_clients: names(&r["clients"]),
            watch_clients: names(&w["clients"]),
        }
    }

    /// Back into 📹's settings, keeping its other keys.
    pub fn into_json(&self, mut v: serde_json::Value) -> serde_json::Value {
        if !v.is_object() {
            v = serde_json::json!({});
        }
        v["replay"] = serde_json::json!({ "minutes": self.replay_minutes, "fps": self.replay_fps, "key": self.replay_key, "clients": self.replay_clients });
        v["watch"] = serde_json::json!({ "hours": self.watch_hours, "gb": self.watch_gb, "fps": self.watch_fps, "clients": self.watch_clients });
        v["floor_pct"] = serde_json::json!(self.floor_pct);
        v
    }

    /// How much free space the drive must keep: the percentage, never under 5 GB.
    pub fn floor_bytes(&self, total: u64) -> u64 {
        (total / 100 * self.floor_pct as u64).max(FLOOR_MIN_BYTES)
    }
}

fn prefs_file() -> Option<PathBuf> {
    crate::shared::peepshow_config("replay.json")
}

pub fn prefs(_app: &AppHandle) -> Prefs {
    let raw = prefs_file().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).unwrap_or_default();
    Prefs::from_json(&raw)
}

fn save_prefs(_app: &AppHandle, p: &Prefs) -> Result<(), String> {
    let path = prefs_file().ok_or("no settings folder")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let raw = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).unwrap_or_default();
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&p.into_json(raw)).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// The program looking after the replays (the one showing the client bars) writes what's
/// running here every few seconds, so the other program's Recordings page can show it.
fn running_file() -> Option<PathBuf> {
    crate::shared::peepshow_local("replay-running.json")
}

static TICKING: AtomicBool = AtomicBool::new(false);

fn running_now() -> Vec<serde_json::Value> {
    camrec::background_status()
        .into_iter()
        .map(|(who, purpose, secs, bytes, _)| serde_json::json!({ "name": who, "what": purpose.label(), "secs": secs, "mb": bytes >> 20 }))
        .collect()
}

fn write_running() {
    let Some(path) = running_file() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let body = serde_json::json!({ "at": SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0), "paused_for_space": PAUSED_FOR_SPACE.load(Ordering::SeqCst), "running": running_now() });
    let _ = std::fs::write(path, body.to_string());
}

fn videos(app: &AppHandle) -> Result<PathBuf, String> {
    crate::devrec::kind_dir(app, crate::devrec::Kind::Videos)
}

fn replay_dir(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    Ok(videos(app)?.join("Replay buffer").join(camrec::safe_name(name)))
}

fn watch_root(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(videos(app)?.join("Surveillance"))
}

fn watch_dir(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    Ok(watch_root(app)?.join(camrec::safe_name(name)).join(today()))
}

fn saved_root(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(videos(app)?.join("Saved"))
}

/// "2026-12-19" in this PC's time.
fn today() -> String {
    stamp()[..10].to_string()
}

/// "2026-12-19 03-14-07" in this PC's time.
fn stamp() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        let mut t: SYSTEMTIME = unsafe { std::mem::zeroed() };
        // SAFETY: fills a local struct.
        unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
        format!("{:04}-{:02}-{:02} {:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
    }
    #[cfg(not(windows))]
    {
        let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let days = secs / 86400;
        let (y, m, d) = civil(days as i64);
        format!("{y:04}-{m:02}-{d:02} {:02}-{:02}-{:02}", secs / 3600 % 24, secs / 60 % 60, secs % 60)
    }
}

#[cfg(not(windows))]
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

// ---------- the drive ----------

/// Whether a drive is so full no recording may start a new part (under 2 GB free).
pub fn drive_too_full(dir: &Path) -> bool {
    matches!(crate::devrec::disk_space(dir), Some((free, total)) if total > 0 && free < HARD_FLOOR_BYTES)
}

/// Replay and surveillance stopped for want of space (they start again with room).
static PAUSED_FOR_SPACE: AtomicBool = AtomicBool::new(false);

/// Every video file under a folder: (path, bytes, modified).
fn files_under(dir: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                stack.push(e.path());
            } else if is_video(&e.path()) {
                out.push((e.path(), meta.len(), meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)));
            }
        }
    }
    out
}

fn is_video(p: &Path) -> bool {
    matches!(p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(), Some("mp4" | "avi"))
}

/// Which files to remove so that nothing is older than `max_age` and the rest fits in
/// `max_bytes` (oldest first), plus `free_more` bytes for the drive's floor. Files being written
/// now are never chosen. Pure, for the tests.
pub fn to_remove(files: &[(PathBuf, u64, SystemTime)], now: SystemTime, max_age: Duration, max_bytes: u64, free_more: u64, busy: &[PathBuf]) -> Vec<PathBuf> {
    let mut list: Vec<&(PathBuf, u64, SystemTime)> = files.iter().filter(|(p, _, _)| !busy.contains(p)).collect();
    list.sort_by_key(|(_, _, t)| *t);
    let total: u64 = files.iter().map(|(_, b, _)| *b).sum();
    let mut kept = total;
    let mut freed = 0u64;
    let mut out = Vec::new();
    for (p, bytes, t) in list {
        let old = now.duration_since(*t).unwrap_or_default() > max_age;
        if old || kept > max_bytes || freed < free_more {
            out.push(p.clone());
            kept = kept.saturating_sub(*bytes);
            freed += bytes;
        }
    }
    out
}

fn remove_empty_dirs(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        if e.path().is_dir() {
            remove_empty_dirs(&e.path());
            let _ = std::fs::remove_dir(e.path());
        }
    }
}

/// Keep replay buffers to their minutes, surveillance to its limits, and the drive above its floor.
fn tidy(app: &AppHandle, p: &Prefs) {
    let busy: Vec<PathBuf> = camrec::background_status().into_iter().map(|(_, _, _, _, f)| f).collect();
    let now = SystemTime::now();
    // Replay buffers: the last N minutes (plus the part being written and one more).
    if let Ok(root) = videos(app).map(|v| v.join("Replay buffer")) {
        let keep = Duration::from_secs(p.replay_minutes as u64 * 60) + REPLAY_PART * 2;
        for f in to_remove(&files_under(&root), now, keep, u64::MAX, 0, &busy) {
            let _ = std::fs::remove_file(f);
        }
        remove_empty_dirs(&root);
    }
    let Ok(watch) = watch_root(app) else { return };
    let Ok(vids) = videos(app) else { return };
    let (free, total) = crate::devrec::disk_space(&vids).unwrap_or((u64::MAX, 0));
    let floor = if total > 0 { p.floor_bytes(total) } else { 0 };
    let short = floor.saturating_sub(free);
    let files = files_under(&watch);
    let gone = to_remove(&files, now, Duration::from_secs(p.watch_hours as u64 * 3600), (p.watch_gb * 1e9) as u64, short, &busy);
    let mut freed = 0u64;
    for f in &gone {
        let bytes = std::fs::metadata(f).map(|m| m.len()).unwrap_or(0);
        if std::fs::remove_file(f).is_ok() {
            freed += bytes;
        }
    }
    if !gone.is_empty() {
        log::info!("recordings: removed {} old surveillance segment(s), {} MB", gone.len(), freed >> 20);
        remove_empty_dirs(&watch);
    }
    // Still under the floor: stop the background recordings until there's room (2% above it).
    let free_now = free.saturating_add(freed);
    if total > 0 && free_now < floor {
        if !PAUSED_FOR_SPACE.swap(true, Ordering::SeqCst) {
            log::warn!("recordings: the drive is below its floor ({} GB free): instant replay and surveillance paused", free_now >> 30);
        }
        for (who, purpose, _, _, _) in camrec::background_status() {
            camrec::stop_background(&who, purpose);
        }
    } else if PAUSED_FOR_SPACE.load(Ordering::SeqCst) && (total == 0 || free_now > floor + total / 50) {
        PAUSED_FOR_SPACE.store(false, Ordering::SeqCst);
        log::info!("recordings: room again: instant replay and surveillance resume");
    }
}

// ---------- keeping them running ----------

static LAST_TIDY: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_LOOK: Mutex<Option<Instant>> = Mutex::new(None);
/// Clients whose start failed lately: not tried again for a minute.
static BACKOFF: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());

/// Started with the client bars (whichever program shows them): looks every 5 seconds.
pub fn start(app: AppHandle) {
    TICKING.store(true, Ordering::SeqCst);
    let _ = std::thread::Builder::new().name("replay".into()).spawn(move || loop {
        std::thread::sleep(Duration::from_secs(1));
        // A panic in one look must never stop the recordings being looked after.
        let app2 = app.clone();
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tick(&app2))).is_err() {
            log::warn!("replay: a look failed; carrying on");
        }
    });
}

/// Every 5 s, start
/// the replays and surveillance the settings ask for on the clients that are open and stop the
/// ones no longer asked for; every 30 s, tidy.
fn tick(app: &AppHandle) {
    {
        let mut last = LAST_LOOK.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
            return;
        }
        *last = Some(Instant::now());
    }
    let p = prefs(app);
    let tidy_due = {
        let mut last = LAST_TIDY.lock().unwrap();
        let due = last.is_none_or(|t| t.elapsed() >= Duration::from_secs(30));
        if due {
            *last = Some(Instant::now());
        }
        due
    };
    if tidy_due {
        tidy(app, &p);
    }
    write_running();
    let open: Vec<String> = crate::clipboard::open_clients().into_iter().map(|(n, _)| n).collect();
    for (who, purpose, _, _, _) in camrec::background_status() {
        let wanted = match purpose {
            Purpose::Replay => p.replay_clients.contains(&who),
            Purpose::Watch => p.watch_clients.contains(&who),
            Purpose::Record | Purpose::Session => true,
        };
        if !wanted {
            camrec::stop_background(&who, purpose);
        }
    }
    if PAUSED_FOR_SPACE.load(Ordering::SeqCst) {
        return;
    }
    BACKOFF.lock().unwrap().retain(|(_, t)| t.elapsed() < Duration::from_secs(60));
    let start = |who: &str, purpose: Purpose| {
        if camrec::is_running(who, purpose) || BACKOFF.lock().unwrap().iter().any(|(n, _)| n == who) {
            return;
        }
        let (dir, fps, part) = match purpose {
            Purpose::Replay => (replay_dir(app, who), p.replay_fps, REPLAY_PART),
            _ => (watch_dir(app, who), p.watch_fps, WATCH_PART),
        };
        let result = dir.and_then(|d| camrec::start_background(app, who, purpose, fps, d, part));
        if let Err(e) = result {
            log::warn!("camera: {} for {who} didn't start ({e}); trying again in a minute", purpose.label());
            BACKOFF.lock().unwrap().push((who.to_string(), Instant::now()));
        }
    };
    for who in p.replay_clients.iter().filter(|n| open.contains(n)) {
        start(who, Purpose::Replay);
    }
    for who in p.watch_clients.iter().filter(|n| open.contains(n)) {
        start(who, Purpose::Watch);
    }
}

// ---------- saving a replay ----------

/// The files of a replay buffer that cover the last `minutes`, oldest first (by name, which
/// carries the time, then by modified time). Pure, for the tests.
pub fn replay_parts(files: &[(PathBuf, u64, SystemTime)], now: SystemTime, minutes: u32) -> Vec<PathBuf> {
    // A part ending inside the window counts (its start can be up to a part earlier).
    let window = Duration::from_secs(minutes as u64 * 60) + REPLAY_PART;
    let mut list: Vec<&(PathBuf, u64, SystemTime)> = files.iter().filter(|(_, b, t)| *b > 0 && now.duration_since(*t).unwrap_or_default() <= window).collect();
    list.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(&b.0)));
    list.into_iter().map(|(p, _, _)| p.clone()).collect()
}

/// The parts joined into one file with the last `minutes` of them. Its length in seconds.
fn as_one(parts: &[PathBuf], out: &Path, minutes: u32) -> Result<f64, String> {
    use crate::mp4cut::{join, Cut, Piece};
    let pieces: Vec<Piece> = parts.iter().map(|p| Piece::read(p)).collect::<Result<_, _>>()?;
    let mut too_long = (pieces.iter().map(|p| p.seconds).sum::<f64>() - minutes as f64 * 60.0).max(0.0);
    let mut cuts = Vec::with_capacity(pieces.len());
    for piece in &pieces {
        let from = too_long.min(piece.seconds);
        too_long -= from;
        if from < piece.seconds {
            cuts.push(Cut { piece, from, to: piece.seconds });
        }
    }
    join(&cuts, out, pieces.first().map_or(0, |p| p.started)).map(|(_, seconds)| seconds)
}

/// "5 min", "2 min 30 s", "40 s"
fn minutes_text(seconds: f64) -> String {
    let s = seconds.round() as u64;
    match (s / 60, s % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

/// Heard over EVE: Windows' own short sounds, for a save asked for with the key (nothing on the
/// screen says it worked).
fn say_saved(ok: bool) {
    #[cfg(windows)]
    // SAFETY: a plain call that plays a system sound and returns at once.
    unsafe {
        use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONASTERISK, MB_ICONHAND};
        MessageBeep(if ok { MB_ICONASTERISK } else { MB_ICONHAND });
    }
    let _ = ok;
}

/// Save the last N minutes of one client's instant replay: the part being written is finished
/// first, then the parts are joined into `Videos\Saved\<name> <time>.mp4` (the buffer keeps
/// running), or copied into a folder with a playlist when they don't fit together.
pub fn save(app: &AppHandle, name: &str) -> Result<String, String> {
    let p = prefs(app);
    if !camrec::is_running(name, Purpose::Replay) {
        return Err(format!("{name} has no instant replay running (📹's menu: Instant replay)."));
    }
    let busy_before = camrec::cut_and_wait(name, Purpose::Replay, Duration::from_secs(4));
    if busy_before.is_none() {
        log::warn!("replay: {name}: the part being written didn't close in time; saving what's finished");
    }
    let dir = replay_dir(app, name)?;
    let busy: Vec<PathBuf> = camrec::background_status().into_iter().map(|(_, _, _, _, f)| f).collect();
    let files: Vec<(PathBuf, u64, SystemTime)> = files_under(&dir).into_iter().filter(|(f, _, _)| !busy.contains(f)).collect();
    let parts = replay_parts(&files, SystemTime::now(), p.replay_minutes);
    if parts.is_empty() {
        return Err(format!("Nothing in {name}'s replay yet (it starts filling when the client is open)."));
    }
    let root = saved_root(app)?;
    let named = format!("{} {}", camrec::safe_name(name), stamp());
    // 31 Dec: one video. In parts only when they can't be one (the window changed size in between,
    // or an older kind of file).
    let whole = camrec::unused_path(&root, &format!("{named}.mp4"));
    match as_one(&parts, &whole, p.replay_minutes) {
        Ok(seconds) => {
            let mb = std::fs::metadata(&whole).map_or(0, |m| m.len() >> 20);
            log::info!("replay: saved {name}: {seconds:.0} s, {mb} MB in {}", whole.display());
            return Ok(format!("Saved the last {} of {name} ({mb} MB) to {}", minutes_text(seconds), whole.display()));
        }
        Err(why) => log::info!("replay: {name}: saved in parts: {why}"),
    }
    let out = camrec::unused_path(&root, &named);
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let mut list = String::from("#EXTM3U\n");
    let mut bytes = 0u64;
    for (i, part) in parts.iter().enumerate() {
        let ext = part.extension().and_then(|e| e.to_str()).unwrap_or("mp4");
        let file = format!("{:02}.{ext}", i + 1);
        bytes += std::fs::copy(part, out.join(&file)).map_err(|e| format!("couldn't copy a part ({e})"))?;
        list.push_str(&file);
        list.push('\n');
    }
    std::fs::write(out.join("play.m3u"), list).map_err(|e| e.to_string())?;
    log::info!("replay: saved {name}: {} part(s), {} MB in {}", parts.len(), bytes >> 20, out.display());
    Ok(format!("Saved the last {} min of {name} ({} MB) to {}", p.replay_minutes, bytes >> 20, out.display()))
}

/// The replay hotkey: the client in front when it has a replay, else every client that has one.
pub fn save_from_hotkey(app: &AppHandle) {
    let running: Vec<String> = camrec::background_status().into_iter().filter(|(_, p, _, _, _)| *p == Purpose::Replay).map(|(n, _, _, _, _)| n).collect();
    let front = crate::clipboard::foreground_client();
    let who: Vec<String> = match front {
        Some(f) if running.contains(&f) => vec![f],
        _ => running,
    };
    if who.is_empty() {
        log::info!("replay hotkey: no client has an instant replay running");
        say_saved(false);
        return;
    }
    let app = app.clone();
    // Copying takes a moment: never on the hotkey's own thread.
    std::thread::spawn(move || {
        let mut all = true;
        for name in who {
            match save(&app, &name) {
                Ok(text) => log::info!("replay hotkey: {text}"),
                Err(e) => {
                    all = false;
                    log::warn!("replay hotkey: {e}");
                }
            }
        }
        say_saved(all);
    });
}

/// 19 Dec: the hole watch saw something on this client: its instant replay is saved 20 s later
/// (so the moment and what followed are both in it). Only when it has a replay running; at most
/// one save a client a minute (an incident's later hits join the first).
pub fn save_after_event(name: String) {
    static LAST: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
    if !camrec::is_running(&name, Purpose::Replay) {
        return;
    }
    {
        let mut last = LAST.lock().unwrap();
        last.retain(|(_, t)| t.elapsed() < Duration::from_secs(60));
        if last.iter().any(|(n, _)| *n == name) {
            return;
        }
        last.push((name.clone(), Instant::now()));
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(20));
        let Some(app) = crate::mainthread::app() else { return };
        match save(app, &name) {
            Ok(text) => log::info!("replay (camera): {text}"),
            Err(e) => log::warn!("replay (camera): {e}"),
        }
    });
}

// ---------- commands ----------

/// Turn a client's instant replay or surveillance on or off (remembered; it starts by itself
/// whenever that client is open).
#[tauri::command]
pub fn replay_toggle(app: AppHandle, name: String, what: String, on: bool) -> Result<String, String> {
    let mut p = prefs(&app);
    let name: String = name.trim().chars().take(40).collect();
    let (list, purpose, label) = match what.as_str() {
        "replay" => (&mut p.replay_clients, Purpose::Replay, "Instant replay"),
        "watch" => (&mut p.watch_clients, Purpose::Watch, "Surveillance"),
        _ => return Err("replay or watch".into()),
    };
    list.retain(|n| n != &name);
    if on {
        list.push(name.clone());
    }
    save_prefs(&app, &p)?;
    if !on {
        camrec::stop_background(&name, purpose);
    }
    *LAST_LOOK.lock().unwrap() = None;
    // The replay hotkey is only held while some client has a replay (Peepshow holds the keys
    // when it runs: it's told to take them again).
    crate::launch::resume_cycle_hotkeys(app.clone());
    Ok(format!("{label} {} for {name}.", if on { "on" } else { "off" }))
}

#[tauri::command]
pub async fn replay_save(app: AppHandle, name: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || save(&app, &name)).await.map_err(|e| e.to_string())?
}

/// The settings (minutes, fps, limits, hotkey) from the Recordings page.
#[tauri::command]
pub fn replay_settings_set(app: AppHandle, settings: serde_json::Value) -> Result<(), String> {
    let before = prefs(&app);
    let mut p = before.clone();
    let n = |k: &str| settings[k].as_f64();
    if let Some(v) = n("replay_minutes") {
        p.replay_minutes = (v as u32).clamp(1, 30);
    }
    if let Some(v) = n("replay_fps") {
        p.replay_fps = (v as u32).clamp(1, 30);
    }
    if let Some(v) = n("watch_hours") {
        p.watch_hours = (v as u32).clamp(1, 24 * 30);
    }
    if let Some(v) = n("watch_gb") {
        p.watch_gb = v.clamp(1.0, 4000.0);
    }
    if let Some(v) = n("watch_fps") {
        p.watch_fps = (v as u32).clamp(1, 15);
    }
    if let Some(v) = n("floor_pct") {
        p.floor_pct = (v as u32).clamp(2, 50);
    }
    if let Some(k) = settings["replay_key"].as_str() {
        p.replay_key = k.trim().chars().take(40).collect();
    }
    let fps_changed = p.replay_fps != before.replay_fps || p.watch_fps != before.watch_fps;
    save_prefs(&app, &p)?;
    if fps_changed {
        // Running ones restart within a few seconds at the new rate.
        for (who, purpose, _, _, _) in camrec::background_status() {
            camrec::stop_background(&who, purpose);
        }
        *LAST_LOOK.lock().unwrap() = None;
    }
    crate::launch::resume_cycle_hotkeys(app.clone());
    Ok(())
}

/// What's running and how much it takes, for the Recordings page and 📹's menu.
#[tauri::command]
pub fn replay_status(app: AppHandle) -> serde_json::Value {
    let p = prefs(&app);
    let mut running = running_now();
    let mut paused = PAUSED_FOR_SPACE.load(Ordering::SeqCst);
    // The other program looks after them: its last word (if it's recent), plus this program's
    // own watch sessions.
    if !TICKING.load(Ordering::SeqCst) {
        let other = running_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        if let Some(o) = other.filter(|o| now.saturating_sub(o["at"].as_u64().unwrap_or(0)) < 20) {
            running.extend(o["running"].as_array().cloned().unwrap_or_default().into_iter().filter(|r| r["what"] != "session"));
            paused = paused || o["paused_for_space"].as_bool().unwrap_or(false);
        }
    }
    let size = |d: Result<PathBuf, String>| d.map(|d| files_under(&d).iter().map(|(_, b, _)| *b).sum::<u64>()).unwrap_or(0);
    let (free, total) = videos(&app).ok().and_then(|v| crate::devrec::disk_space(&v)).unwrap_or((0, 0));
    serde_json::json!({
        "replay_minutes": p.replay_minutes, "replay_fps": p.replay_fps, "replay_key": p.replay_key,
        "watch_hours": p.watch_hours, "watch_gb": p.watch_gb, "watch_fps": p.watch_fps, "floor_pct": p.floor_pct,
        "replay_clients": p.replay_clients, "watch_clients": p.watch_clients,
        "running": running,
        "paused_for_space": paused,
        "bytes": { "replay": size(videos(&app).map(|v| v.join("Replay buffer"))), "watch": size(watch_root(&app)), "saved": size(saved_root(&app)) },
        "free": free, "total": total, "floor": if total > 0 { p.floor_bytes(total) } else { 0 },
    })
}

#[tauri::command]
pub fn replay_open(app: AppHandle, what: String) -> Result<(), String> {
    let dir = match what.as_str() {
        "saved" => saved_root(&app)?,
        "watch" => watch_root(&app)?,
        _ => videos(&app)?.join("Replay buffer"),
    };
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    use tauri_plugin_opener::OpenerExt;
    app.opener().open_path(dir.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_long_a_replay_is() {
        assert_eq!(["5 min", "2 min 30 s", "40 s"], [300.2, 150.0, 39.6].map(minutes_text).each_ref().map(String::as_str));
    }

    fn at(secs_ago: u64) -> SystemTime {
        SystemTime::now() - Duration::from_secs(secs_ago)
    }

    #[test]
    fn surveillance_drops_old_and_oversize_oldest_first_and_never_the_file_being_written() {
        let now = SystemTime::now();
        let files = vec![
            (PathBuf::from("a"), 400, at(10 * 3600)),
            (PathBuf::from("b"), 400, at(3 * 3600)),
            (PathBuf::from("c"), 400, at(2 * 3600)),
            (PathBuf::from("d"), 400, at(60)),
        ];
        // Older than 6 h: a. Then 1,200 bytes left against a 900 limit: b goes too.
        let gone = to_remove(&files, now, Duration::from_secs(6 * 3600), 900, 0, &[]);
        assert_eq!(gone, vec![PathBuf::from("a"), PathBuf::from("b")]);
        // The drive needs 1,000 bytes: three oldest, never d while it's being written.
        let gone = to_remove(&files, now, Duration::from_secs(48 * 3600), u64::MAX, 1000, &[PathBuf::from("d")]);
        assert_eq!(gone, vec![PathBuf::from("a"), PathBuf::from("b"), PathBuf::from("c")]);
        // Within every limit: nothing.
        assert!(to_remove(&files, now, Duration::from_secs(48 * 3600), u64::MAX, 0, &[]).is_empty());
    }

    #[test]
    fn a_saved_replay_takes_the_last_minutes_in_order() {
        let now = SystemTime::now();
        let files = vec![
            (PathBuf::from("p3"), 10, at(20)),
            (PathBuf::from("p1"), 10, at(80)),
            (PathBuf::from("old"), 10, at(400)),
            (PathBuf::from("p2"), 10, at(50)),
            (PathBuf::from("empty"), 0, at(5)),
        ];
        assert_eq!(replay_parts(&files, now, 1), vec![PathBuf::from("p1"), PathBuf::from("p2"), PathBuf::from("p3")]);
        assert_eq!(replay_parts(&files, now, 10).len(), 4);
    }

    #[test]
    fn settings_round_trip_and_stay_in_range() {
        let v = serde_json::json!({ "mode": "intel", "replay": { "minutes": 99, "fps": 0, "clients": ["Tsawind", " ", "LuigiSquirrel"] }, "watch": { "gb": 0.1, "clients": ["Darkness Holder"] }, "floor_pct": 1 });
        let p = Prefs::from_json(&v);
        assert_eq!(p.replay_minutes, 30);
        assert_eq!(p.replay_fps, 1);
        assert_eq!(p.watch_gb, 1.0);
        assert_eq!(p.floor_pct, 2);
        assert_eq!(p.replay_clients, vec!["Tsawind".to_string(), "LuigiSquirrel".to_string()]);
        let back = p.into_json(v.clone());
        assert_eq!(back["mode"], "intel");
        assert_eq!(Prefs::from_json(&back), p);
        // The floor is a percentage of the drive, never under 5 GB.
        assert_eq!(Prefs::default().floor_bytes(100 << 30), 10 << 30);
        assert_eq!(Prefs::default().floor_bytes(20 << 30), 5 << 30);
    }
}
