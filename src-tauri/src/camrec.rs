//! 27 Nov: the client bar's camera records an EVE client to a video file on this PC, in the
//! app's Videos folder: what the client shows, with its own sound when Windows can give it
//! (process loopback, as the hole watch's listening). Nothing leaves the PC.
//!
//! Files are `cam <character> <date> <time>.mp4`: H.265 (or H.264) made by the graphics card's
//! encoder through Windows' Media Foundation, with AAC sound (mfrec.rs, 7 Dec), or the older
//! `.avi` with Motion-JPEG pictures and 16-bit stereo sound when the card can't (or 📹's settings
//! say MJPEG). A new file every 10 minutes (or when the client's size changes).

use std::collections::HashMap;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tauri::AppHandle;

const PART: Duration = Duration::from_secs(600);
const PART_BYTES: u64 = 900 << 20;
/// 28 Nov: what each kind of recording uses: pictures this wide at most (0: the client's own
/// size), and JPEG quality. Intel watches are long and slow; gameplay is the client as it is.
fn look_for(kind: &str) -> (u32, u8) {
    match kind {
        "gameplay" => (0, 92),
        "intel" => (1920, 85),
        _ => (1920, 80),
    }
}
pub const AUDIO_RATE: u32 = 48_000;

/// 19 Dec: what a recording is for. 📹's own recording is kept as it is; the instant replay
/// keeps a rolling few minutes in short parts (replay.rs saves them on demand); always-on
/// surveillance writes 5-minute segments, the oldest removed at the age / space limits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Purpose {
    Record,
    Replay,
    Watch,
    /// A 👁 watch session (sessions.rs).
    Session,
}

