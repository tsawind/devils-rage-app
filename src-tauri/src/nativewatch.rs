//! 28 Dec (Tsa: "I thought we were gonna bake that into peepshow … doing as much work on the GPU
//! as possible"): the cameras' triggers and clips, in Peepshow (or in the Devils app when Peepshow
//! isn't running) instead of in the mapper's Share a camera page.
//!
//! - Pictures come from Windows' own window capture, on the graphics card. Only each trigger's own
//!   small box is read back, 8 times a second; the clip's picture is halved on the card first.
//! - The triggers are the page's (resources/js/lib/cameras/detector.ts), rule for rule: a hole's
//!   flash, rows on the overview, the probe scanner and local.
//! - Clips are written by the card's encoder in 20-second pieces, the last two kept, on this PC
//!   only; one leaves it when the page asks for it after something happened. Hide areas are blacked
//!   out before anything is written.
//!
//! The page still registers the cameras with the mapper and sends what's seen there; it tells this
//! which boxes are on (every 30 s; a page that's gone stops everything 90 s later). It reads the
//! picture Windows already draws; nothing touches the game.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

/// The grey picture a hole's box is shrunk to.
const LOOK_W: usize = 64;
const LOOK_H: usize = 36;
const LOOK_EVERY: Duration = Duration::from_millis(125);
const WARMUP: u32 = 24;
const MIN_CHANGE: f64 = 6.0;
const BASELINE_RATE: f64 = 0.03;
const SPIKE_QUIET_MS: u64 = 4000;
/// After a window opened or closed over the hole (it fades in and out).
const WINDOW_MS: u64 = 1000;
/// Something gone (a ship, a signature, a pilot) waits this long: when the client logged out in
/// the meantime, it was only its lists going away.
const GONE_WAIT: Duration = Duration::from_secs(3);
const ROW_CONTRAST: i32 = 40;
const ROW_BUSY_SHARE: f64 = 0.06;
const MIN_ROW_HEIGHT: usize = 2;
const ROW_GAP: usize = 1;
const ROWS_STEADY: f64 = 12.0;
const ROWS_QUIET_MS: u64 = 8000;
/// You count as playing a client for this long after your last input in it.
const PLAYING_MS: u64 = 3000;
/// A page that stopped saying what to watch is gone.
const ASK_AGAIN: Duration = Duration::from_secs(90);

// ---- The rules (pure, tested) -----------------------------------------------------------------

/// Mean absolute difference of two equal-length grey pictures (0–255).
pub fn frame_change(a: &[u8], b: &[u8]) -> f64 {
    let n = a.len().min(b.len());
    if n == 0 {
        return 0.0;
    }
    a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u64).sum::<u64>() as f64 / n as f64
}

/// "Far above the usual": a running mean and spread; says when a new value is a spike.
pub struct SpikeWatch {
    mean: f64,
    variance: f64,
    seen: u32,
    quiet_until: u64,
    pub spreads: f64,
}

impl SpikeWatch {
    pub fn new(spreads: f64) -> SpikeWatch {
        SpikeWatch { mean: 0.0, variance: 0.0, seen: 0, quiet_until: 0, spreads }
    }

    /// How strong the spike is (1–100), or 0 for none. `now` in milliseconds.
    pub fn push(&mut self, value: f64, now: u64) -> u32 {
        self.seen += 1;
        let spread = self.variance.sqrt();
        let limit = (self.mean + self.spreads * spread.max(0.5)).max(MIN_CHANGE);
        if self.seen > WARMUP && now >= self.quiet_until && value >= limit {
            self.quiet_until = now + SPIKE_QUIET_MS;
            return (50.0 + 50.0 * (value - limit) / limit.max(1.0)).round().min(100.0) as u32;
        }
        // A spike doesn't teach the baseline (or the next jump would look ordinary).
        if value < limit || self.seen <= WARMUP {
            let rate = if self.seen <= WARMUP { 1.0 / self.seen as f64 } else { BASELINE_RATE };
            let delta = value - self.mean;
            self.mean += rate * delta;
            self.variance = (1.0 - rate) * (self.variance + rate * delta * delta);
        }
        0
    }
}

/// How much of a picture is one plain colour (neighbours alike): a window of EVE's, not space.
fn flat_share(grey: &[u8], width: usize) -> f64 {
    let (mut flat, mut all) = (0usize, 0usize);
    for line in grey.chunks_exact(width.max(1)) {
        all += line.len() - 1;
        flat += line.windows(2).filter(|p| p[0].abs_diff(p[1]) <= 1).count();
    }
    if all == 0 { 0.0 } else { flat as f64 / all as f64 }
}

/// What was there before a window of EVE's came over the hole.
struct Behind {
    grey: Vec<u8>,
    flat: f64,
    /// Until it's sure (plain enough), how many looks it still has; after that, how many until
    /// it's forgotten once the hole is back.
    looks: u32,
    sure: bool,
}

/// 29 Dec: a jump, not just a big change. From Tsa's recordings: a hole that activates flares up
/// (everything brighter, nothing darker) and fades over two seconds; "Join Fleet?" opening over
/// the hole makes the box dark and plain, and closing it makes it bright again. So only a
/// brightening counts, and not the one that brings back what a window covered.
/// The page has the same rules (detector.ts, JumpWatch).
struct JumpWatch {
    spike: SpikeWatch,
    before: Option<Vec<u8>>,
    behind: Option<Behind>,
}

