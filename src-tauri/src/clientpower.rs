//! 28 Nov: clients you're not looking at use less of the PC. The client in front (and the one
//! that was in front just before, for the pedal's back-and-forth) run at full speed; every other
//! EVE client is "parked" by a rule (see `Rule`) and can have its memory handed back to Windows.
//! This is ordinary Windows process management (like Process Lasso): nothing in EVE is read,
//! changed or clicked.
//!
//! CPU caps use a Windows job object per client, named `DevilsRage-EVE-<pid>`, so a restarted
//! app finds and lifts them. Caps never kill anything (no kill-on-close), are lifted when the app
//! closes, and lifted at start-up in case the app crashed.
//!
//! 28 Nov (later): a hard cap of 1.5% made parked clients' sound cut in and out about twice a
//! second (Windows hands a capped client its CPU in bursts). Muting was ruled out (you must hear
//! a client being shot at, or a hole activating), so there are other ways to park a client to
//! compare (`Rule::method`), a test page (powerlab.html) that tries them live and shows each
//! client's CPU, memory and frames per second, and a frame-rate limiter ("fps") that sets each
//! parked client's cap from its counted frames (fpsmeter.rs).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::AppHandle;

const FILE: &str = "client-power.json";
const LAB_FILE: &str = "client-power-tests.json";
/// How long a newly started client runs at full speed before it's parked.
const WARM_UP: Duration = Duration::from_secs(60);
/// The test page's rule stops applying when the page hasn't asked for readings this long.
const LAB_TIMEOUT: Duration = Duration::from_secs(8);

/// How a parked client is held back.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Rule {
    /// "cap": a hard CPU cap (`cap`); "share": no cap, but the smallest share of the CPU when
    /// the PC is busy (`weight`); "cores": only `cores` of the CPU's threads; "fps": a hard cap
    /// set each second so the client draws about `fps` frames a second; "none": only the
    /// priority and efficiency mode below.
    pub method: String,
    /// Hard cap, in hundredths of a percent of the whole CPU (150 = 1.5%).
    #[serde(default = "default_cap")]
    pub cap: u32,
    /// Share when busy, 1 (least) to 9.
    #[serde(default = "one")]
    pub weight: u32,
    /// How many of the CPU's threads (logical processors) parked clients share.
    #[serde(default = "two")]
    pub cores: u32,
    /// Frames a second for "fps".
    #[serde(default = "five")]
    pub fps: u32,
    /// "normal", "below" or "idle".
    #[serde(default = "below")]
    pub priority: String,
    /// Windows' efficiency mode (EcoQoS).
    #[serde(default = "yes")]
    pub eco: bool,
}

fn default_cap() -> u32 {
    400
}
fn one() -> u32 {
    1
}
fn two() -> u32 {
    2
}
fn five() -> u32 {
    5
}
fn below() -> String {
    "below".into()
}
fn yes() -> bool {
    true
}

impl Rule {
    fn capped(cap: u32) -> Rule {
        Rule { method: "cap".into(), cap, weight: 1, cores: 2, fps: 5, priority: below(), eco: true }
    }

    fn threads(cores: u32) -> Rule {
        Rule { method: "cores".into(), cap: 400, weight: 1, cores, fps: 5, priority: below(), eco: true }
    }

    /// Clamp everything to sane values (from the page).
    fn tidy(mut self) -> Rule {
        if !["cap", "share", "cores", "fps", "none"].contains(&self.method.as_str()) {
            self.method = "none".into();
        }
        self.cap = self.cap.clamp(20, 10_000);
        self.weight = self.weight.clamp(1, 9);
        self.cores = self.cores.clamp(1, 64);
        self.fps = self.fps.clamp(1, 120);
        if !["normal", "below", "idle"].contains(&self.priority.as_str()) {
            self.priority = below();
        }
        self
    }