impl Purpose {
    /// Its key in RECORDINGS: 📹's own under the character's name (as before), the others apart,
    /// so a client can have all three at once.
    pub fn key(self, name: &str) -> String {
        match self {
            Purpose::Record => name.to_string(),
            Purpose::Replay => format!("replay:{name}"),
            Purpose::Watch => format!("watch:{name}"),
            Purpose::Session => format!("session:{name}"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Purpose::Record => "record",
            Purpose::Replay => "replay",
            Purpose::Watch => "watch",
            Purpose::Session => "session",
        }
    }
}

struct Recording {
    stop: Arc<AtomicBool>,
    started: Instant,
    fps: u32,
    /// The file being written, bytes so far (all parts), parts, whether sound is in it.
    state: Arc<Mutex<(PathBuf, u64, u32, bool)>>,
    purpose: Purpose,
    who: String,
    /// Set: finish the part being written now and start the next (saving a replay).
    cut: Arc<AtomicBool>,
}

static RECORDINGS: LazyLock<Mutex<HashMap<String, Recording>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// An AVI file being written: Motion-JPEG video, and PCM sound if `audio`.
pub struct Avi {
    file: std::io::BufWriter<std::fs::File>,
    w: u32,
    h: u32,
    fps: u32,
    audio: bool,
    frames: u32,
    audio_bytes: u64,
    /// Offset of the movi list's 'movi' word (idx1 offsets count from it), and the index.
    movi_at: u64,
    index: Vec<([u8; 4], u32, u32)>,
    written: u64,
}

fn u32le(v: u32) -> [u8; 4] {
    v.to_le_bytes()
}

impl Avi {
    fn header(&self) -> Vec<u8> {
        let mut strl_v = Vec::new();
        // strh (video)
        strl_v.extend(b"strh");
        strl_v.extend(u32le(56));
        strl_v.extend(b"vids");
        strl_v.extend(b"MJPG");
        strl_v.extend(u32le(0)); // flags
        strl_v.extend([0u8; 4]); // priority, language
        strl_v.extend(u32le(0)); // initial frames
        strl_v.extend(u32le(1)); // scale
        strl_v.extend(u32le(self.fps)); // rate
        strl_v.extend(u32le(0)); // start
        strl_v.extend(u32le(self.frames)); // length
        strl_v.extend(u32le(1 << 20)); // suggested buffer
        strl_v.extend(u32le(u32::MAX)); // quality
        strl_v.extend(u32le(0)); // sample size
        strl_v.extend([0u8; 4]);
        strl_v.extend((self.w as u16).to_le_bytes());
        strl_v.extend((self.h as u16).to_le_bytes());
        // strf: BITMAPINFOHEADER
        strl_v.extend(b"strf");
        strl_v.extend(u32le(40));
        strl_v.extend(u32le(40));
        strl_v.extend(u32le(self.w));
        strl_v.extend(u32le(self.h));
        strl_v.extend(1u16.to_le_bytes());
        strl_v.extend(24u16.to_le_bytes());
        strl_v.extend(b"MJPG");
        strl_v.extend(u32le(self.w * self.h * 3));
        strl_v.extend([0u8; 16]);

        let mut strl_a = Vec::new();
        if self.audio {
            let block = 4u32;
            strl_a.extend(b"strh");
            strl_a.extend(u32le(56));
            strl_a.extend(b"auds");
            strl_a.extend(u32le(0));
            strl_a.extend(u32le(0));
            strl_a.extend([0u8; 4]);
            strl_a.extend(u32le(0));
            strl_a.extend(u32le(block)); // scale
            strl_a.extend(u32le(AUDIO_RATE * block)); // rate (bytes a second)
            strl_a.extend(u32le(0));
            strl_a.extend(u32le((self.audio_bytes / block as u64) as u32)); // length in blocks
            strl_a.extend(u32le(AUDIO_RATE * block));
            strl_a.extend(u32le(u32::MAX));
            strl_a.extend(u32le(block)); // sample size
            strl_a.extend([0u8; 8]);
            strl_a.extend(b"strf");
            strl_a.extend(u32le(18));
            strl_a.extend(1u16.to_le_bytes()); // PCM
            strl_a.extend(2u16.to_le_bytes());
            strl_a.extend(u32le(AUDIO_RATE));
            strl_a.extend(u32le(AUDIO_RATE * block));
            strl_a.extend((block as u16).to_le_bytes());
            strl_a.extend(16u16.to_le_bytes());
            strl_a.extend(0u16.to_le_bytes());
        }

        let list = |kind: &[u8; 4], body: &[u8]| -> Vec<u8> {
            let mut out = Vec::new();
            out.extend(b"LIST");
            out.extend(u32le(body.len() as u32 + 4));
            out.extend(kind);
            out.extend(body);
            out
        };
        let mut hdrl = Vec::new();
        hdrl.extend(b"avih");
        hdrl.extend(u32le(56));
        hdrl.extend(u32le(1_000_000 / self.fps.max(1)));
        hdrl.extend(u32le(0));
        hdrl.extend(u32le(0));
        hdrl.extend(u32le(0x10)); // has an index
        hdrl.extend(u32le(self.frames));
        hdrl.extend(u32le(0));
        hdrl.extend(u32le(if self.audio { 2 } else { 1 }));
        hdrl.extend(u32le(1 << 20));
        hdrl.extend(u32le(self.w));
        hdrl.extend(u32le(self.h));
        hdrl.extend([0u8; 16]);
        hdrl.extend(list(b"strl", &strl_v));
        if self.audio {
            hdrl.extend(list(b"strl", &strl_a));
        }
        let hdrl = list(b"hdrl", &hdrl);

        let mut out = Vec::new();
        out.extend(b"RIFF");
        // RIFF size: everything after these 8 bytes (header, movi list, idx1).
        let movi_size = 4 + self.written;
        let idx = if self.index.is_empty() { 0 } else { 8 + 16 * self.index.len() as u64 };
        out.extend(u32le((4 + hdrl.len() as u64 + 8 + movi_size + idx) as u32));
        out.extend(b"AVI ");
        out.extend(hdrl);
        out.extend(b"LIST");
        out.extend(u32le(movi_size as u32));
        out.extend(b"movi");
        out
    }

    pub fn create(path: &Path, w: u32, h: u32, fps: u32, audio: bool) -> std::io::Result<Avi> {
        let file = std::fs::File::create(path)?;
        let mut avi = Avi { file: std::io::BufWriter::new(file), w, h, fps, audio, frames: 0, audio_bytes: 0, movi_at: 0, index: Vec::new(), written: 0 };
        let head = avi.header();
        avi.movi_at = head.len() as u64 - 4;
        avi.file.write_all(&head)?;
        Ok(avi)
    }