impl JumpWatch {
    fn new(spreads: f64) -> JumpWatch {
        JumpWatch { spike: SpikeWatch::new(spreads), before: None, behind: None }
    }

    /// How strong the jump is (1–100), or 0 for none.
    fn push(&mut self, grey: Vec<u8>, now: u64) -> u32 {
        let Some(before) = self.before.replace(grey.clone()) else { return 0 };
        let strength = self.spike.push(frame_change(&grey, &before), now);
        let uncovering = self.look(&grey, &before);
        if strength == 0 {
            return 0;
        }
        if uncovering {
            self.spike.quiet_until = now + WINDOW_MS;
            return 0;
        }
        let rise: u64 = grey.iter().zip(&before).map(|(a, b)| a.saturating_sub(*b) as u64).sum();
        let drop: u64 = grey.iter().zip(&before).map(|(a, b)| b.saturating_sub(*a) as u64).sum();
        if rise >= 3 * drop {
            return strength;
        }
        if self.behind.is_none() && drop >= 3 * rise {
            let flat = flat_share(&before, LOOK_W);
            self.behind = Some(Behind { grey: before, flat, looks: 8, sure: false });
        }
        self.spike.quiet_until = now + WINDOW_MS;
        0
    }

    /// Follows a window over the hole; true while it's going away.
    fn look(&mut self, grey: &[u8], before: &[u8]) -> bool {
        let Some(behind) = self.behind.as_mut() else { return false };
        let flat = flat_share(grey, LOOK_W);
        if !behind.sure {
            behind.sure = flat >= behind.flat + 0.2;
            behind.looks = if behind.sure { 16 } else { behind.looks - 1 };
            if behind.looks == 0 {
                self.behind = None;
            }
            return false;
        }
        let uncovering = frame_change(grey, &behind.grey) < frame_change(before, &behind.grey) * 0.9;
        behind.looks = if flat >= behind.flat + 0.1 { 16 } else { behind.looks - 1 };
        if behind.looks == 0 {
            self.behind = None;
        }
        uncovering
    }
}

/// Rows of text (overview entries) in a grey picture.
pub fn count_rows(grey: &[u8], width: usize, height: usize) -> i32 {
    let (mut rows, mut run, mut gap) = (0, 0usize, 0usize);
    for line in grey.chunks_exact(width.max(1)).take(height) {
        let busy = line.windows(2).filter(|p| (p[1] as i32 - p[0] as i32).abs() >= ROW_CONTRAST).count();
        if busy as f64 / width.saturating_sub(1).max(1) as f64 >= ROW_BUSY_SHARE {
            run += gap + 1;
            gap = 0;
        } else if run > 0 && gap < ROW_GAP {
            gap += 1;
        } else {
            rows += i32::from(run >= MIN_ROW_HEIGHT);
            run = 0;
            gap = 0;
        }
    }
    rows + i32::from(run >= MIN_ROW_HEIGHT)
}

/// A steady change in the row count: ships appeared (+) or vanished (−).
pub struct RowWatch {
    known: Option<i32>,
    candidate: Option<i32>,
    held: u32,
    pub steady: u32,
}

impl RowWatch {
    pub fn new(steady: u32) -> RowWatch {
        RowWatch { known: None, candidate: None, held: 0, steady }
    }

    /// The change once a new count has held, else 0.
    pub fn push(&mut self, count: i32) -> i32 {
        if self.known == Some(count) {
            self.candidate = None;
            self.held = 0;
            return 0;
        }
        if self.candidate == Some(count) {
            self.held += 1;
        } else {
            self.candidate = Some(count);
            self.held = 1;
        }
        if self.held < self.steady {
            return 0;
        }
        let change = self.known.map_or(0, |known| count - known);
        self.known = Some(count);
        self.candidate = None;
        self.held = 0;
        change
    }
}

fn strict(strictness: f64) -> f64 {
    if strictness.is_finite() { strictness.round().clamp(1.0, 10.0) } else { 10.0 }
}

/// Strictness 1 (the slightest change) … 10 (only a clear one), as spreads above the usual.
fn spreads_for(strictness: f64, playing: bool) -> f64 {
    (2.0 + strict(strictness) * 1.2).round() + if playing { 3.0 } else { 0.0 }
}

/// And as how many looks a new row count must hold.
fn steady_for(strictness: f64, playing: bool) -> u32 {
    let frames = (ROWS_STEADY + (strict(strictness) - 5.0) * 2.0).max(6.0) as u32;
    if playing { frames * 2 } else { frames }
}