    /// One line for the log and the test results.
    pub fn describe(&self) -> String {
        let how = match self.method.as_str() {
            "cap" => format!("hard cap {:.1}%", self.cap as f32 / 100.0),
            "share" => format!("share when busy {}/9", self.weight),
            "cores" => format!("{} CPU thread(s)", self.cores),
            "fps" => format!("{} fps", self.fps),
            _ => "no limit".into(),
        };
        format!("{how}, {} priority{}", self.priority, if self.eco { ", efficiency mode" } else { "" })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Power {
    /// "off", "light", "strong", "max", "auto", "target", or "custom" (`custom`, made on the
    /// test page).
    ///
    /// 29 Nov (dev.325), our own frame limiter, through CPU threads only (Tsa's sound tests: a
    /// hard CPU cap low enough to matter stutters the sound; sharing threads never did):
    /// - "auto": the parked clients' thread count follows the PC: more when it has room (up to
    ///   every thread, i.e. full speed), fewer when it's busy (down to 1).
    /// - "target": the thread count follows their frame rate, aiming at `target_fps`
    ///   (31 parked on Tsa's PC: 1 thread ≈ 5 fps, 2 ≈ 11, 4 ≈ 35).
    pub level: String,
    /// The parked clients' frame rate "target" aims at.
    #[serde(default = "ten")]
    pub target_fps: u32,
    /// Hand parked clients' memory back to Windows every few minutes.
    #[serde(default)]
    pub trim: bool,
    /// 8 Dec (Tsa: trimming every client hitched tabbing through characters in sites): hand back
    /// the memory of parked login screens only (Daily login), never logged-in characters'. On by
    /// default; `trim` still covers everyone.
    #[serde(default = "yes")]
    pub trim_logins: bool,
    /// 8 Dec (Tsa: 7 GB in use before any client opened): when clients start launching, every
    /// other program hands its memory back to Windows (to the page file on the SSD; each pulls
    /// back what it uses, a short hitch when you go back to it), and again if memory passes 90%
    /// while they load. EVE, Windows' desktop and sound, and the previews are left alone.
    #[serde(default = "yes")]
    pub make_room: bool,
    #[serde(default)]
    pub custom: Option<Rule>,
    /// 28 Nov: the group you're cycling stays awake (no thread limit, no memory handed back)
    /// for `AWAKE_FOR` after the last pedal press.
    #[serde(default = "yes")]
    pub awake: bool,
    /// 28 Nov: clients you can see on a screen (not covered by other windows) aren't parked;
    /// only the ones hidden in a stack or behind other windows are.
    #[serde(default = "yes")]
    pub visible: bool,
    /// 28 Nov: launching mode: when many clients start at once, they take turns loading at full
    /// speed, as many at once as the free memory allows; the rest wait paused (Windows' suspend,
    /// as in Task Manager), their memory handed back. (dev.310 let them run slowly instead: they
    /// filled the memory to 99% and only one could load at a time.)
    #[serde(default = "yes")]
    pub launching: bool,
    /// 28 Nov (Tsa: "minimizing after loaded and parked, free up like EVERYTHING from that
    /// client"): a client that has finished loading and is parked is minimized once (EVE stops
    /// drawing it). It's not minimized again after you bring it back. Off by default.
    #[serde(default)]
    pub minimize: bool,
}

fn ten() -> u32 {
    10
}

/// Programs never asked to hand their memory back when making room: EVE, Windows' desktop
/// compositor (every window's picture, the previews' too), its sound engine, and WebView2 (our
/// previews and pages).
pub fn keep_resident(exe: &str) -> bool {
    matches!(exe, "exefile.exe" | "dwm.exe" | "audiodg.exe" | "msedgewebview2.exe" | "csrss.exe" | "devils-rage-app.exe" | "devils rage.exe" | "devils-peepshow.exe")
}

/// The thread count "auto" and "target" give parked clients right now (moved by the watcher).
static DYN_THREADS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(2);

/// One step of the limiter: the parked clients' next thread count (1..=all).
/// `fps`: their average frame rate (target mode), `cpu`/`ram`: the whole PC, in %.
pub fn next_threads(now: u32, all: u32, level: &str, target: u32, fps: Option<f32>, cpu: f32, ram: f32) -> u32 {
    let all = all.max(1);
    let up = (now + 1).min(all);
    let down = now.saturating_sub(1).max(1);
    // Whatever the mode: a PC near its limit gets room back first.
    if cpu > 92.0 || ram > 94.0 {
        return down;
    }
    match level {
        "auto" => {
            if cpu > 85.0 || ram > 92.0 {
                down
            } else if cpu < 55.0 && ram < 85.0 {
                up
            } else {
                now.clamp(1, all)
            }
        }
        "target" => match fps {
            Some(f) if f < target as f32 * 0.8 && cpu < 85.0 => up,
            Some(f) if f > target as f32 * 1.3 => down,
            _ => now.clamp(1, all),
        },
        _ => now.clamp(1, all),
    }
}

impl Default for Power {
    fn default() -> Self {
        Power { level: "off".into(), target_fps: 10, trim: false, trim_logins: true, make_room: true, custom: None, awake: true, visible: true, launching: true, minimize: false }
    }
}

impl Power {
    /// The rule for parked clients (None: they run at full speed).
    fn rule(&self) -> Option<Rule> {
        match self.level.as_str() {
            // 28 Nov, from Tsa's tests with 33 clients: hard caps low enough to save CPU made the
            // sound stutter (1.5% bad, 2% some); sharing a few CPU threads kept it clean and
            // saved far more (31 parked: 4 threads 30% of the CPU, 2 threads 16%, 1 thread 8%;
            // full speed 70%).
            "light" => Some(Rule::threads(4)),
            "strong" => Some(Rule::threads(2)),
            "max" => Some(Rule::threads(1)),
            "auto" | "target" => Some(Rule::threads(DYN_THREADS.load(std::sync::atomic::Ordering::Relaxed).max(1))),
            "custom" => self.custom.clone().map(Rule::tidy),
            _ => None,
        }
    }
}

static SETTINGS: Mutex<Option<Power>> = Mutex::new(None);

fn load(app: &AppHandle) -> Power {
    let mut s = SETTINGS.lock().unwrap();
    s.get_or_insert_with(|| crate::shared::app_config(app, FILE).and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()).clone()
}

#[tauri::command]
pub fn client_power_get(app: AppHandle) -> Power {
    load(&app)
}

#[tauri::command]
pub fn client_power_set(app: AppHandle, power: Power) -> Result<(), String> {
    if !["off", "light", "strong", "max", "auto", "target", "custom"].contains(&power.level.as_str()) {
        return Err("not a level".into());
    }
    let mut power = power;
    power.custom = power.custom.map(Rule::tidy);
    power.target_fps = power.target_fps.clamp(1, 60);
    if power.level == "custom" && power.custom.is_none() {
        return Err("no custom setting yet: make one on the test page".into());
    }
    if let Some(path) = crate::shared::app_config(&app, FILE) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        std::fs::write(path, serde_json::to_string_pretty(&power).unwrap_or_default()).map_err(|e| e.to_string())?;
    }
    *SETTINGS.lock().unwrap() = Some(power.clone());
    log::info!(
        "client power: parked clients {}{}",
        power.rule().map(|r| r.describe()).unwrap_or_else(|| "at full speed".into()),
        if power.trim {
            ", memory handed back"
        } else if power.trim_logins {
            ", login screens' memory handed back"
        } else {
            ""
        }
    );
    Ok(())
}

// ---- The test page ----

/// The rule the test page is trying (wins over the saved one while the page is open), and when
/// the page last asked for readings.
static LAB: Mutex<Option<(Option<Rule>, Instant)>> = Mutex::new(None);

fn lab_rule() -> Option<Option<Rule>> {
    let lab = LAB.lock().unwrap();
    lab.as_ref().filter(|(_, at)| at.elapsed() < LAB_TIMEOUT).map(|(r, _)| r.clone())
}

/// Try a rule on the parked clients now (None in `rule`: full speed). `stop`: back to the saved
/// setting.
#[tauri::command]
pub fn client_power_try(rule: Option<Rule>, stop: Option<bool>) {
    let mut lab = LAB.lock().unwrap();
    if stop == Some(true) {
        *lab = None;
        log::info!("client power test: back to the saved setting");
        return;
    }
    let rule = rule.map(Rule::tidy);
    log::info!("client power test: trying {}", rule.as_ref().map(|r| r.describe()).unwrap_or_else(|| "full speed".into()));
    *lab = Some((rule, Instant::now()));
}

/// One client, as the test page shows it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientReading {
    pub name: String,
    pub pid: u32,
    /// "front", "previous", "next" / "behind" (in the cycle you're pressing through), "loading",
    /// "waiting" (for a loading slot), "awake" (the group you're cycling, or a hovered preview),
    /// "visible" (you can see it on a screen) or "parked".
    pub state: String,
    /// Percent of the whole CPU over the last second.
    pub cpu: f32,
    /// Its memory in RAM (working set), MB.
    pub memory_mb: u32,
    /// Its own memory in total (committed), MB.
    pub commit_mb: u32,
    pub fps: Option<f32>,
    /// The hard cap on it right now, percent.
    pub cap: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Readings {
    pub clients: Vec<ClientReading>,
    /// The whole PC's CPU use, percent.
    pub pc_cpu: f32,
    /// RAM in use / installed, MB.
    pub ram_used_mb: u32,
    pub ram_total_mb: u32,
    /// What parked clients get right now.
    pub rule: String,
    pub testing: bool,
    pub threads: u32,
}

static READINGS: Mutex<Option<Readings>> = Mutex::new(None);
/// The test page is open and wants frame counts.
static COUNT_FRAMES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The latest readings (every second). Also keeps a tried rule alive while the page is open.
#[tauri::command]
pub fn client_power_readings(count_frames: Option<bool>) -> Readings {
    if let Some(lab) = LAB.lock().unwrap().as_mut() {
        lab.1 = Instant::now();
    }
    COUNT_FRAMES.store(count_frames.unwrap_or(false), std::sync::atomic::Ordering::SeqCst);
    LAST_ASKED.lock().unwrap().replace(Instant::now());
    READINGS.lock().unwrap().clone().unwrap_or_default()
}

static LAST_ASKED: Mutex<Option<Instant>> = Mutex::new(None);

fn page_open() -> bool {
    LAST_ASKED.lock().unwrap().is_some_and(|t| t.elapsed() < LAB_TIMEOUT)
}

/// A test result: what was tried, how the sound was, and the readings at that moment.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestResult {
    pub at: u64,
    pub rule: String,
    pub sound: String,
    #[serde(default)]
    pub note: String,
    pub parked: u32,
    pub parked_cpu: f32,
    pub front_cpu: f32,
    pub pc_cpu: f32,
    pub ram_used_mb: u32,
    pub parked_fps: Option<f32>,
    /// What the sound check heard from one parked client during the test.
    #[serde(default)]
    pub sound_check: Option<crate::soundcheck::SoundCheck>,
}

fn results_path(app: &AppHandle) -> Option<std::path::PathBuf> {
    crate::shared::app_config(app, LAB_FILE)
}