    fn chunk(&mut self, id: [u8; 4], data: &[u8]) -> std::io::Result<()> {
        let offset = (4 + self.written) as u32;
        self.file.write_all(&id)?;
        self.file.write_all(&u32le(data.len() as u32))?;
        self.file.write_all(data)?;
        let mut n = 8 + data.len() as u64;
        if data.len() % 2 == 1 {
            self.file.write_all(&[0])?;
            n += 1;
        }
        self.index.push((id, offset, data.len() as u32));
        self.written += n;
        Ok(())
    }

    pub fn picture(&mut self, jpeg: &[u8]) -> std::io::Result<()> {
        self.frames += 1;
        self.chunk(*b"00dc", jpeg)
    }

    pub fn sound(&mut self, pcm: &[u8]) -> std::io::Result<()> {
        if !self.audio || pcm.is_empty() {
            return Ok(());
        }
        self.audio_bytes += pcm.len() as u64;
        self.chunk(*b"01wb", pcm)
    }

    pub fn bytes(&self) -> u64 {
        self.written
    }

    /// Write the index and the final header.
    pub fn finish(mut self) -> std::io::Result<()> {
        self.file.write_all(b"idx1")?;
        self.file.write_all(&u32le(16 * self.index.len() as u32))?;
        for (id, offset, size) in &self.index {
            self.file.write_all(id)?;
            self.file.write_all(&u32le(if id == b"00dc" { 0x10 } else { 0 }))?;
            self.file.write_all(&u32le(*offset))?;
            self.file.write_all(&u32le(*size))?;
        }
        let head = self.header();
        debug_assert_eq!(head.len() as u64 - 4, self.movi_at);
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&head)?;
        self.file.flush()
    }
}

/// "2026-11-27 22-41-05" in this PC's time.
pub fn local_stamp() -> String {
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
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        format!("{secs}")
    }
}

fn file_name(character: &str, ext: &str) -> String {
    format!("cam {} {}.{ext}", safe_name(character), local_stamp())
}

/// A character's name as a file or folder name.
pub fn safe_name(character: &str) -> String {
    let safe: String = character.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '\'' { c } else { '_' }).collect();
    safe.trim().to_string()
}

/// `dir/name`, or `dir/stem (2).ext` and so on when that file is already there (two parts
/// started in the same second, a replay saved twice).
pub fn unused_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = name.rsplit_once('.').map_or((name, ""), |(s, e)| (s, e));
    (2..1000)
        .map(|n| dir.join(if ext.is_empty() { format!("{stem} ({n})") } else { format!("{stem} ({n}).{ext}") }))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// 7 Dec: what a recording is written as: an MP4 from the graphics card's encoder, or the old AVI.
enum Out {
    Avi(Avi),
    #[cfg(windows)]
    Mp4(crate::mfrec::Mp4),
}

impl Out {
    fn size(&self) -> (u32, u32) {
        match self {
            Out::Avi(a) => (a.w, a.h),
            #[cfg(windows)]
            Out::Mp4(m) => (m.w, m.h),
        }
    }

    fn bytes(&self) -> u64 {
        match self {
            Out::Avi(a) => a.bytes(),
            #[cfg(windows)]
            Out::Mp4(m) => m.bytes(),
        }
    }

    fn finish(self) -> Result<(), String> {
        match self {
            Out::Avi(a) => a.finish().map_err(|e| e.to_string()),
            #[cfg(windows)]
            Out::Mp4(m) => m.finish(),
        }
    }

    fn sound(&mut self, pcm: &[u8]) -> Result<(), String> {
        match self {
            Out::Avi(a) => a.sound(pcm).map_err(|e| e.to_string()),
            #[cfg(windows)]
            Out::Mp4(m) => m.sound(pcm),
        }
    }
}