/// A picture (BGRA) shrunk to `w`×`h` grey, sampled as the page's canvas does (between the four
/// nearest pixels): averaging would wash out the letters the row count looks for.
pub fn shrink_grey(bgra: &[u8], src_w: usize, src_h: usize, w: usize, h: usize) -> Vec<u8> {
    if src_w == 0 || src_h == 0 || bgra.len() < src_w * src_h * 4 {
        return vec![0; w * h];
    }
    let grey = |x: usize, y: usize| {
        let p = &bgra[(y * src_w + x) * 4..];
        (p[2] as f64 * 77.0 + p[1] as f64 * 150.0 + p[0] as f64 * 29.0) / 256.0
    };
    let spot = |i: usize, n: usize, size: usize| {
        let at = ((i as f64 + 0.5) * size as f64 / n as f64 - 0.5).clamp(0.0, (size - 1) as f64);
        (at as usize, (at as usize + 1).min(size - 1), at.fract())
    };
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let (y0, y1, fy) = spot(y, h, src_h);
        for x in 0..w {
            let (x0, x1, fx) = spot(x, w, src_w);
            let top = grey(x0, y0) * (1.0 - fx) + grey(x1, y0) * fx;
            let low = grey(x0, y1) * (1.0 - fx) + grey(x1, y1) * fx;
            out.push((top * (1.0 - fy) + low * fy) as u8);
        }
    }
    out
}

// ---- What to watch ----------------------------------------------------------------------------

/// A part of the client's picture, 0–1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    fn from(values: &[f64]) -> Option<Rect> {
        let [x, y, w, h] = values else { return None };
        if ![x, y, w, h].iter().all(|v| v.is_finite()) {
            return None;
        }
        let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        let (w, h) = (w.clamp(0.0, 1.0 - x), h.clamp(0.0, 1.0 - y));
        (w > 0.001 && h > 0.001).then_some(Rect { x, y, w, h })
    }

    /// In a picture of `pw`×`ph`: left, top, width, height (at least 2×2, inside it).
    pub fn pixels(&self, pw: u32, ph: u32) -> (u32, u32, u32, u32) {
        let left = ((self.x * pw as f64).round() as u32).min(pw.saturating_sub(2));
        let top = ((self.y * ph as f64).round() as u32).min(ph.saturating_sub(2));
        let w = ((self.w * pw as f64).round() as u32).clamp(2, (pw - left).max(2));
        let h = ((self.h * ph as f64).round() as u32).clamp(2, (ph - top).max(2));
        (left, top, w, h)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Detect {
    Flash,
    Rows,
    Scan,
    Local,
}

impl Detect {
    fn from_name(name: &str) -> Option<Detect> {
        Some(match name {
            "flash" => Detect::Flash,
            "rows" => Detect::Rows,
            "scan" => Detect::Scan,
            "local" => Detect::Local,
            _ => return None,
        })
    }

    /// What a hit is called on the mapper: more rows, fewer rows (a flash is an activation).
    fn kind(self, change: i32) -> &'static str {
        match (self, change > 0) {
            (Detect::Flash, _) => "activation",
            (Detect::Rows, true) => "appeared",
            (Detect::Rows, false) => "vanished",
            (Detect::Scan, true) => "scan_new",
            (Detect::Scan, false) => "scan_gone",
            (Detect::Local, true) => "local_in",
            (Detect::Local, false) => "local_out",
        }
    }
}