#[tauri::command]
pub fn client_power_results(app: AppHandle) -> Vec<TestResult> {
    results_path(&app).and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Write down how the sound was with what's being tried now.
#[tauri::command]
pub fn client_power_note(app: AppHandle, sound: String, note: Option<String>) -> Result<Vec<TestResult>, String> {
    let r = READINGS.lock().unwrap().clone().unwrap_or_default();
    let parked: Vec<&ClientReading> = r.clients.iter().filter(|c| c.state == "parked").collect();
    let fps: Vec<f32> = parked.iter().filter_map(|c| c.fps).collect();
    let result = TestResult {
        at: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        rule: r.rule.clone(),
        sound: sound.chars().take(20).collect(),
        note: note.unwrap_or_default().chars().take(300).collect(),
        parked: parked.len() as u32,
        parked_cpu: parked.iter().map(|c| c.cpu).sum(),
        front_cpu: r.clients.iter().filter(|c| c.state == "front").map(|c| c.cpu).sum(),
        pc_cpu: r.pc_cpu,
        ram_used_mb: r.ram_used_mb,
        parked_fps: (!fps.is_empty()).then(|| fps.iter().sum::<f32>() / fps.len() as f32),
        sound_check: crate::soundcheck::now().filter(|c| c.seconds > 0.0),
    };
    log::info!(
        "client power test result: {} | sound {} | {} parked use {:.1}% CPU, avg {} fps | front {:.1}% | PC {:.0}% CPU, RAM {} MB{}",
        result.rule,
        result.sound,
        result.parked,
        result.parked_cpu,
        result.parked_fps.map(|f| format!("{f:.1}")).unwrap_or_else(|| "?".into()),
        result.front_cpu,
        result.pc_cpu,
        result.ram_used_mb,
        if result.note.is_empty() { String::new() } else { format!(" | {}", result.note) }
    );
    if let Some(c) = &result.sound_check {
        log::info!(
            "client power test sound check: {} for {:.0} s: {} dropouts ({:.1} a minute, {:.2}% of the time), sound {:.0}% of the time, {} glitch marks",
            c.name,
            c.seconds,
            c.dropouts,
            c.dropouts_per_min,
            c.dropout_pct,
            c.audible_pct,
            c.glitches
        );
    }
    let mut all = client_power_results(app.clone());
    all.push(result);
    if all.len() > 200 {
        all.drain(..all.len() - 200);
    }
    let path = results_path(&app).ok_or("no settings folder")?;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(path, serde_json::to_string_pretty(&all).unwrap_or_default()).map_err(|e| e.to_string())?;
    Ok(all)
}

// ---- The pedal ----

/// How long the group you're cycling stays awake after the last press.
const AWAKE_FOR: Duration = Duration::from_secs(120);
/// Clients the pedal woke: pid → until when they stay awake.
static AWAKE: Mutex<Option<HashMap<u32, Instant>>> = Mutex::new(None);
static AWAKE_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// 28 Nov: called by the pedal / cycle hotkey before it brings `target` forward. The target is
/// woken at once (full speed, all threads) instead of on the watcher's next look, and the rest of
/// the group stays awake for a while so pressing through it doesn't hit parked clients.
/// 30 Nov (Tsa: "get rid of that minimize thing"): the minimize-after-loading test is off for
/// everyone (it used more memory and blanked previews); the code stays for a later try.
const MINIMIZE_TEST: bool = false;

/// 8 Dec (Tsa: "light up the characters in front and behind the focused client"): the clients
/// next and behind in the cycle you last pressed through (pid, "next" / "behind"). They run at
/// full speed until the next press, so either pedal direction lands on a client already awake.
static NEIGHBOURS: Mutex<Vec<(u32, &'static str)>> = Mutex::new(Vec::new());

/// Next and behind `target` in `group` (cycle order, wrapping): (next, behind) positions.
pub fn neighbours_of(len: usize, i: usize) -> Option<(usize, usize)> {
    match len {
        0 | 1 => None,
        _ => Some(((i + 1) % len, (i + len - 1) % len)),
    }
}

/// Wake one client at once (full speed, all threads): the pedal's target, its neighbours, a
/// hovered preview.
fn wake_now(pid: u32) {
    let mut guard = STATE.lock().unwrap();
    let state = guard.get_or_insert_with(HashMap::new);
    if state.get(&pid).is_some_and(Option::is_some) {
        imp::set(pid, None, None);
        state.insert(pid, None);
    }
}

/// How long a hovered preview's client stays awake.
const HOVER_FOR: Duration = Duration::from_secs(20);

/// 8 Dec (Tsa: "just mousing over a preview to wake that client up"): the mouse came onto a
/// client's preview: wake that client now, so a click on it switches to a client already running
/// at full speed.
pub fn hover(target: isize) {
    let Some(pid) = imp::pid_of_window(target) else { return };
    {
        let mut awake = AWAKE.lock().unwrap();
        let awake = awake.get_or_insert_with(HashMap::new);
        let until = Instant::now() + HOVER_FOR;
        let entry = awake.entry(pid).or_insert(until);
        *entry = (*entry).max(until);
    }
    wake_now(pid);
}

pub fn pedal(target: isize, group: &[isize]) {
    let until = Instant::now() + AWAKE_FOR;
    // Next and behind it in the cycle (open clients only, as `group` lists them).
    let near: Vec<(u32, &'static str)> = group
        .iter()
        .position(|h| *h == target)
        .and_then(|i| neighbours_of(group.len(), i))
        .map(|(n, b)| [(group[n], "next"), (group[b], "behind")].into_iter().filter(|(h, _)| *h != target).filter_map(|(h, what)| imp::pid_of_window(h).map(|p| (p, what))).collect())
        .unwrap_or_default();
    *NEIGHBOURS.lock().unwrap() = near.clone();
    for (pid, _) in &near {
        wake_now(*pid);
    }
    let group_too = AWAKE_ON.load(std::sync::atomic::Ordering::Relaxed);
    let target_pid = imp::pid_of_window(target);
    {
        let mut awake = AWAKE.lock().unwrap();
        let awake = awake.get_or_insert_with(HashMap::new);
        if group_too {
            // 28 Nov: a big group (DailyLogin's 33) kept wholly awake used the whole PC; it
            // keeps only the clients around the one you're on (4 each way) awake.
            let near: Vec<isize> = match group.iter().position(|h| *h == target) {
                Some(i) if group.len() > 12 => (0..9).map(|k| group[(i + group.len() * 2 + k - 4) % group.len()]).collect(),
                _ => group.to_vec(),
            };
            let near_pids: Vec<u32> = near.iter().filter_map(|h| imp::pid_of_window(*h)).collect();
            // dev.311: and only those: the ones you've moved past go back to sleep at once
            // (28 Nov: cycling all 33 once woke every one of them for 2 minutes, PC at 100%).
            if group.len() > 12 {
                for pid in group.iter().filter_map(|h| imp::pid_of_window(*h)) {
                    if !near_pids.contains(&pid) {
                        awake.remove(&pid);
                    }
                }
            }
            for pid in near_pids {
                awake.insert(pid, until);
            }
        }
        if let Some(pid) = target_pid {
            awake.insert(pid, until.max(Instant::now() + Duration::from_secs(3)));
        }
    }
    if let Some(pid) = target_pid {
        let mut guard = STATE.lock().unwrap();
        let state = guard.get_or_insert_with(HashMap::new);
        if state.get(&pid).is_some_and(Option::is_some) {
            imp::set(pid, None, None);
            state.insert(pid, None);
        }
    }
}

fn awake_now() -> Vec<u32> {
    let mut guard = AWAKE.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    map.retain(|_, until| *until > Instant::now());
    map.keys().copied().collect()
}

/// The longest a client waits paused for its turn.
const PAUSE_AT_MOST: Duration = Duration::from_secs(240);

/// Memory a client needs while it loads (Tsa's PC, 28 Nov: about 1–1.5 GB each).
const LOAD_MB: u32 = 1300;
/// Memory kept free for Windows and everything else.
const RESERVE_MB: u32 = 3000;

/// dev.310: how many clients may load at full speed at once: as many as the free memory has
/// room for (on top of the ones already loading), at most one per CPU thread; none past 95%
/// used, one past 90%. 28 Nov: a fixed 4 was slower than letting 17 load at once (each still
/// took about 23 s), while memory stayed under 85%.
///
/// `young`: clients given a slot in the last `YOUNG` seconds, whose memory hasn't shown up in
/// the reading yet (dev.314: without this, a second with room for one more handed out a slot
/// every tick: 11 loading at once and the memory hit 100%).
pub fn launch_slots(in_slot: usize, young: usize, ram_pct: f32, free_mb: u32, threads: u32) -> usize {
    // dev.322: never none while nothing is loading: with the memory past 95% the last client of
    // a launch waited, paused, until its 4 minutes ran out.
    if ram_pct > 95.0 {
        return usize::from(in_slot == 0);
    }
    if ram_pct > 90.0 {
        return 1;
    }
    let room = ((free_mb.saturating_sub(RESERVE_MB) / LOAD_MB) as usize).saturating_sub(young);
    (in_slot + room).clamp(2, (threads as usize).max(2))
}

/// How long a new slot's memory is counted as still on its way.
const YOUNG: Duration = Duration::from_secs(15);

// ---- The watcher ----

/// What the loop has done to each client: pid → the rule it's parked with (None: full speed).
static STATE: Mutex<Option<HashMap<u32, Option<Rule>>>> = Mutex::new(None);

/// Start the watcher (Peepshow, or the Devils app when Peepshow isn't running).
pub fn start(app: &AppHandle) {
    imp::release_leftovers();
    // A client left paused by a Peepshow that closed or crashed mid-launch: unpause it.
    for (_, handle) in crate::clipboard::open_clients() {
        if let Some(pid) = imp::pid_of_window(handle) {
            imp::pause(pid, false);
        }
    }
    let app = app.clone();
    std::thread::Builder::new()
        .name("client-power".into())
        .spawn(move || {
            let mut recent: Vec<u32> = Vec::new();
            let mut last_trim = Instant::now();
            // A client starting up loads at full speed for its first minute (a capped client
            // took ages to reach the character screen), then is parked and trimmed.
            let mut first_seen: HashMap<u32, Instant> = HashMap::new();
            let mut meter = imp::Meter::default();
            let mut last_reading = Instant::now();
            // The frame-rate limiter: each parked client's current cap (hundredths of a percent).
            let mut fps_caps: HashMap<u32, u32> = HashMap::new();
            // 28 Nov: loading ends early once a client goes quiet (it reached the login screen).
            let mut quiet_secs: HashMap<u32, u32> = HashMap::new();
            // 28 Nov (dev.306): loading slots. Only a few clients load at full speed at once
            // (33 at once filled the RAM); the rest wait, parked, for a slot. A slot is given
            // back when the client goes quiet or its memory stops growing (it's at the login
            // screen), or after WARM_UP at most.
            let mut slot_since: HashMap<u32, Instant> = HashMap::new();
            let mut last_mem: HashMap<u32, u32> = HashMap::new();
            let mut stable_secs: HashMap<u32, u32> = HashMap::new();
            let mut ram_pct: f32 = 0.0;
            let mut ram_free_mb: u32 = u32::MAX;
            // dev.310: a line in the log every 10 s while clients load (slots, memory).
            let mut last_launch_note = Instant::now();
            // Clients paused while they wait their turn (pid → since when), and ones that waited
            // too long (never paused again).
            let mut paused: HashMap<u32, Instant> = HashMap::new();
            // Clients minimized once after loading (never again, so one you restore stays up).
            let mut minimized_once: std::collections::HashSet<u32> = std::collections::HashSet::new();
            let mut no_pause: std::collections::HashSet<u32> = std::collections::HashSet::new();
            let mut loaded: std::collections::HashSet<u32> = std::collections::HashSet::new();
            let mut boosted: std::collections::HashSet<u32> = std::collections::HashSet::new();
            // dev.325: the limiter's last step ("auto" / "target").
            let mut last_step = Instant::now();
            // 8 Dec: making room (other programs' memory handed back) when a launch starts.
            let mut was_launching = false;
            let mut made_room_at: Option<Instant> = None;
            loop {
                std::thread::sleep(Duration::from_millis(150));
                if !crate::clienttools::on() && crate::clienttools::peepshow_owns() {
                    continue;
                }
                let power = load(&app);
                AWAKE_ON.store(power.awake, std::sync::atomic::Ordering::Relaxed);
                let lab = lab_rule();
                let testing = lab.is_some();
                let mut rule = lab.unwrap_or_else(|| power.rule());
                let awake = awake_now();
                let on_screen = if power.visible { imp::on_screen(&crate::clipboard::open_clients().into_iter().map(|(_, h)| h).collect::<Vec<_>>()) } else { Default::default() };
                let clients: Vec<(String, isize, u32)> = crate::clipboard::open_clients().into_iter().filter_map(|(n, h)| imp::pid_of_window(h).map(|p| (n, h, p))).collect();
                let pids: Vec<u32> = clients.iter().map(|c| c.2).collect();
                let front = imp::pid_of_window(crate::clipboard::foreground_handle());
                if let Some(f) = front.filter(|f| pids.contains(f)) {
                    if recent.first() != Some(&f) {
                        recent.retain(|p| *p != f);
                        recent.insert(0, f);
                        recent.truncate(2);
                    }
                }
                let trim_now = (power.trim || power.trim_logins) && last_trim.elapsed() > Duration::from_secs(120);
                // Whose memory may be handed back: everyone's (trim), or login screens' only.
                let may_trim = |pid: &u32| power.trim || (power.trim_logins && clients.iter().any(|(n, _, p)| p == pid && crate::clipboard::is_login_label(n)));
                if trim_now {
                    last_trim = Instant::now();
                }
                first_seen.retain(|pid, _| pids.contains(pid));
                fps_caps.retain(|pid, _| pids.contains(pid));
                quiet_secs.retain(|pid, _| pids.contains(pid));
                slot_since.retain(|pid, _| pids.contains(pid));
                last_mem.retain(|pid, _| pids.contains(pid));
                stable_secs.retain(|pid, _| pids.contains(pid));
                loaded.retain(|pid| pids.contains(pid));
                paused.retain(|pid, _| pids.contains(pid));
                no_pause.retain(|pid| pids.contains(pid));
                boosted.retain(|pid| pids.contains(pid));
                minimized_once.retain(|pid| pids.contains(pid));
                let second = last_reading.elapsed() >= Duration::from_secs(1);
                let fps_method = rule.as_ref().is_some_and(|r| r.method == "fps");
                // Loading pipeline: clients already running a while when first seen count as
                // loaded; a slot that ran WARM_UP is over; free slots go to the oldest waiting.
                for pid in &pids {
                    if !first_seen.contains_key(pid) {
                        first_seen.insert(*pid, Instant::now());
                        if imp::age(*pid).is_some_and(|a| a > Duration::from_secs(120)) {
                            loaded.insert(*pid);
                        }
                    }
                    if slot_since.get(pid).is_some_and(|t| t.elapsed() >= WARM_UP) && loaded.insert(*pid) {
                        log::info!("client power: client {pid} had its loading slot for {} s", WARM_UP.as_secs());
                    }
                }
                let mut waiting: Vec<u32> = pids.iter().copied().filter(|p| !loaded.contains(p)).collect();
                waiting.sort_by_key(|p| first_seen.get(p).copied());
                let launching_now = !waiting.is_empty();
                if power.make_room && power.launching && launching_now && (!was_launching || (ram_pct > 90.0 && made_room_at.is_none_or(|t| t.elapsed() > Duration::from_secs(60)))) {
                    made_room_at = Some(Instant::now());
                    let mut skip = pids.clone();
                    skip.push(std::process::id());
                    let why = if was_launching { "memory past 90%" } else { "a launch started" };
                    std::thread::spawn(move || {
                        let (count, freed) = imp::trim_others(&skip);
                        log::info!("client power: made room ({why}): {count} other programs handed back {:.1} GB", freed as f32 / 1024.0);
                    });
                }
                was_launching = launching_now;
                let in_slot = waiting.iter().filter(|p| slot_since.contains_key(p)).count();
                let slots = if power.launching { launch_slots(in_slot, slot_since.iter().filter(|(p, t)| !loaded.contains(*p) && t.elapsed() < YOUNG).count(), ram_pct, ram_free_mb, imp::threads()) } else { usize::MAX };
                // One new slot per tick at most, so the memory reading can catch up.
                let next: Vec<u32> = waiting.iter().copied().filter(|p| !slot_since.contains_key(p)).take(slots.saturating_sub(in_slot).min(1)).collect();
                for pid in next {
                    slot_since.insert(pid, Instant::now());
                }
                let neighbours: Vec<(u32, &'static str)> = NEIGHBOURS.lock().unwrap().clone();
                let states: Vec<(u32, &'static str)> = pids
                    .iter()
                    .map(|pid| {
                        let state = if Some(*pid) == recent.first().copied() {
                            "front"
                        } else if recent.contains(pid) {
                            "previous"
                        } else if let Some(what) = loaded.contains(pid).then(|| neighbours.iter().find(|(p, _)| p == pid).map(|(_, w)| *w)).flatten() {
                            what
                        } else if !loaded.contains(pid) && slot_since.contains_key(pid) {
                            "loading"
                        } else if !loaded.contains(pid) {
                            "waiting"
                        } else if awake.contains(pid) {
                            "awake"
                        } else if clients.iter().any(|(_, h, p)| p == pid && on_screen.contains(h)) {
                            "visible"
                        } else {
                            "parked"
                        };
                        (*pid, state)
                    })
                    .collect();
                // Launching mode: a client waiting its turn is paused and its memory handed back;
                // it's unpaused the moment its turn comes (or after PAUSE_AT_MOST, whatever
                // happens). Only EVE's own program is ever a client here (see clipboard).
                for (pid, state) in &states {
                    let wait = *state == "waiting" && power.launching && rule.is_some() && !no_pause.contains(pid);
                    match (wait, paused.get(pid).copied()) {
                        (true, None) => {
                            imp::pause(*pid, true);
                            imp::trim(*pid);
                            paused.insert(*pid, Instant::now());
                        }
                        (true, Some(since)) if since.elapsed() > PAUSE_AT_MOST => {
                            imp::pause(*pid, false);
                            paused.remove(pid);
                            no_pause.insert(*pid);
                            log::info!("client power: client {pid} waited {} minutes paused: running it", PAUSE_AT_MOST.as_secs() / 60);
                        }
                        (false, Some(_)) => {
                            imp::pause(*pid, false);
                            paused.remove(pid);
                        }
                        _ => {}
                    }
                }
                if power.launching && second && !waiting.is_empty() && last_launch_note.elapsed() >= Duration::from_secs(10) {
                    last_launch_note = Instant::now();
                    let loading = states.iter().filter(|(_, s)| *s == "loading").count();
                    log::info!(
                        "client power: launching: {loading} loading, {} waiting ({} paused), {} loaded; memory {ram_pct:.0}% used, {:.1} GB free",
                        waiting.len() - loading,
                        paused.len(),
                        pids.len() - waiting.len(),
                        ram_free_mb as f32 / 1024.0
                    );
                }
                // While clients are loading, parked ones that share threads get just one, so the
                // loading ones have the rest of the PC.
                let any_loading = states.iter().any(|(_, s)| *s == "loading" || *s == "waiting");
                if any_loading {
                    if let Some(r) = rule.as_mut().filter(|r| r.method == "cores") {
                        r.cores = 1;
                    }
                }
                // Minimize clients once loaded and parked (when chosen).
                if MINIMIZE_TEST && power.minimize {
                    for (pid, state) in &states {
                        if *state == "parked" && loaded.contains(pid) && minimized_once.insert(*pid) {
                            if let Some((name, handle, _)) = clients.iter().find(|c| c.2 == *pid) {
                                imp::minimize(*handle);
                                log::info!("client power: {name} loaded and parked: minimized");
                            }
                        }
                    }
                }
                // Loading clients: above-normal priority until they're loaded.
                if rule.is_some() {
                    for (pid, state) in &states {
                        if *state == "loading" && boosted.insert(*pid) {
                            imp::boost(*pid, true);
                        } else if *state != "loading" && boosted.remove(pid) {
                            imp::boost(*pid, false);
                        }
                    }
                }
                {
                    let mut guard = STATE.lock().unwrap();
                    let state_map = guard.get_or_insert_with(HashMap::new);
                    state_map.retain(|pid, _| pids.contains(pid));
                    for (pid, state) in &states {
                        let waiting = *state == "waiting" && rule.is_some();
                        let parked = (*state == "parked" || *state == "waiting") && rule.is_some();
                        let want = if parked { rule.clone() } else { None };
                        // A client never parked and still not: leave it as it is (don't touch
                        // the priority of clients when this is off).
                        if want.is_none() && !state_map.contains_key(pid) {
                            state_map.insert(*pid, None);
                        }
                        if state_map.get(pid) != Some(&want) {
                            let start_cap = want.as_ref().filter(|r| r.method == "fps").map(|_| *fps_caps.entry(*pid).or_insert(400));
                            imp::set(*pid, want.as_ref(), start_cap);
                            // Just parked: hand its memory back now, not in two minutes (not a
                            // client still waiting to load).
                            if parked && !waiting && may_trim(pid) {
                                imp::trim(*pid);
                            }
                            state_map.insert(*pid, want);
                        }
                        if parked && !waiting && trim_now && may_trim(pid) {
                            imp::trim(*pid);
                        }
                    }
                    if rule.is_none() && state_map.values().any(Option::is_some) {
                        imp::release_all_in(state_map);
                    }
                }
                // Frame counts: for the limiter (parked clients) and the test page (everyone).
                // "target" counts three parked clients' frames (enough for an average).
                let target_mode = power.level == "target" && !testing;
                let mut sample: Vec<u32> = states.iter().filter(|(_, s)| *s == "parked").map(|(p, _)| *p).collect();
                sample.sort_unstable();
                sample.truncate(3);
                let counting: Vec<isize> = clients
                    .iter()
                    .filter(|(_, _, pid)| {
                        (page_open() && COUNT_FRAMES.load(std::sync::atomic::Ordering::SeqCst))
                            || (fps_method && states.iter().any(|(p, s)| p == pid && *s == "parked"))
                            || (target_mode && sample.contains(pid))
                    })
                    .map(|c| c.1)
                    .collect();
                crate::fpsmeter::watch(&counting);
                if !second {
                    continue;
                }
                last_reading = Instant::now();
                // dev.325: our frame limiter's step, every 5 s, not while clients load (they
                // already squeeze parked ones to one thread) or while the test page tries things.
                if (power.level == "auto" || power.level == "target") && !testing && !any_loading && last_step.elapsed() >= Duration::from_secs(5) {
                    last_step = Instant::now();
                    let fps: Vec<f32> = clients.iter().filter(|c| sample.contains(&c.2)).filter_map(|c| crate::fpsmeter::fps(c.1)).collect();
                    let avg = (!fps.is_empty()).then(|| fps.iter().sum::<f32>() / fps.len() as f32);
                    let now = DYN_THREADS.load(std::sync::atomic::Ordering::Relaxed);
                    let all = imp::threads().max(1);
                    let next = next_threads(now, all, &power.level, power.target_fps, avg, meter.pc_cpu(), ram_pct);
                    if next != now {
                        DYN_THREADS.store(next, std::sync::atomic::Ordering::Relaxed);
                        log::info!(
                            "client power: {}: parked clients now share {next} of {all} threads (PC {:.0}%, memory {ram_pct:.0}%{})",
                            power.level,
                            meter.pc_cpu(),
                            avg.map(|a| format!(", parked {a:.1} fps, aiming at {}", power.target_fps)).unwrap_or_default()
                        );
                    }
                }
                // The limiter: nudge each parked client's cap toward its frame rate.
                if let Some(r) = rule.as_ref().filter(|r| r.method == "fps") {
                    for (_, handle, pid) in &clients {
                        if !states.iter().any(|(p, s)| p == pid && *s == "parked") {
                            continue;
                        }
                        let Some(fps) = crate::fpsmeter::fps(*handle) else { continue };
                        let cap = fps_caps.entry(*pid).or_insert(400);
                        let next = next_cap(*cap, fps, r.fps as f32);
                        if next != *cap {
                            *cap = next;
                            imp::rate_of(*pid, Some(next));
                        }
                    }
                }
                // Readings, for the test page.
                let cpu = meter.sample(&pids);
                // A loading client using under 1.5% of the PC for 3 seconds in a row (after its
                // first 12) has reached the login screen: its loading time is over.
                // ...or whose memory has stopped growing for 4 seconds (at the login screen
                // it draws, so it isn't always quiet, but it no longer loads).
                let mems: HashMap<u32, (u32, u32)> = pids.iter().map(|p| (*p, imp::memory(*p))).collect();
                for (pid, state) in &states {
                    let ws = mems.get(pid).map(|m| m.0).unwrap_or(0);
                    let before = last_mem.insert(*pid, ws);
                    if *state != "loading" && !(slot_since.contains_key(pid) && !loaded.contains(pid)) {
                        continue;
                    }
                    let age = slot_since.get(pid).map(|t| t.elapsed()).unwrap_or_default();
                    let quiet = cpu.get(pid).is_some_and(|c| *c < 1.5) && age > Duration::from_secs(8);
                    let n = quiet_secs.entry(*pid).or_insert(0);
                    *n = if quiet { *n + 1 } else { 0 };
                    let steady = age > Duration::from_secs(8) && ws > 400 && before.is_some_and(|b| b.abs_diff(ws) < 20);
                    let m = stable_secs.entry(*pid).or_insert(0);
                    *m = if steady { *m + 1 } else { 0 };
                    if (*n >= 3 || *m >= 4) && loaded.insert(*pid) {
                        let since = first_seen.get(pid).map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
                        log::info!("client power: client {pid} loaded: {:.0} s in its slot, {since:.0} s since it opened", age.as_secs_f32());
                    }
                }

                let (ram_used_mb, ram_total_mb) = imp::ram();
                if ram_total_mb > 0 {
                    ram_pct = ram_used_mb as f32 / ram_total_mb as f32 * 100.0;
                    ram_free_mb = ram_total_mb.saturating_sub(ram_used_mb);
                }
                let readings = Readings {
                    clients: clients
                        .iter()
                        .map(|(name, handle, pid)| {
                            let state = states.iter().find(|(p, _)| p == pid).map(|s| s.1).unwrap_or("parked");
                            let (memory_mb, commit_mb) = mems.get(pid).copied().unwrap_or((0, 0));
                            let parked_rule = (state == "parked").then_some(rule.as_ref()).flatten();
                            ClientReading {
                                name: name.clone(),
                                pid: *pid,
                                state: state.into(),
                                cpu: cpu.get(pid).copied().unwrap_or(0.0),
                                memory_mb,
                                commit_mb,
                                fps: crate::fpsmeter::fps(*handle),
                                cap: parked_rule.and_then(|r| match r.method.as_str() {
                                    "cap" => Some(r.cap as f32 / 100.0),
                                    "fps" => fps_caps.get(pid).map(|c| *c as f32 / 100.0),
                                    _ => None,
                                }),
                            }
                        })
                        .collect(),
                    pc_cpu: meter.pc_cpu(),
                    ram_used_mb,
                    ram_total_mb,
                    rule: rule.as_ref().map(|r| r.describe()).unwrap_or_else(|| "full speed".into()),
                    testing,
                    threads: imp::threads(),
                };
                *READINGS.lock().unwrap() = Some(readings);
            }
        })
        .ok();
}

/// The frame-rate limiter's step: a cap (hundredths of a percent) moved toward the target frame
/// rate. Small steps near the target, bigger ones far from it; never under 0.2% or over 25%.
pub fn next_cap(cap: u32, fps: f32, target: f32) -> u32 {
    if target <= 0.0 {
        return cap;
    }
    let ratio = fps / target;
    let factor = if ratio > 1.5 {
        0.7
    } else if ratio > 1.15 {
        0.9
    } else if ratio < 0.5 {
        1.5
    } else if ratio < 0.85 {
        1.12
    } else {
        1.0
    };
    ((cap as f32 * factor).round() as u32).clamp(20, 2500)
}

/// Lift every cap (the app is closing), and unpause every client.
pub fn release_all() {
    for (_, handle) in crate::clipboard::open_clients() {
        if let Some(pid) = imp::pid_of_window(handle) {
            imp::pause(pid, false);
        }
    }
    imp::release_all();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limiter_steps_threads() {
        // auto: room → one more; busy → one fewer; in between → stays; never under 1 or over all.
        assert_eq!(next_threads(2, 12, "auto", 10, None, 40.0, 60.0), 3);
        assert_eq!(next_threads(12, 12, "auto", 10, None, 40.0, 60.0), 12);
        assert_eq!(next_threads(4, 12, "auto", 10, None, 90.0, 60.0), 3);
        assert_eq!(next_threads(1, 12, "auto", 10, None, 99.0, 60.0), 1);
        assert_eq!(next_threads(3, 12, "auto", 10, None, 70.0, 60.0), 3);
        assert_eq!(next_threads(3, 12, "auto", 10, None, 40.0, 90.0), 3);
        // target: too few frames → more threads; too many → fewer; close → stays.
        assert_eq!(next_threads(2, 12, "target", 20, Some(11.0), 50.0, 60.0), 3);
        assert_eq!(next_threads(4, 12, "target", 10, Some(35.0), 50.0, 60.0), 3);
        assert_eq!(next_threads(2, 12, "target", 10, Some(11.0), 50.0, 60.0), 2);
        assert_eq!(next_threads(2, 12, "target", 10, None, 50.0, 60.0), 2);
        // a PC at its limit always gets room back.
        assert_eq!(next_threads(5, 12, "target", 30, Some(5.0), 95.0, 60.0), 4);
    }

    #[test]
    fn launch_slots_follow_free_memory() {
        // Plenty free: one per 1.3 GB above the 3 GB kept back, at most one per thread.
        assert_eq!(launch_slots(0, 0, 40.0, 19_000, 12), 12);
        assert_eq!(launch_slots(0, 0, 70.0, 9_000, 12), 4);
        assert_eq!(launch_slots(3, 0, 80.0, 5_600, 12), 5);
        // Slots handed out moments ago use up the room the reading still shows.
        assert_eq!(launch_slots(3, 2, 80.0, 5_600, 12), 3);
        assert_eq!(launch_slots(6, 6, 70.0, 9_000, 12), 6);
        // Tight: still two, then one past 90%, none past 95%.
        assert_eq!(launch_slots(0, 0, 88.0, 3_500, 12), 2);
        assert_eq!(launch_slots(4, 0, 92.0, 2_000, 12), 1);
        assert_eq!(launch_slots(4, 0, 96.0, 1_000, 12), 0);
        assert_eq!(launch_slots(0, 0, 98.0, 500, 12), 1);
    }

    #[test]
    fn limiter_moves_toward_the_target() {
        assert!(next_cap(400, 30.0, 5.0) < 400);
        assert!(next_cap(400, 2.0, 5.0) > 400);
        assert_eq!(next_cap(400, 5.2, 5.0), 400);
        assert_eq!(next_cap(20, 30.0, 5.0), 20);
        assert_eq!(next_cap(2500, 1.0, 30.0), 2500);
    }

    #[test]
    fn rules_are_tidied_and_described() {
        let r = Rule { method: "bogus".into(), cap: 0, weight: 40, cores: 0, fps: 0, priority: "x".into(), eco: false }.tidy();
        assert_eq!(r.method, "none");
        assert_eq!((r.cap, r.weight, r.cores, r.fps), (20, 9, 1, 1));
        assert_eq!(r.priority, "below");
        assert_eq!(Rule::capped(150).describe(), "hard cap 1.5%, below priority, efficiency mode");
    }

    #[test]
    fn old_settings_still_read() {
        let p: Power = serde_json::from_str(r#"{"level":"max","trim":true,"mute":true}"#).unwrap();
        assert_eq!(p.rule(), Some(Rule::threads(1)));
        assert!(p.trim);
        // A file from before 8 Dec: login screens' memory is handed back by default, and room
        // is made when a launch starts.
        assert!(p.trim_logins);
        assert!(p.make_room);
    }

    #[test]
    fn next_and_behind_wrap_round_the_cycle() {
        assert_eq!(neighbours_of(1, 0), None);
        assert_eq!(neighbours_of(2, 0), Some((1, 1)));
        assert_eq!(neighbours_of(5, 0), Some((1, 4)));
        assert_eq!(neighbours_of(5, 4), Some((0, 3)));
        assert!(keep_resident("exefile.exe") && keep_resident("dwm.exe") && !keep_resident("discord.exe"));
    }
}

#[cfg(windows)]
mod imp {
    use super::Rule;
    use std::collections::{HashMap, HashSet};
    use std::ffi::c_void;
    use std::sync::Mutex;
    use std::time::Instant;

    type Handle = *mut c_void;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    impl FileTime {
        fn ticks(self) -> u64 {
            ((self.high as u64) << 32) | self.low as u64
        }
    }

    #[repr(C)]
    #[derive(Default)]
    struct MemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set: usize,
        working_set: usize,
        quota_peak_paged: usize,
        quota_paged: usize,
        quota_peak_non_paged: usize,
        quota_non_paged: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[repr(C)]
    #[derive(Default)]
    struct MemoryStatus {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn CloseHandle(h: Handle) -> i32;
        fn CreateJobObjectW(attrs: *const c_void, name: *const u16) -> Handle;
        fn OpenJobObjectW(access: u32, inherit: i32, name: *const u16) -> Handle;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn SetInformationJobObject(job: Handle, class: u32, info: *const c_void, len: u32) -> i32;
        fn SetPriorityClass(process: Handle, class: u32) -> i32;
        fn SetProcessInformation(process: Handle, class: u32, info: *const c_void, len: u32) -> i32;
        fn GetProcessAffinityMask(process: Handle, mine: *mut usize, system: *mut usize) -> i32;
        fn SetProcessAffinityMask(process: Handle, mask: usize) -> i32;
        fn GetProcessTimes(process: Handle, created: *mut FileTime, exited: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
        fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
        fn K32EmptyWorkingSet(process: Handle) -> i32;
        fn K32EnumProcesses(pids: *mut u32, bytes: u32, needed: *mut u32) -> i32;
        fn QueryFullProcessImageNameW(process: Handle, flags: u32, name: *mut u16, size: *mut u32) -> i32;
        fn K32GetProcessMemoryInfo(process: Handle, counters: *mut MemoryCounters, size: u32) -> i32;
        fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
    }
    #[link(name = "user32")]
    extern "system" {
        fn GetWindowThreadProcessId(hwnd: Handle, pid: *mut u32) -> u32;
    }

    const PROCESS_TERMINATE: u32 = 0x0001;
    const PROCESS_VM_READ: u32 = 0x0010;
    const PROCESS_SET_QUOTA: u32 = 0x0100;
    const PROCESS_SET_INFORMATION: u32 = 0x0200;
    const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const JOB_OBJECT_ALL_ACCESS: u32 = 0x1F_001F;
    const JOB_CPU_RATE: u32 = 15; // JobObjectCpuRateControlInformation
    const CPU_RATE_ENABLE: u32 = 0x1;
    const CPU_RATE_WEIGHT_BASED: u32 = 0x2;
    const CPU_RATE_HARD_CAP: u32 = 0x4;
    const NORMAL_PRIORITY: u32 = 0x20;
    const IDLE_PRIORITY: u32 = 0x40;
    const BELOW_NORMAL_PRIORITY: u32 = 0x4000;
    const PROCESS_POWER_THROTTLING: u32 = 4;
    const THROTTLE_EXECUTION_SPEED: u32 = 0x1;

    #[repr(C)]
    struct CpuRate {
        flags: u32,
        /// The cap (hundredths of a percent) or, weight-based, the weight (1–9).
        value: u32,
    }

    #[repr(C)]
    struct Throttle {
        version: u32,
        control: u32,
        state: u32,
    }

    /// Our job per client (pid → job handle, kept open while the client runs).
    static JOBS: Mutex<Option<HashMap<u32, isize>>> = Mutex::new(None);
    /// Clients whose CPU threads we limited ("cores"), to give them all back.
    static PINNED: Mutex<Option<HashSet<u32>>> = Mutex::new(None);

    fn name(pid: u32) -> Vec<u16> {
        format!("DevilsRage-EVE-{pid}").encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn pid_of_window(handle: isize) -> Option<u32> {
        if handle == 0 {
            return None;
        }
        let mut pid = 0u32;
        // SAFETY: only reads which process owns the window.
        unsafe { GetWindowThreadProcessId(handle as Handle, &mut pid) };
        (pid != 0).then_some(pid)
    }

    pub fn threads() -> u32 {
        std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1)
    }

    fn rate(job: Handle, flags: u32, value: u32) {
        let info = CpuRate { flags, value };
        // SAFETY: our job handle and a correctly sized struct.
        unsafe { SetInformationJobObject(job, JOB_CPU_RATE, &info as *const CpuRate as *const c_void, std::mem::size_of::<CpuRate>() as u32) };
    }

    /// The client's job (made and the client put in it the first time).
    fn job_of(pid: u32, process: Handle) -> Option<Handle> {
        let mut jobs = JOBS.lock().unwrap();
        let jobs = jobs.get_or_insert_with(HashMap::new);
        if let Some(j) = jobs.get(&pid) {
            return Some(*j as Handle);
        }
        let n = name(pid);
        // SAFETY: a named job object; never kill-on-close, so closing it can't end EVE.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), n.as_ptr()) };
        if job.is_null() {
            return None;
        }
        // SAFETY: both handles are valid; nested jobs are fine on Windows 8+.
        if unsafe { AssignProcessToJobObject(job, process) } == 0 {
            log::info!("client power: couldn't take client {pid} in hand");
        }
        jobs.insert(pid, job as isize);
        Some(job)
    }

    /// Change only a parked client's hard cap (the frame-rate limiter).
    pub fn rate_of(pid: u32, cap: Option<u32>) {
        let job = JOBS.lock().unwrap().as_ref().and_then(|j| j.get(&pid).copied());
        if let Some(job) = job {
            match cap {
                Some(c) => rate(job as Handle, CPU_RATE_ENABLE | CPU_RATE_HARD_CAP, c.max(1)),
                None => rate(job as Handle, 0, 0),
            }
        }
    }

    /// Park a client by `rule` (`fps_cap`: the limiter's starting cap) or let it run at full
    /// speed (None).
    pub fn set(pid: u32, rule: Option<&Rule>, fps_cap: Option<u32>) {
        // SAFETY: opened with only the rights used below, closed at the end.
        let process = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE | PROCESS_SET_INFORMATION | PROCESS_QUERY_INFORMATION, 0, pid) };
        if process.is_null() {
            return;
        }
        if let Some(job) = job_of(pid, process) {
            match rule.map(|r| r.method.as_str()) {
                Some("cap") => rate(job, CPU_RATE_ENABLE | CPU_RATE_HARD_CAP, rule.unwrap().cap.max(1)),
                Some("fps") => rate(job, CPU_RATE_ENABLE | CPU_RATE_HARD_CAP, fps_cap.unwrap_or(400).max(1)),
                Some("share") => rate(job, CPU_RATE_ENABLE | CPU_RATE_WEIGHT_BASED, rule.unwrap().weight.clamp(1, 9)),
                _ => rate(job, 0, 0),
            }
        }
        // CPU threads: the last N of the PC's for "cores"; all of them back otherwise.
        let mut pinned = PINNED.lock().unwrap();
        let pinned = pinned.get_or_insert_with(HashSet::new);
        let mut mine = 0usize;
        let mut system = 0usize;
        // SAFETY: reads the process's and the PC's thread masks.
        let have_masks = unsafe { GetProcessAffinityMask(process, &mut mine, &mut system) } != 0 && system != 0;
        match rule.filter(|r| r.method == "cores") {
            Some(r) if have_masks => {
                let mask = last_threads(system, r.cores);
                // SAFETY: a mask within the PC's own.
                if unsafe { SetProcessAffinityMask(process, mask) } != 0 {
                    pinned.insert(pid);
                }
            }
            _ => {
                if pinned.remove(&pid) && have_masks {
                    // SAFETY: the PC's whole mask, as the client started with.
                    unsafe { SetProcessAffinityMask(process, system) };
                }
            }
        }
        let priority = match rule.map(|r| r.priority.as_str()) {
            Some("idle") => IDLE_PRIORITY,
            Some("below") => BELOW_NORMAL_PRIORITY,
            _ => NORMAL_PRIORITY,
        };
        let eco = rule.is_some_and(|r| r.eco);
        // SAFETY: plain priority and power-throttling settings on a process we opened.
        unsafe {
            SetPriorityClass(process, priority);
            let t = Throttle { version: 1, control: THROTTLE_EXECUTION_SPEED, state: if eco { THROTTLE_EXECUTION_SPEED } else { 0 } };
            SetProcessInformation(process, PROCESS_POWER_THROTTLING, &t as *const Throttle as *const c_void, std::mem::size_of::<Throttle>() as u32);
            CloseHandle(process);
        }
    }

    /// The highest `n` threads of the PC's mask (parked clients stay off the first ones, where
    /// Windows tends to start everything else).
    pub fn last_threads(system: usize, n: u32) -> usize {
        let mut mask = 0usize;
        let mut taken = 0;
        for bit in (0..usize::BITS).rev() {
            if taken >= n {
                break;
            }
            if system & (1usize << bit) != 0 {
                mask |= 1usize << bit;
                taken += 1;
            }
        }
        if mask == 0 {
            system
        } else {
            mask
        }
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(callback: unsafe extern "system" fn(Handle, isize) -> i32, data: isize) -> i32;
        fn IsWindowVisible(hwnd: Handle) -> i32;
        fn IsIconic(hwnd: Handle) -> i32;
        fn GetWindowRect(hwnd: Handle, rect: *mut Rect) -> i32;
        fn GetWindowLongPtrW(hwnd: Handle, index: i32) -> isize;
        fn MonitorFromPoint(point: Point, flags: u32) -> Handle;
    }
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmGetWindowAttribute(hwnd: Handle, attribute: u32, value: *mut c_void, size: u32) -> i32;
    }

    /// Which of these EVE windows you can see: on a screen, not minimized, and at least 40% of
    /// it not covered by other windows above it (our own previews and bars, and small tool
    /// windows, don't count as covering).
    pub fn on_screen(clients: &[isize]) -> HashSet<isize> {
        const GWL_EXSTYLE: i32 = -20;
        const WS_EX_TOOLWINDOW: isize = 0x80;
        const DWMWA_CLOAKED: u32 = 14;
        unsafe extern "system" fn each(hwnd: Handle, data: isize) -> i32 {
            // SAFETY: `data` is the Vec passed below, alive for the whole EnumWindows call.
            let list = unsafe { &mut *(data as *mut Vec<isize>) };
            list.push(hwnd as isize);
            1
        }
        let mut order: Vec<isize> = Vec::new();
        // SAFETY: the callback only pushes handles into the Vec; windows come top first.
        unsafe { EnumWindows(each, &mut order as *mut Vec<isize> as isize) };
        let me = std::process::id();
        let mut above: Vec<Rect> = Vec::new();
        let mut seen = HashSet::new();
        for h in order {
            let hwnd = h as Handle;
            // SAFETY: plain queries on a window handle EnumWindows gave us.
            let (shown, rect, mine, tool, cloaked) = unsafe {
                if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
                    continue;
                }
                let mut r = Rect::default();
                if GetWindowRect(hwnd, &mut r) == 0 {
                    continue;
                }
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, &mut pid);
                let mut cloak = 0u32;
                DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloak as *mut u32 as *mut c_void, 4);
                (true, r, pid == me, GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW != 0, cloak != 0)
            };
            if !shown || cloaked {
                continue;
            }
            if clients.contains(&h) {
                if visible_share(rect, &above) >= 0.4 {
                    seen.insert(h);
                }
                above.push(rect);
            } else if !mine && !tool && (rect.right - rect.left) * (rect.bottom - rect.top) > 0 {
                above.push(rect);
            }
        }
        seen
    }

    /// How much of `r` (sampled on a grid) is on a screen and outside every rect in `above`.
    fn visible_share(r: Rect, above: &[Rect]) -> f32 {
        const MONITOR_DEFAULTTONULL: u32 = 0;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if w <= 0 || h <= 0 {
            return 0.0;
        }
        let (mut total, mut open) = (0, 0);
        for i in 0..8 {
            for j in 0..6 {
                let p = Point { x: r.left + w * (2 * i + 1) / 16, y: r.top + h * (2 * j + 1) / 12 };
                total += 1;
                // SAFETY: a plain lookup of which screen a point is on.
                let on_a_screen = !unsafe { MonitorFromPoint(p, MONITOR_DEFAULTTONULL) }.is_null();
                let covered = above.iter().any(|a| p.x >= a.left && p.x < a.right && p.y >= a.top && p.y < a.bottom);
                if on_a_screen && !covered {
                    open += 1;
                }
            }
        }
        open as f32 / total as f32
    }

    /// Pause (suspend) or unpause a client's program, as Task Manager / Process Explorer do.
    /// Unpausing one that isn't paused does nothing.
    pub fn pause(pid: u32, on: bool) {
        const PROCESS_SUSPEND_RESUME: u32 = 0x0800;
        #[link(name = "ntdll")]
        extern "system" {
            fn NtSuspendProcess(process: Handle) -> i32;
            fn NtResumeProcess(process: Handle) -> i32;
        }
        // SAFETY: a process opened with just the right to pause it, closed after.
        unsafe {
            let p = OpenProcess(PROCESS_SUSPEND_RESUME, 0, pid);
            if p.is_null() {
                return;
            }
            if on {
                NtSuspendProcess(p);
            } else {
                NtResumeProcess(p);
            }
            CloseHandle(p);
        }
    }

    /// How long ago this client's program started.
    pub fn age(pid: u32) -> Option<std::time::Duration> {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetSystemTimeAsFileTime(time: *mut FileTime);
        }
        // SAFETY: read-only queries on a process opened and closed here.
        unsafe {
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if p.is_null() {
                return None;
            }
            let (mut c, mut e, mut k, mut u) = (FileTime::default(), FileTime::default(), FileTime::default(), FileTime::default());
            let ok = GetProcessTimes(p, &mut c, &mut e, &mut k, &mut u) != 0;
            CloseHandle(p);
            if !ok {
                return None;
            }
            let mut now = FileTime::default();
            GetSystemTimeAsFileTime(&mut now);
            Some(std::time::Duration::from_nanos(now.ticks().saturating_sub(c.ticks()) * 100))
        }
    }

    /// A loading client: above-normal priority and out of efficiency mode (on), or back to
    /// normal (off).
    pub fn boost(pid: u32, on: bool) {
        const ABOVE_NORMAL_PRIORITY: u32 = 0x8000;
        // SAFETY: plain priority and power-throttling settings on a process opened here.
        unsafe {
            let process = OpenProcess(PROCESS_SET_INFORMATION, 0, pid);
            if process.is_null() {
                return;
            }
            SetPriorityClass(process, if on { ABOVE_NORMAL_PRIORITY } else { NORMAL_PRIORITY });
            let t = Throttle { version: 1, control: THROTTLE_EXECUTION_SPEED, state: 0 };
            SetProcessInformation(process, PROCESS_POWER_THROTTLING, &t as *const Throttle as *const c_void, std::mem::size_of::<Throttle>() as u32);
            CloseHandle(process);
        }
    }

    /// Minimize a client's window without bringing it forward, and without waiting for it
    /// (a busy client would hold this loop up).
    pub fn minimize(handle: isize) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindowAsync, SW_SHOWMINNOACTIVE};
        // SAFETY: the window's own minimise, as its title bar button would; asynchronous.
        unsafe { ShowWindowAsync(handle as _, SW_SHOWMINNOACTIVE) };
    }

    /// Hand a parked client's memory back to Windows (it comes back as the client needs it).
    pub fn trim(pid: u32) {
        // SAFETY: opened with the rights EmptyWorkingSet needs, closed after.
        unsafe {
            let p = OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_INFORMATION, 0, pid);
            if !p.is_null() {
                K32EmptyWorkingSet(p);
                CloseHandle(p);
            }
        }
    }

    /// A process's program file name, lower case ("discord.exe").
    fn exe_name(pid: u32) -> Option<String> {
        // SAFETY: a read-only query on a process we open and close here.
        unsafe {
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if p.is_null() {
                return None;
            }
            let mut buf = [0u16; 520];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(p, 0, buf.as_mut_ptr(), &mut len) != 0;
            CloseHandle(p);
            if !ok {
                return None;
            }
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            path.rsplit(['\\', '/']).next().map(|n| n.to_lowercase())
        }
    }

    /// 8 Dec: every other program hands its memory back to Windows (EmptyWorkingSet, like
    /// RAMMap's "Empty working sets"). Left alone: `skip` (EVE clients, us), EVE itself, Windows'
    /// desktop (dwm: every window's picture) and sound (audiodg), and WebView2 (our previews).
    /// (programs, MB handed back).
    pub fn trim_others(skip: &[u32]) -> (u32, u32) {
        let mut pids = vec![0u32; 4096];
        let mut needed = 0u32;
        // SAFETY: a buffer of the size we pass.
        if unsafe { K32EnumProcesses(pids.as_mut_ptr(), (pids.len() * 4) as u32, &mut needed) } == 0 {
            return (0, 0);
        }
        pids.truncate(needed as usize / 4);
        let (mut count, mut freed) = (0u32, 0u32);
        for pid in pids {
            if pid <= 4 || skip.contains(&pid) {
                continue;
            }
            let Some(name) = exe_name(pid) else { continue };
            if super::keep_resident(&name) {
                continue;
            }
            let before = memory(pid).0;
            if before < 20 {
                continue;
            }
            trim(pid);
            let after = memory(pid).0;
            count += 1;
            freed += before.saturating_sub(after);
        }
        (count, freed)
    }

    /// (in RAM, committed) MB.
    pub fn memory(pid: u32) -> (u32, u32) {
        // SAFETY: a read-only query on a process we open and close here.
        unsafe {
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid);
            if p.is_null() {
                return (0, 0);
            }
            let mut m = MemoryCounters { cb: std::mem::size_of::<MemoryCounters>() as u32, ..Default::default() };
            let ok = K32GetProcessMemoryInfo(p, &mut m, m.cb) != 0;
            CloseHandle(p);
            if ok {
                ((m.working_set / 1_048_576) as u32, (m.pagefile_usage / 1_048_576) as u32)
            } else {
                (0, 0)
            }
        }
    }

    /// (used, installed) RAM in MB.
    pub fn ram() -> (u32, u32) {
        let mut s = MemoryStatus { length: std::mem::size_of::<MemoryStatus>() as u32, ..Default::default() };
        // SAFETY: a correctly sized struct.
        if unsafe { GlobalMemoryStatusEx(&mut s) } == 0 {
            return (0, 0);
        }
        (((s.total_phys - s.avail_phys) / 1_048_576) as u32, (s.total_phys / 1_048_576) as u32)
    }

    /// CPU use per client and for the whole PC, from the time each used since the last sample.
    #[derive(Default)]
    pub struct Meter {
        last: HashMap<u32, u64>,
        at: Option<Instant>,
        pc_last: Option<(u64, u64)>,
        pc: f32,
    }

    impl Meter {
        /// Percent of the whole CPU each client used since the last call.
        pub fn sample(&mut self, pids: &[u32]) -> HashMap<u32, f32> {
            let elapsed = self.at.map(|a| a.elapsed().as_secs_f64()).unwrap_or(0.0);
            self.at = Some(Instant::now());
            let threads = threads() as f64;
            let mut out = HashMap::new();
            let mut now: HashMap<u32, u64> = HashMap::new();
            for pid in pids {
                // SAFETY: a read-only query on a process we open and close here.
                let used = unsafe {
                    let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, *pid);
                    if p.is_null() {
                        continue;
                    }
                    let (mut c, mut e, mut k, mut u) = (FileTime::default(), FileTime::default(), FileTime::default(), FileTime::default());
                    let ok = GetProcessTimes(p, &mut c, &mut e, &mut k, &mut u) != 0;
                    CloseHandle(p);
                    if !ok {
                        continue;
                    }
                    k.ticks() + u.ticks()
                };
                now.insert(*pid, used);
                if let Some(before) = self.last.get(pid) {
                    if elapsed > 0.0 {
                        // FILETIME ticks are 100 ns.
                        let pct = (used.saturating_sub(*before)) as f64 / (elapsed * 10_000_000.0 * threads) * 100.0;
                        out.insert(*pid, pct as f32);
                    }
                }
            }
            self.last = now;
            // The whole PC: busy = kernel + user - idle (kernel time includes idle).
            let (mut i, mut k, mut u) = (FileTime::default(), FileTime::default(), FileTime::default());
            // SAFETY: plain system query.
            if unsafe { GetSystemTimes(&mut i, &mut k, &mut u) } != 0 {
                let total = k.ticks() + u.ticks();
                let idle = i.ticks();
                if let Some((t0, i0)) = self.pc_last {
                    let dt = total.saturating_sub(t0);
                    if dt > 0 {
                        self.pc = ((dt - idle.saturating_sub(i0).min(dt)) as f64 / dt as f64 * 100.0) as f32;
                    }
                }
                self.pc_last = Some((total, idle));
            }
            out
        }

        pub fn pc_cpu(&self) -> f32 {
            self.pc
        }
    }

    /// Full speed for every client in this map (the rule was turned off).
    pub fn release_all_in(state: &mut HashMap<u32, Option<Rule>>) {
        for (pid, rule) in state.iter_mut() {
            if rule.is_some() {
                set(*pid, None, None);
                *rule = None;
            }
        }
    }

    pub fn release_all() {
        let all: Vec<u32> = JOBS.lock().unwrap().as_ref().map(|j| j.keys().copied().collect()).unwrap_or_default();
        for pid in &all {
            set(*pid, None, None);
        }
        if let Some(st) = super::STATE.lock().unwrap().as_mut() {
            st.clear();
        }
    }

    /// Caps left by an app that crashed: lift them on every running client.
    pub fn release_leftovers() {
        for (_, handle) in crate::clipboard::open_clients() {
            let Some(pid) = pid_of_window(handle) else { continue };
            let n = name(pid);
            // SAFETY: opens our own named job if it exists.
            let job = unsafe { OpenJobObjectW(JOB_OBJECT_ALL_ACCESS, 0, n.as_ptr()) };
            if !job.is_null() {
                rate(job, 0, 0);
                unsafe { CloseHandle(job) };
                log::info!("client power: lifted a cap left on client {pid}");
            }
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn last_threads_takes_the_top_ones() {
            assert_eq!(super::last_threads(0b1111_1111_1111, 2), 0b1100_0000_0000);
            assert_eq!(super::last_threads(0b1111, 8), 0b1111);
            assert_eq!(super::last_threads(0b1111, 0), 0b1111);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Rule;
    use std::collections::HashMap;

    pub fn pid_of_window(_handle: isize) -> Option<u32> {
        None
    }
    pub fn threads() -> u32 {
        std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1)
    }
    pub fn set(_pid: u32, _rule: Option<&Rule>, _fps_cap: Option<u32>) {}
    pub fn rate_of(_pid: u32, _cap: Option<u32>) {}
    pub fn boost(_pid: u32, _on: bool) {}
    pub fn age(_pid: u32) -> Option<std::time::Duration> {
        None
    }
    pub fn pause(_pid: u32, _on: bool) {}
    pub fn on_screen(_clients: &[isize]) -> std::collections::HashSet<isize> {
        std::collections::HashSet::new()
    }
    pub fn trim(_pid: u32) {}
    pub fn trim_others(_skip: &[u32]) -> (u32, u32) {
        (0, 0)
    }
    pub fn minimize(_handle: isize) {}
    pub fn memory(_pid: u32) -> (u32, u32) {
        (0, 0)
    }
    pub fn ram() -> (u32, u32) {
        (0, 0)
    }
    #[derive(Default)]
    pub struct Meter;
    impl Meter {
        pub fn sample(&mut self, _pids: &[u32]) -> HashMap<u32, f32> {
            HashMap::new()
        }
        pub fn pc_cpu(&self) -> f32 {
            0.0
        }
    }
    pub fn release_all_in(state: &mut HashMap<u32, Option<Rule>>) {
        for rule in state.values_mut() {
            *rule = None;
        }
    }
    pub fn release_all() {}
    pub fn release_leftovers() {}
}