/// The file for a new part: an MP4 in the codec asked for (H.265, falling back to H.264), else
/// the AVI. Its path and whether it has sound.
fn open_out(dir: &Path, name: &str, codec: &str, w: u32, h: u32, fps: u32, with_sound: bool) -> Result<(Out, PathBuf), String> {
    #[cfg(windows)]
    {
        let mut tries: Vec<crate::mfrec::Codec> = Vec::new();
        if let Some(first) = crate::mfrec::Codec::from_name(codec) {
            tries.push(first);
            if first == crate::mfrec::Codec::Hevc {
                tries.push(crate::mfrec::Codec::H264);
            }
        }
        for c in tries {
            let path = unused_path(dir, &file_name(name, "mp4"));
            match crate::mfrec::Mp4::create(&path, w, h, fps, c, with_sound) {
                Ok(m) => {
                    log::info!("camera: {name}: {} {}x{} at {fps}/s{}", c.label(), m.w, m.h, if with_sound { " with sound" } else { "" });
                    return Ok((Out::Mp4(m), path));
                }
                Err(e) => {
                    log::warn!("camera: {name}: {e}");
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
    }
    let _ = codec;
    let path = unused_path(dir, &file_name(name, "avi"));
    match Avi::create(&path, w, h, fps, with_sound) {
        Ok(a) => Ok((Out::Avi(a), path)),
        Err(e) => Err(format!("couldn't write {} ({e})", path.display())),
    }
}

fn handle_of(character: &str) -> Option<isize> {
    crate::clipboard::open_clients().into_iter().find(|(name, _)| name == character).map(|(_, h)| h)
}

/// Start recording `character`'s client (already recording: nothing changes).
#[tauri::command]
pub fn camrec_start(app: AppHandle, name: String, fps: Option<u32>, kind: Option<String>) -> Result<String, String> {
    let fps = fps.unwrap_or(5).clamp(1, 60);
    let kind = kind.unwrap_or_else(|| "intel".into());
    if RECORDINGS.lock().unwrap().contains_key(&name) {
        return Ok(format!("Already recording {name}."));
    }
    let dir = crate::devrec::kind_dir(&app, crate::devrec::Kind::Videos)?;
    start_purpose(&app, &name, fps, &kind, Purpose::Record, dir, PART)?;
    log::info!("camera: recording {name} ({kind}) at {fps}/s");
    Ok(format!("Recording {name} to {}.", crate::devrec::kind_dir(&app, crate::devrec::Kind::Videos).map(|d| d.display().to_string()).unwrap_or_default()))
}

/// 19 Dec: the instant replay or surveillance of one client (replay.rs), into its own folder in
/// parts of `part`. Already running: nothing changes.
pub fn start_background(app: &AppHandle, name: &str, purpose: Purpose, fps: u32, dir: PathBuf, part: Duration) -> Result<(), String> {
    if RECORDINGS.lock().unwrap().contains_key(&purpose.key(name)) {
        return Ok(());
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    start_purpose(app, name, fps.clamp(1, 30), "intel", purpose, dir, part)?;
    log::info!("camera: {} for {name} on at {fps}/s", purpose.label());
    Ok(())
}

fn start_purpose(app: &AppHandle, name: &str, fps: u32, kind: &str, purpose: Purpose, dir: PathBuf, part: Duration) -> Result<(), String> {
    let (width, quality) = look_for(kind);
    let key = purpose.key(name);
    let mut all = RECORDINGS.lock().unwrap();
    if all.contains_key(&key) {
        return Ok(());
    }
    let handle = handle_of(name).ok_or_else(|| format!("{name}'s client isn't open."))?;
    let stop = Arc::new(AtomicBool::new(false));
    let cut = Arc::new(AtomicBool::new(false));
    let state = Arc::new(Mutex::new((PathBuf::new(), 0u64, 0u32, false)));
    all.insert(key.clone(), Recording { stop: stop.clone(), started: Instant::now(), fps, state: state.clone(), purpose, who: name.to_string(), cut: cut.clone() });
    drop(all);
    let name = name.to_string();

    // 7 Dec: H.265 by default (📹's settings: H.265, H.264 or MJPEG).
    let codec = crate::clientbar::clientbar_cam_prefs(app.clone())["codec"].as_str().unwrap_or("hevc").to_string();
    // Its sound, into a shared buffer the picture loop empties.
    let sound: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let hearing = Arc::new(AtomicBool::new(false));
    sound::start(&name, sound.clone(), hearing.clone(), stop.clone());

    let who = name.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("camrec-{}", purpose.label()))
        .spawn(move || {
            record(&who, handle, &dir, fps, (width, quality), &codec, part, (&stop, &cut), &state, &sound, &hearing);
            RECORDINGS.lock().unwrap().remove(&key);
            stop.store(true, Ordering::SeqCst);
        });
    if let Err(e) = spawned {
        RECORDINGS.lock().unwrap().remove(&purpose.key(&name));
        return Err(e.to_string());
    }
    Ok(())
}

/// What a look at a client gave.
pub enum Got {
    New(crate::capture::Picture),
    /// It drew nothing new: the last picture still holds.
    Same,
    /// Minimized, closed, or another window by now.
    Nothing,
}

/// 31 Dec (local-gpu-plan: "recording on the GPU"): where a recording's pictures come from:
/// Windows' own capture on the graphics card, as the watching uses. Asking the window to print
/// itself, as before, made the client and the processor do that work for every picture. It's still
/// the way where Windows can't capture, or would draw its yellow border around the client.
pub struct Source {
    name: String,
    handle: isize,
    width: u32,
    #[cfg(windows)]
    capture: Option<crate::planetscan::wgc::Capture>,
    old_way: bool,
    failures: u32,
    last_new: Instant,
    /// How long a look waits for a picture of right now (`Capture::freshen`); only when looking
    /// so seldom that the waiting ones are old.
    fresh: Duration,
}

/// EVE draws all the time: a client that's quiet this long is minimized, closed or restarted.
const QUIET: Duration = Duration::from_secs(3);

impl Source {
    /// `width`: pictures about this wide at most (0: the client's own size); `fps`: how often it
    /// will be looked at.
    pub fn new(name: &str, handle: isize, width: u32, fps: u32) -> Source {
        Source {
            name: name.to_string(),
            handle,
            width: if width == 0 { 8192 } else { width },
            #[cfg(windows)]
            capture: None,
            old_way: cfg!(not(windows)),
            failures: 0,
            last_new: Instant::now(),
            fresh: Duration::from_millis(if fps <= 5 { 60 } else { 0 }),
        }
    }

    pub fn on_card(&self) -> bool {
        !self.old_way
    }

    /// The client has another window now (restarted).
    fn moved_to(&mut self, handle: isize) {
        if handle != self.handle {
            self.handle = handle;
            #[cfg(windows)]
            {
                self.capture = None;
            }
            self.last_new = Instant::now();
        }
    }

    pub fn look(&mut self) -> Got {
        #[cfg(windows)]
        if !self.old_way {
            return self.from_card();
        }
        match crate::capture::window_picture(self.handle, self.width) {
            Ok(pic) => Got::New(pic),
            Err(_) => Got::Nothing,
        }
    }

    #[cfg(windows)]
    fn from_card(&mut self) -> Got {
        use crate::planetscan::wgc::Capture;
        if self.capture.is_none() {
            match Capture::start(self.handle) {
                Ok(c) if c.border => return self.the_old_way("Windows would draw a border around it"),
                Ok(c) => {
                    self.capture = Some(c);
                    self.last_new = Instant::now();
                }
                Err(e) => return self.failed(&e),
            }
        }
        let Some(capture) = self.capture.as_mut() else { return Got::Nothing };
        capture.freshen(self.fresh);
        // The card only halves: a client a bit wider than asked stays as it is.
        match capture.look(&[], Some(self.width.saturating_mul(3) / 2)) {
            Ok(Some(look)) => {
                self.failures = 0;
                self.last_new = Instant::now();
                match look.small {
                    Some((w, h, bgra)) => Got::New(crate::capture::Picture { width: w as u32, height: h as u32, bgra }),
                    None => Got::Same,
                }
            }
            Ok(None) if self.last_new.elapsed() > QUIET => Got::Nothing,
            Ok(None) => Got::Same,
            Err(e) => self.failed(&e),
        }
    }

    /// Five times in a row without a picture, with its window there: the old way from here on.
    #[cfg(windows)]
    fn failed(&mut self, why: &str) -> Got {
        self.capture = None;
        if handle_of(&self.name) != Some(self.handle) {
            return Got::Nothing;
        }
        self.failures += 1;
        if self.failures >= 5 { self.the_old_way(why) } else { Got::Nothing }
    }

    #[cfg(windows)]
    fn the_old_way(&mut self, why: &str) -> Got {
        log::info!("camera: {} isn't recorded from the graphics card: {why}", self.name);
        self.capture = None;
        self.old_way = true;
        self.look()
    }
}

#[allow(clippy::too_many_arguments)]
fn record(name: &str, handle: isize, dir: &Path, fps: u32, (width, quality): (u32, u8), codec: &str, part: Duration, (stop, cut): (&AtomicBool, &AtomicBool), state: &Mutex<(PathBuf, u64, u32, bool)>, sound: &Mutex<Vec<u8>>, hearing: &AtomicBool) {
    let every = Duration::from_secs_f64(1.0 / fps as f64);
    // Give the sound a moment to start, so the first file knows whether it has sound.
    std::thread::sleep(Duration::from_millis(400));
    let mut out: Option<(Out, Instant, u64)> = None; // file, its start, pictures due so far
    // The last picture (BGRA) and, for an AVI, its JPEG (made once, repeated while nothing new).
    let mut last: Option<crate::capture::Picture> = None;
    let mut last_jpeg: Option<Vec<u8>> = None;
    let mut gone_since: Option<Instant> = None;
    let mut total_before = 0u64;
    let mut source = Source::new(name, handle, width, fps);
    while !stop.load(Ordering::SeqCst) {
        let tick = Instant::now();
        let got = match source.look() {
            Got::New(pic) if pic.width >= 64 && pic.height >= 64 => Some(pic),
            Got::New(_) | Got::Nothing => None,
            Got::Same => {
                gone_since = None;
                None
            }
        };
        let quiet = got.is_none() && source.last_new.elapsed() > QUIET || got.is_none() && !source.on_card();
        match &got {
            Some(_) => gone_since = None,
            None if !quiet => {}
            None => {
                // Closed or changed window (logged in: same window; restarted: a new one).
                if let Some(h) = handle_of(name) {
                    source.moved_to(h);
                }
                let since = *gone_since.get_or_insert_with(Instant::now);
                if since.elapsed() > Duration::from_secs(20) && handle_of(name).is_none() {
                    log::info!("camera: {name}'s client closed, recording stopped");
                    break;
                }
            }
        }
        if let Some(pic) = got {
            last = Some(pic);
            last_jpeg = None;
        }
        let Some(pic) = last.as_ref() else {
            std::thread::sleep(every);
            continue;
        };
        let (w, h) = (pic.width & !1, pic.height & !1);
        // A new file every part (10 minutes for 📹), past 900 MB, when the size changes, or when a
        // saved replay asks for the part being written.
        let cut_now = out.is_some() && cut.swap(false, Ordering::SeqCst);
        let new_file = cut_now || out.as_ref().is_none_or(|(o, t, _)| t.elapsed() >= part || o.bytes() >= PART_BYTES || o.size() != (w, h) && o.size() != (pic.width, pic.height));
        if new_file {
            // 19 Dec: never fill the drive (a full drive takes EVE's own files down with it).
            if crate::replay::drive_too_full(dir) {
                log::warn!("camera: {name}: the recordings drive is nearly full: recording stopped");
                break;
            }
            if let Some((old, _, _)) = out.take() {
                total_before += old.bytes();
                if let Err(e) = old.finish() {
                    log::warn!("camera: couldn't finish a file ({e})");
                }
            }
            let with_sound = hearing.load(Ordering::SeqCst);
            match open_out(dir, name, codec, pic.width, pic.height, fps, with_sound) {
                Ok((o, path)) => {
                    let mut s = state.lock().unwrap();
                    s.0 = path;
                    s.2 += 1;
                    s.3 = with_sound;
                    drop(s);
                    sound.lock().unwrap().clear();
                    out = Some((o, Instant::now(), 0));
                }
                Err(e) => {
                    log::warn!("camera: {e}");
                    break;
                }
            }
        }
        let Some((file, started, due)) = out.as_mut() else { break };
        // Pictures by the clock (a slow capture repeats the last one, so sound and picture agree).
        let want = (started.elapsed().as_secs_f64() * fps as f64).floor() as u64 + 1;
        let mut ok = true;
        while *due < want && ok {
            ok = match file {
                Out::Avi(a) => {
                    if last_jpeg.is_none() {
                        let mut jpeg = Vec::with_capacity(200 * 1024);
                        if jpeg_encoder::Encoder::new(&mut jpeg, quality).encode(&pic.bgra, pic.width as u16, pic.height as u16, jpeg_encoder::ColorType::Bgra).is_ok() {
                            last_jpeg = Some(jpeg);
                        }
                    }
                    last_jpeg.as_ref().is_some_and(|j| a.picture(j).is_ok())
                }
                #[cfg(windows)]
                Out::Mp4(m) => m.picture(&pic.bgra, pic.width).map_err(|e| log::warn!("camera: {name}: {e}")).is_ok(),
            };
            *due += 1;
        }
        let pcm: Vec<u8> = std::mem::take(&mut *sound.lock().unwrap());
        ok = ok && file.sound(&pcm).is_ok();
        if !ok {
            log::warn!("camera: writing {name}'s video failed (disk full?)");
            break;
        }
        state.lock().unwrap().1 = total_before + file.bytes();
        std::thread::sleep(every.saturating_sub(tick.elapsed()));
    }
    if let Some((file, _, _)) = out.take() {
        let _ = file.finish();
    }
    log::info!("camera: {name}'s recording saved");
}

#[tauri::command]
pub fn camrec_stop(name: String) -> String {
    match RECORDINGS.lock().unwrap().get(&name) {
        Some(r) => {
            r.stop.store(true, Ordering::SeqCst);
            format!("Stopped recording {name}; the video is in the Videos folder.")
        }
        None => format!("{name} wasn't being recorded."),
    }
}

/// Every recording 📹 made now: name, seconds, MB, file, parts, whether it has sound (the
/// instant replays and surveillance aren't in it: background_status).
#[tauri::command]
pub fn camrec_status() -> Vec<serde_json::Value> {
    RECORDINGS
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, r)| r.purpose == Purpose::Record)
        .map(|(name, r)| {
            let s = r.state.lock().unwrap();
            serde_json::json!({
                "name": name, "secs": r.started.elapsed().as_secs(), "fps": r.fps,
                "mb": (s.1 as f64 / 1048576.0 * 10.0).round() / 10.0,
                "file": s.0.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default(),
                "parts": s.2, "sound": s.3,
            })
        })
        .collect()
}

pub fn is_recording(name: &str) -> bool {
    RECORDINGS.lock().unwrap().contains_key(name)
}

/// 19 Dec: the instant replays and surveillance running: (character, purpose, seconds, bytes,
/// the file being written).
pub fn background_status() -> Vec<(String, Purpose, u64, u64, PathBuf)> {
    RECORDINGS
        .lock()
        .unwrap()
        .values()
        .filter(|r| r.purpose != Purpose::Record)
        .map(|r| {
            let s = r.state.lock().unwrap();
            (r.who.clone(), r.purpose, r.started.elapsed().as_secs(), s.1, s.0.clone())
        })
        .collect()
}

pub fn is_running(name: &str, purpose: Purpose) -> bool {
    RECORDINGS.lock().unwrap().contains_key(&purpose.key(name))
}

/// Stop one client's replay or surveillance (its last part is finished).
pub fn stop_background(name: &str, purpose: Purpose) {
    if let Some(r) = RECORDINGS.lock().unwrap().get(&purpose.key(name)) {
        r.stop.store(true, Ordering::SeqCst);
    }
}

/// Finish the part being written now (a replay being saved): the file it was writing, once
/// that file is closed and the next one has started (at most `wait`), else None.
pub fn cut_and_wait(name: &str, purpose: Purpose, wait: Duration) -> Option<PathBuf> {
    let (cut, state) = {
        let all = RECORDINGS.lock().unwrap();
        let r = all.get(&purpose.key(name))?;
        (r.cut.clone(), r.state.clone())
    };
    let (was, parts) = {
        let s = state.lock().unwrap();
        (s.0.clone(), s.2)
    };
    cut.store(true, Ordering::SeqCst);
    let until = Instant::now() + wait;
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
        if state.lock().unwrap().2 != parts {
            return Some(was);
        }
        if !RECORDINGS.lock().unwrap().contains_key(&purpose.key(name)) {
            // Stopped meanwhile: its last part was finished on the way out.
            return Some(was);
        }
    }
    None
}