/// Whether a hit says something went away (`Detect::kind`).
#[cfg_attr(not(windows), allow(dead_code))]
fn is_gone(kind: &str) -> bool {
    matches!(kind, "vanished" | "scan_gone" | "local_out")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Trigger {
    pub key: String,
    pub detect: Detect,
    pub rect: Rect,
    pub strictness: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spec {
    pub triggers: Vec<Trigger>,
    pub masks: Vec<Rect>,
}

/// The page's list: {"<character>": {"t": [[key, detect, x, y, w, h, strictness], …], "m": [[x, y, w, h], …]}}.
pub fn read_specs(list: &Value) -> HashMap<String, Spec> {
    let numbers = |v: &[Value]| -> Vec<f64> { v.iter().filter_map(Value::as_f64).collect() };
    let mut out = HashMap::new();
    for (name, spec) in list.as_object().into_iter().flatten().take(40) {
        let triggers = spec["t"].as_array().into_iter().flatten().take(20).filter_map(|t| {
            let t = t.as_array().filter(|t| t.len() == 7)?;
            let key: String = t[0].as_str()?.chars().filter(char::is_ascii_alphanumeric).take(40).collect();
            Some(Trigger { key, detect: Detect::from_name(t[1].as_str()?)?, rect: Rect::from(&numbers(&t[2..6]))?, strictness: t[6].as_f64().unwrap_or(10.0) })
        });
        let masks = spec["m"].as_array().into_iter().flatten().take(20).filter_map(|m| Rect::from(&numbers(m.as_array()?)));
        out.insert(name.chars().take(60).collect(), Spec { triggers: triggers.collect(), masks: masks.collect() });
    }
    out
}

/// Hide areas as a page writes them in an address: "x,y,w,h;x,y,w,h".
pub fn read_masks(text: &str) -> Vec<Rect> {
    text.split(';').take(20).filter_map(|part| Rect::from(&part.split(',').filter_map(|n| n.trim().parse().ok()).collect::<Vec<f64>>())).collect()
}

/// Hide areas solid black (a blur can still be read), before a picture is kept or sent.
pub fn blacken(bgra: &mut [u8], w: usize, h: usize, masks: &[Rect]) {
    for mask in masks {
        // Outwards to whole pixels: no sliver of the edge stays.
        let left = (mask.x * w as f64).floor() as usize;
        let right = (((mask.x + mask.w) * w as f64).ceil() as usize).min(w);
        let top = (mask.y * h as f64).floor() as usize;
        let bottom = (((mask.y + mask.h) * h as f64).ceil() as usize).min(h);
        for y in top..bottom {
            for pixel in bgra[(y * w + left) * 4..(y * w + right) * 4].chunks_exact_mut(4) {
                pixel.copy_from_slice(&[0, 0, 0, 255]);
            }
        }
    }
}

// ---- One trigger's memory ---------------------------------------------------------------------

struct Eye {
    trigger: Trigger,
    jump: JumpWatch,
    rows: RowWatch,
    last_rows: Option<i32>,
    quiet_until: u64,
}

impl Eye {
    fn new(trigger: Trigger) -> Eye {
        let s = trigger.strictness;
        Eye { trigger, jump: JumpWatch::new(spreads_for(s, false)), rows: RowWatch::new(steady_for(s, false)), last_rows: None, quiet_until: 0 }
    }

    /// Look at the box's new picture (None: nothing in the window changed): kind and strength of a hit.
    fn look(&mut self, picture: Option<(usize, usize, &[u8])>, playing: bool, now: u64) -> Option<(&'static str, u32)> {
        if self.trigger.detect == Detect::Flash {
            let (w, h, bgra) = picture?;
            self.jump.spike.spreads = spreads_for(self.trigger.strictness, playing);
            let strength = self.jump.push(shrink_grey(bgra, w, h, LOOK_W, LOOK_H), now);
            return (strength > 0).then_some(("activation", strength));
        }
        // A list that stands still still counts as held.
        let count = match picture {
            Some((w, h, bgra)) => {
                let tall = ((h as f64 / 4.0).round() as usize).clamp(16, 256);
                count_rows(&shrink_grey(bgra, w, h, LOOK_W, tall), LOOK_W, tall)
            }
            None => self.last_rows?,
        };
        self.last_rows = Some(count);
        self.rows.steady = steady_for(self.trigger.strictness, playing);
        let change = self.rows.push(count);
        // One report, then quiet a while (a fleet landing is one event, not ten).
        if change == 0 || now < self.quiet_until {
            return None;
        }
        self.quiet_until = now + ROWS_QUIET_MS;
        Some((self.trigger.detect.kind(change), (change.unsigned_abs() * 25).min(100)))
    }
}

// ---- Running ----------------------------------------------------------------------------------

struct Job {
    spec: Arc<Mutex<(u64, Spec)>>,
    asked: Arc<Mutex<Instant>>,
    stop: Arc<AtomicBool>,
    /// Clips asked for: the name to save it under and how many ms ago it happened.
    cuts: Arc<Mutex<Vec<(String, u64)>>>,
}

static JOBS: Mutex<Option<HashMap<String, Job>>> = Mutex::new(None);

/// Where clips wait to be picked up (the same folder for both programs).
pub fn clip_dir() -> Option<PathBuf> {
    crate::shared::app_local("watch-clips")
}

/// The page's list came in: Peepshow does it when it's running, else this program.
pub fn asked(list: Value) {
    if !crate::clienttools::on() && crate::clienttools::peepshow_owns() && crate::mailbox::running(crate::mailbox::To::Peepshow) {
        crate::mailbox::send(crate::mailbox::To::Peepshow, serde_json::json!({ "do": "native-watch", "list": list }));
        // Not both: Peepshow may have started after this program did.
        set(&HashMap::new());
        return;
    }
    set(&read_specs(&list));
}

/// Watch exactly these clients (new ones start, changed ones follow, the rest stop).
pub fn set(wanted: &HashMap<String, Spec>) {
    let mut guard = JOBS.lock().unwrap();
    let jobs = guard.get_or_insert_with(HashMap::new);
    jobs.retain(|name, job| {
        let keep = wanted.contains_key(name) && !job.stop.load(Ordering::SeqCst);
        if !keep {
            job.stop.store(true, Ordering::SeqCst);
        }
        keep
    });
    for (name, spec) in wanted {
        if let Some(job) = jobs.get(name) {
            *job.asked.lock().unwrap() = Instant::now();
            let mut now = job.spec.lock().unwrap();
            if now.1 != *spec {
                now.0 += 1;
                now.1 = spec.clone();
            }
            continue;
        }
        let job = Job {
            spec: Arc::new(Mutex::new((1, spec.clone()))),
            asked: Arc::new(Mutex::new(Instant::now())),
            stop: Arc::new(AtomicBool::new(false)),
            cuts: Arc::new(Mutex::new(Vec::new())),
        };
        let (spec, asked, stop, cuts, who) = (job.spec.clone(), job.asked.clone(), job.stop.clone(), job.cuts.clone(), name.clone());
        let started = std::thread::Builder::new().name("nativewatch".into()).spawn(move || {
            run::watch(&who, &spec, &asked, &stop, &cuts);
            stop.store(true, Ordering::SeqCst);
        });
        if started.is_ok() {
            log::info!("watch: {name}: {} trigger(s)", job.spec.lock().unwrap().1.triggers.len());
            jobs.insert(name.clone(), job);
        }
    }
}

/// Save the clip around something that happened `ago` ms ago as `<id>.mp4` in `clip_dir`.
pub fn cut(name: &str, id: &str, ago: u64) {
    if let Some(job) = JOBS.lock().unwrap().as_ref().and_then(|jobs| jobs.get(name)) {
        job.cuts.lock().unwrap().push((id.to_string(), ago));
    }
}

/// The page asks for a clip (capture.rs): from whichever program watches that client. Waits for
/// the file a few seconds; None when there is none.
pub fn clip(name: &str, ago: u64) -> Option<Vec<u8>> {
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = format!("clip-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::SeqCst));
    let file = clip_dir()?.join(format!("{id}.mp4"));
    if JOBS.lock().unwrap().as_ref().is_some_and(|jobs| jobs.contains_key(name)) {
        cut(name, &id, ago);
    } else {
        crate::mailbox::send(crate::mailbox::To::Peepshow, serde_json::json!({ "do": "watch-clip", "name": name, "id": id, "ago": ago }));
    }
    for _ in 0..70 {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(bytes) = std::fs::read(&file) {
            let _ = std::fs::remove_file(&file);
            return Some(bytes);
        }
    }
    None
}

/// Tell the page something (a hit, or that a client can't be watched here).
fn tell(event: &str, detail: Value) {
    if crate::clienttools::on() {
        crate::mailbox::send(crate::mailbox::To::App, serde_json::json!({ "do": "watch-event", "event": event, "detail": detail }));
    } else {
        deliver(event, &detail);
    }
}

/// Into the Share a camera page (the Devils app's; it runs without its window).
pub fn deliver(event: &str, detail: &Value) {
    use tauri::Manager;
    if !["watch-hit", "watch-failed"].contains(&event) {
        return;
    }
    let script = format!("window.dispatchEvent(new CustomEvent('devils-rage-app:{event}', {{ detail: {detail} }}));");
    crate::mainthread::run(move |app| {
        if let Some(view) = app.get_webview("cameras") {
            let _ = view.eval(script);
        }
    });
}

#[cfg(windows)]
mod run {
    use super::*;
    use crate::mfrec::{Codec, Mp4};
    use crate::planetscan::wgc::Capture;

    const CLIP_FPS: u32 = 5;
    const CLIP_PART: Duration = Duration::from_secs(20);
    /// The clip's picture: halved on the card until it's at most this wide.
    const CLIP_WIDTH: u32 = 1280;

    /// The rolling clip: the piece being written and the one before.
    struct Rolling {
        dir: PathBuf,
        stem: String,
        now: Option<(Mp4, PathBuf, Instant, u64)>,
        before: Option<(PathBuf, Instant)>,
        count: u32,
        failed: bool,
    }

    impl Rolling {
        fn new(name: &str) -> Option<Rolling> {
            let dir = clip_dir()?;
            std::fs::create_dir_all(&dir).ok()?;
            let stem = format!("part-{}", crate::camrec::safe_name(name));
            // Leftovers from a crash.
            for old in std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()) {
                let file = old.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
                let stale = old.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > Duration::from_secs(3600));
                if file.starts_with(&format!("{stem} ")) || stale {
                    let _ = std::fs::remove_file(old);
                }
            }
            Some(Rolling { dir, stem, now: None, before: None, count: 0, failed: false })
        }

        fn picture(&mut self, w: usize, h: usize, bgra: &[u8]) {
            if self.failed {
                return;
            }
            let (ew, eh) = crate::mfrec::even(w as u32, h as u32);
            if self.now.as_ref().is_some_and(|(mp4, _, since, _)| since.elapsed() >= CLIP_PART || (mp4.w, mp4.h) != (ew, eh)) {
                self.finish_part();
            }
            if self.now.is_none() {
                self.count += 1;
                let path = self.dir.join(format!("{} {}.mp4", self.stem, self.count));
                match Mp4::create(&path, w as u32, h as u32, CLIP_FPS, Codec::H264, false) {
                    Ok(mp4) => self.now = Some((mp4, path, Instant::now(), 0)),
                    Err(e) => {
                        log::warn!("watch: no clips: {e}");
                        self.failed = true;
                        return;
                    }
                }
            }
            let Some((mp4, _, since, due)) = self.now.as_mut() else { return };
            // By the clock, so a clip plays at the speed it happened.
            let want = (since.elapsed().as_secs_f64() * CLIP_FPS as f64) as u64 + 1;
            while *due < want {
                if let Err(e) = mp4.picture(bgra, w as u32) {
                    log::warn!("watch: a clip stopped: {e}");
                    self.failed = true;
                    return;
                }
                *due += 1;
            }
        }

        fn finish_part(&mut self) {
            let Some((mp4, path, since, _)) = self.now.take() else { return };
            if let Err(e) = mp4.finish() {
                log::warn!("watch: a clip wasn't finished: {e}");
                let _ = std::fs::remove_file(path);
                return;
            }
            if let Some((old, _)) = self.before.replace((path, since)) {
                let _ = std::fs::remove_file(old);
            }
        }

        /// The piece with what happened `ago` ago in it, saved for the page.
        fn cut(&mut self, id: &str, ago: Duration) {
            let recent = self.now.as_ref().is_some_and(|(_, _, since, _)| since.elapsed() >= ago);
            if recent || self.before.is_none() {
                self.finish_part();
            }
            let Some((path, _)) = &self.before else { return };
            // Whole before it has its name: the page reads it as soon as it's there.
            let making = self.dir.join(format!("{id}.tmp"));
            if std::fs::copy(path, &making).is_ok() {
                let _ = std::fs::rename(&making, self.dir.join(format!("{id}.mp4")));
            }
        }
    }

    impl Drop for Rolling {
        fn drop(&mut self) {
            self.finish_part();
            if let Some((old, _)) = self.before.take() {
                let _ = std::fs::remove_file(old);
            }
        }
    }

    fn handle_of(name: &str) -> Option<isize> {
        crate::clipboard::open_eve_windows().into_iter().find(|(open, _)| open == name).map(|(_, handle)| handle)
    }

    pub fn watch(name: &str, spec: &Mutex<(u64, Spec)>, asked: &Mutex<Instant>, stop: &AtomicBool, cuts: &Mutex<Vec<(String, u64)>>) {
        let begun = Instant::now();
        let mut generation = 0;
        let mut eyes: Vec<Eye> = Vec::new();
        let mut masks: Vec<Rect> = Vec::new();
        let mut rolling = Rolling::new(name);
        let mut capture: Option<Capture> = None;
        let mut handle = 0isize;
        let mut failures = 0;
        let mut last_picture = Instant::now();
        let mut last_small: Option<(usize, usize, Vec<u8>)> = None;
        let mut clip_due = Instant::now();
        let mut gone: Vec<(Instant, Value)> = Vec::new();
        while !stop.load(Ordering::SeqCst) {
            let tick = Instant::now();
            if asked.lock().unwrap().elapsed() > ASK_AGAIN {
                log::info!("watch: {name}: the page is gone: stopped");
                return;
            }
            {
                let now = spec.lock().unwrap();
                if now.0 != generation {
                    generation = now.0;
                    masks = now.1.masks.clone();
                    // A trigger that didn't change keeps what it learned.
                    let mut kept = std::mem::take(&mut eyes);
                    eyes = now.1.triggers.iter().map(|t| kept.iter().position(|e| e.trigger == *t).map_or_else(|| Eye::new(t.clone()), |i| kept.swap_remove(i))).collect();
                }
            }
            if capture.is_none() {
                match handle_of(name).ok_or("its client isn't open".to_string()).and_then(|h| Capture::start(h).map(|c| (h, c))) {
                    Ok((h, c)) => {
                        handle = h;
                        capture = Some(c);
                        failures = 0;
                        last_picture = Instant::now();
                    }
                    Err(e) => {
                        failures += 1;
                        // Windows won't capture it here: the page goes back to doing it itself.
                        if failures == 5 {
                            log::warn!("watch: {name}: {e}");
                            tell("watch-failed", serde_json::json!({ "client": name, "why": e }));
                            return;
                        }
                        std::thread::sleep(Duration::from_secs(2));
                        continue;
                    }
                }
            }
            let Some(eye) = capture.as_mut() else { continue };
            let clip_now = rolling.as_ref().is_some_and(|r| !r.failed) && clip_due.elapsed() >= Duration::from_millis(1000 / CLIP_FPS as u64);
            let rects: Vec<Rect> = eyes.iter().map(|e| e.trigger.rect).collect();
            let seen = match eye.look(&rects, clip_now.then_some(CLIP_WIDTH)) {
                Ok(seen) => seen,
                Err(e) => {
                    log::info!("watch: {name}: looking again: {e}");
                    capture = None;
                    continue;
                }
            };
            if seen.is_some() {
                last_picture = Instant::now();
            } else if last_picture.elapsed() > Duration::from_secs(10) && handle_of(name) != Some(handle) {
                // Closed or restarted: a new window needs a new capture.
                capture = None;
                continue;
            }
            let now = begun.elapsed().as_millis() as u64;
            let playing = crate::clipboard::foreground_handle() == handle && crate::clientaudio::idle_ms() < PLAYING_MS;
            for (i, e) in eyes.iter_mut().enumerate() {
                let picture = seen.as_ref().and_then(|s| s.boxes.get(i)).map(|(w, h, bgra)| (*w, *h, bgra.as_slice()));
                if let Some((kind, strength)) = e.look(picture, playing, now) {
                    log::info!("watch: {name}: {kind} ({strength})");
                    let hit = serde_json::json!({ "client": name, "key": e.trigger.key, "kind": kind, "strength": strength, "playing": playing });
                    if is_gone(kind) {
                        gone.push((Instant::now(), hit));
                    } else {
                        tell("watch-hit", hit);
                    }
                }
            }
            if gone.first().is_some_and(|(at, _)| at.elapsed() >= GONE_WAIT) {
                let (_, hit) = gone.remove(0);
                if handle_of(name) == Some(handle) {
                    tell("watch-hit", hit);
                } else {
                    log::info!("watch: {name}: logged out: that wasn't something leaving");
                }
            }
            if let Some((w, h, mut bgra)) = seen.and_then(|s| s.small) {
                blacken(&mut bgra, w, h, &masks);
                last_small = Some((w, h, bgra));
            }
            if let Some(rolling) = rolling.as_mut() {
                if clip_now {
                    clip_due = Instant::now();
                    if let Some((w, h, bgra)) = &last_small {
                        rolling.picture(*w, *h, bgra);
                    }
                }
                for (id, ago) in std::mem::take(&mut *cuts.lock().unwrap()) {
                    rolling.cut(&id, Duration::from_millis(ago));
                }
            }
            std::thread::sleep(LOOK_EVERY.saturating_sub(tick.elapsed()));
        }
    }
}

#[cfg(not(windows))]
mod run {
    use super::*;

    /// EVE runs on Windows for us: elsewhere the page keeps doing it itself.
    pub fn watch(name: &str, _spec: &Mutex<(u64, Spec)>, _asked: &Mutex<Instant>, _stop: &AtomicBool, _cuts: &Mutex<Vec<(String, u64)>>) {
        tell("watch-failed", serde_json::json!({ "client": name, "why": "Windows only" }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grey picture with text-like rows (alternating bright / dark pixels) at the given heights.
    fn overview(width: usize, height: usize, rows: &[usize]) -> Vec<u8> {
        let mut grey = vec![20u8; width * height];
        for y in rows {
            for x in (0..width).step_by(2) {
                grey[y * width + x] = 220;
            }
        }
        grey
    }

    /// A hole: a bright middle fading outwards, uneven like the real ones; `light` as it breathes.
    fn hole(light: f64) -> Vec<u8> {
        (0..LOOK_W * LOOK_H)
            .map(|i| {
                let (x, y) = ((i % LOOK_W) as f64 - 32.0, ((i / LOOK_W) as f64 - 18.0) * 1.7);
                let far = (x * x + y * y).sqrt();
                (((200.0 - far * 5.0).max(12.0) + ((i * 7919) % 11) as f64) * light).min(255.0) as u8
            })
            .collect()
    }

    /// EVE's window over it, `there` of the way faded in.
    fn covered(light: f64, there: f64) -> Vec<u8> {
        hole(light).iter().map(|v| (*v as f64 * (1.0 - there) + 14.0 * there) as u8).collect()
    }

    /// Hits over a run of pictures, 8 a second, after a while of just the hole.
    fn jumps(pictures: impl IntoIterator<Item = Vec<u8>>) -> Vec<usize> {
        let mut watch = JumpWatch::new(14.0);
        let breathing = (0..80).map(|i| hole(1.0 + (i as f64 / 5.0).sin() * 0.04));
        breathing.chain(pictures).enumerate().filter(|(i, p)| watch.push(p.clone(), *i as u64 * 125) > 0).map(|(i, _)| i - 80).collect()
    }

    #[test]
    fn a_hole_that_flares_up_is_a_jump() {
        let flare = [1.9, 1.75, 1.6, 1.5, 1.4, 1.3, 1.2, 1.1, 1.05, 1.0];
        assert_eq!(jumps(flare.iter().map(|l| hole(*l))), vec![0]);
    }

    #[test]
    fn a_window_over_the_hole_is_not_a_jump_coming_or_going() {
        let still = |there: f64, n: usize| (0..n).map(move |_| covered(1.0, there));
        // At once, and fading in and out.
        assert_eq!(jumps(still(1.0, 60).chain(still(0.0, 30))), Vec::<usize>::new());
        let fades = [0.3, 0.6, 0.9].map(|t| covered(1.0, t)).into_iter().chain(still(1.0, 60)).chain([0.7, 0.4, 0.1].map(|t| covered(1.0, t))).chain(still(0.0, 30));
        assert_eq!(jumps(fades), Vec::<usize>::new());
        // Answered within half a second.
        assert_eq!(jumps(still(1.0, 4).chain(still(0.0, 30))), Vec::<usize>::new());
    }

    #[test]
    fn a_jump_after_the_window_closed_still_counts() {
        let run = (0..40).map(|_| covered(1.0, 1.0)).chain((0..30).map(|_| hole(1.0))).chain([1.9, 1.6, 1.3, 1.0].map(hole));
        assert_eq!(jumps(run), vec![70]);
    }

    #[test]
    fn what_leaves_waits_to_see_whether_the_client_did() {
        assert!(["vanished", "scan_gone", "local_out"].into_iter().all(is_gone));
        assert!(!["appeared", "activation", "scan_new", "local_in"].into_iter().any(is_gone));
    }

    // The page's own tests (detector.spec.ts), so both see the same.
    #[test]
    fn a_flash_far_above_the_usual_counts_once_then_stays_quiet() {
        let mut watch = SpikeWatch::new(6.0);
        let mut t = 0;
        let mut at = || {
            t += 125;
            t
        };
        for frame in 0..80 {
            assert_eq!(watch.push(1.0 + (frame % 3) as f64 * 0.5, at()), 0);
        }
        assert!(watch.push(40.0, at()) > 50);
        assert_eq!(watch.push(40.0, at()), 0);
        for _ in 0..40 {
            watch.push(1.0, at());
        }
        assert!(watch.push(35.0, at()) > 0);
    }

    #[test]
    fn nothing_counts_while_learning_or_for_small_changes_on_a_still_picture() {
        assert_eq!(SpikeWatch::new(6.0).push(50.0, 0), 0);
        let mut still = SpikeWatch::new(6.0);
        for frame in 0..60 {
            still.push(0.0, frame * 125);
        }
        assert_eq!(still.push(4.0, 7500), 0);
        assert!(still.push(9.0, 7625) > 0);
    }

    #[test]
    fn counts_rows_of_text() {
        assert_eq!(count_rows(&overview(40, 30, &[3, 4, 10, 11, 20, 21]), 40, 30), 3);
        assert_eq!(count_rows(&overview(40, 30, &[3, 5, 6, 15]), 40, 30), 1);
        assert_eq!(count_rows(&overview(40, 30, &[]), 40, 30), 0);
        assert_eq!(frame_change(&[0, 10, 20], &[10, 10, 0]), 10.0);
    }

    #[test]
    fn reports_a_steady_change_only() {
        let mut watch = RowWatch::new(3);
        assert_eq!([2, 2, 2, 3, 2].map(|n| watch.push(n)), [0; 5]);
        assert_eq!([4, 4, 4].map(|n| watch.push(n)), [0, 0, 2]);
        assert_eq!([1, 1, 1].map(|n| watch.push(n)), [0, 0, -3]);
    }

    #[test]
    fn strictness_as_on_the_page() {
        assert_eq!((spreads_for(10.0, false), spreads_for(1.0, false), spreads_for(10.0, true)), (14.0, 3.0, 17.0));
        assert_eq!((steady_for(10.0, false), steady_for(1.0, false), steady_for(5.0, true)), (22, 6, 24));
        assert_eq!(spreads_for(f64::NAN, false), 14.0);
    }

    #[test]
    fn shrinks_to_grey_without_washing_out_letters() {
        let white = vec![255u8; 8 * 4 * 4];
        assert_eq!(shrink_grey(&white, 8, 4, 2, 2), vec![255; 4]);
        // Same size: the picture itself.
        let bgra: Vec<u8> = [0u8, 255, 0, 255].iter().flat_map(|v| [*v, *v, *v, 255]).collect();
        assert_eq!(shrink_grey(&bgra, 4, 1, 4, 1), vec![0, 255, 0, 255]);
        assert_eq!(shrink_grey(&[], 0, 0, 2, 1), vec![0, 0]);
    }

    #[test]
    fn a_ship_landing_is_seen_once_even_when_the_list_then_stands_still() {
        let list = |rows: usize| -> Vec<u8> {
            // 64×64 px, a row every 8 px, letters 1 px wide.
            let mut bgra = vec![20u8; 64 * 64 * 4];
            for row in 0..rows {
                for y in 0..4 {
                    for x in (0..64).step_by(2) {
                        bgra[((row * 8 + y) * 64 + x) * 4..][..4].copy_from_slice(&[230, 230, 230, 255]);
                    }
                }
            }
            bgra
        };
        // Tall enough that each row is over two lines after the shrink (height / 4).
        let tall = |rows: usize| -> (usize, usize, Vec<u8>) {
            let small = list(rows);
            let mut out = Vec::new();
            for line in small.chunks_exact(64 * 4) {
                for _ in 0..4 {
                    out.extend_from_slice(line);
                }
            }
            (64, 256, out)
        };
        let mut eye = Eye::new(Trigger { key: "a".into(), detect: Detect::Rows, rect: Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, strictness: 5.0 });
        let one = tall(1);
        for i in 0..20 {
            assert_eq!(eye.look(Some((one.0, one.1, &one.2)), false, i * 125), None);
        }
        let three = tall(3);
        let mut hits = vec![eye.look(Some((three.0, three.1, &three.2)), false, 3000)];
        for i in 0..20 {
            hits.push(eye.look(None, false, 3125 + i * 125));
        }
        assert_eq!(hits.into_iter().flatten().collect::<Vec<_>>(), vec![("appeared", 50)]);
    }

    #[test]
    fn reads_the_pages_list() {
        let list = serde_json::json!({ "LuigiSquirrel": { "t": [["ab1", "flash", 0.4, 0.4, 0.1, 0.1, 10], ["x", "nonsense", 0, 0, 1, 1, 10], ["short"]], "m": [[0, 0.8, 0.3, 0.2], [2, 2, 1, 1]] } });
        let specs = read_specs(&list);
        let luigi = &specs["LuigiSquirrel"];
        assert_eq!(luigi.triggers.len(), 1);
        assert_eq!((luigi.triggers[0].key.as_str(), luigi.triggers[0].detect), ("ab1", Detect::Flash));
        assert_eq!(luigi.masks.len(), 1);
        assert_eq!(read_masks("0,0.8,0.3,0.2;bad;1,2,3").len(), 1);
        assert!(read_specs(&Value::Null).is_empty());
        assert_eq!(Rect { x: 0.99, y: 0.0, w: 0.01, h: 1.0 }.pixels(100, 50), (98, 0, 2, 50));
    }

    #[test]
    fn hide_areas_are_black_to_the_edge() {
        let mut picture = vec![200u8; 10 * 10 * 4];
        blacken(&mut picture, 10, 10, &[Rect { x: 0.05, y: 0.0, w: 0.5, h: 0.11 }]);
        let at = |x: usize, y: usize| picture[(y * 10 + x) * 4];
        assert_eq!((at(0, 0), at(5, 1), at(6, 0), at(0, 2)), (0, 0, 200, 200));
    }
}