/// Stop every recording (the app is closing): their files are finished.
pub fn stop_all() {
    let all: Vec<Arc<AtomicBool>> = RECORDINGS.lock().unwrap().values().map(|r| r.stop.clone()).collect();
    for s in &all {
        s.store(true, Ordering::SeqCst);
    }
    if !all.is_empty() {
        std::thread::sleep(Duration::from_millis(600));
    }
}

/// The client's own sound (Windows 10 2004 or newer), as 16-bit stereo.
mod sound {
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};

    #[cfg(windows)]
    pub fn start(character: &str, out: Arc<Mutex<Vec<u8>>>, hearing: Arc<AtomicBool>, stop: Arc<AtomicBool>) {
        use std::sync::atomic::Ordering;
        let Some(pid) = crate::clientaudio::eve_pid(character) else { return };
        let who = character.to_string();
        std::thread::spawn(move || {
            let run = || -> Result<(), Box<dyn std::error::Error>> {
                let _ = wasapi::initialize_mta();
                let format = wasapi::WaveFormat::new(16, 16, wasapi::SampleType::Int, super::AUDIO_RATE as usize, 2, None);
                let block = format.get_blockalign() as usize;
                let mut client = wasapi::AudioClient::new_application_loopback_client(pid, true)?;
                client.initialize_client(&format, wasapi::Direction::Capture, wasapi::StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 }, None)?;
                let event = client.set_get_eventhandle()?;
                let capture = client.get_audiocaptureclient()?;
                client.start_stream()?;
                hearing.store(true, Ordering::SeqCst);
                let mut queue = std::collections::VecDeque::new();
                while !stop.load(Ordering::SeqCst) {
                    if capture.get_next_packet_size()?.unwrap_or(0) > 0 {
                        capture.read_from_device_to_deque(&mut queue)?;
                    }
                    let n = queue.len() / block * block;
                    if n > 0 {
                        let mut buf = out.lock().unwrap();
                        buf.extend(queue.drain(..n));
                        // Nobody's taking it (no file yet): keep at most 10 s.
                        let max = super::AUDIO_RATE as usize * block * 10;
                        if buf.len() > max {
                            let cut = (buf.len() - max) / block * block;
                            buf.drain(..cut);
                        }
                    }
                    let _ = event.wait_for_event(200);
                }
                let _ = client.stop_stream();
                Ok(())
            };
            if let Err(e) = run() {
                log::warn!("camera: no sound from {who}'s client ({e}); recording pictures only");
            }
            hearing.store(false, Ordering::SeqCst);
        });
    }

    #[cfg(not(windows))]
    pub fn start(_character: &str, _out: Arc<Mutex<Vec<u8>>>, _hearing: Arc<AtomicBool>, _stop: Arc<AtomicBool>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_playable_avi_layout() {
        let path = std::env::temp_dir().join(format!("dr-camrec-{}.avi", std::process::id()));
        let mut avi = Avi::create(&path, 64, 36, 5, true).unwrap();
        avi.picture(&[0xFF, 0xD8, 1, 2, 3, 0xFF, 0xD9]).unwrap();
        avi.sound(&[0u8; 400]).unwrap();
        avi.picture(&[0xFF, 0xD8, 4, 0xFF, 0xD9, 0]).unwrap();
        avi.finish().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize, bytes.len() - 8);
        assert_eq!(&bytes[8..12], b"AVI ");
        // Two pictures, both streams.
        let avih = bytes.windows(4).position(|w| w == b"avih").unwrap();
        assert_eq!(u32::from_le_bytes(bytes[avih + 24..avih + 28].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(bytes[avih + 32..avih + 36].try_into().unwrap()), 2);
        // The movi list's size matches its contents, and the index follows it.
        let movi = bytes.windows(4).position(|w| w == b"movi").unwrap();
        let size = u32::from_le_bytes(bytes[movi - 4..movi].try_into().unwrap()) as usize;
        assert_eq!(&bytes[movi + size..movi + size + 4], b"idx1");
        // The first index entry points at the first picture (offset from 'movi').
        let idx = movi + size;
        let off = u32::from_le_bytes(bytes[idx + 16..idx + 20].try_into().unwrap()) as usize;
        assert_eq!(&bytes[movi + off..movi + off + 4], b"00dc");
    }
}
