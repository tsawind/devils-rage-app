//! 28 Nov: the client power tests' sound check. With 33 clients playing the login music nobody
//! can hear one of them stutter, so Peepshow listens to one parked client's own sound (Windows'
//! process loopback, as the camera recordings do) and counts the gaps where it drops out: short
//! runs of dead silence (or no sound delivered at all) in the middle of sound. Nothing is
//! recorded or kept: only the counts. Nothing in EVE is changed.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 5 ms blocks at 48 kHz.
const RATE: usize = 48_000;
const BLOCK: usize = 240;
const BLOCK_MS: u32 = 5;
/// Louder than this is "sound"; quieter than `ZERO` is dead silence (a dropout, not a quiet bit).
const AUDIBLE: f32 = 0.002;
const ZERO: f32 = 0.000_01;
/// A dropout is dead silence this long between two bits of sound.
const DROPOUT_MS: std::ops::RangeInclusive<u32> = 15..=600;
/// The check stops by itself when the page stops asking.
const PAGE_TIMEOUT: Duration = Duration::from_secs(10);

/// Counts sound, silence and dropouts in a stream of samples (mono, 48 kHz).
#[derive(Debug, Default, Clone)]
pub struct Analyzer {
    block: Vec<f32>,
    zero_run: u32,
    last_was_audible: bool,
    pub blocks: u64,
    pub audible: u64,
    pub dropouts: u32,
    pub dropout_blocks: u64,
}

impl Analyzer {
    pub fn feed(&mut self, mono: &[f32]) {
        for s in mono {
            self.block.push(*s);
            if self.block.len() == BLOCK {
                let peak = self.block.iter().fold(0f32, |m, v| m.max(v.abs()));
                self.block.clear();
                self.one_block(peak);
            }
        }
    }

    /// `n` blocks of nothing (sound that was never delivered).
    pub fn feed_nothing(&mut self, n: u32) {
        for _ in 0..n {
            self.one_block(0.0);
        }
    }

    fn one_block(&mut self, peak: f32) {
        self.blocks += 1;
        if peak < ZERO {
            self.zero_run += 1;
            return;
        }
        let audible = peak > AUDIBLE;
        if self.zero_run > 0 {
            let ms = self.zero_run * BLOCK_MS;
            if self.last_was_audible && audible && DROPOUT_MS.contains(&ms) {
                self.dropouts += 1;
                self.dropout_blocks += self.zero_run as u64;
            }
            self.zero_run = 0;
        }
        if audible {
            self.audible += 1;
        }
        self.last_was_audible = audible;
    }

    pub fn reset(&mut self) {
        *self = Analyzer::default();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SoundCheck {
    pub name: String,
    pub running: bool,
    pub seconds: f32,
    /// How much of the time the client was making sound (a test needs some).
    pub audible_pct: f32,
    pub dropouts: u32,
    pub dropouts_per_min: f32,
    /// How much of the time was lost to dropouts.
    pub dropout_pct: f32,
    /// Windows' own "the sound glitched" marks.
    pub glitches: u32,
    pub error: Option<String>,
}

struct Shared {
    name: String,
    analyzer: Analyzer,
    glitches: u32,
    error: Option<String>,
    stop: Arc<AtomicBool>,
    asked: Instant,
}

static SHARED: Mutex<Option<Shared>> = Mutex::new(None);

fn status_of(s: &Shared) -> SoundCheck {
    let a = &s.analyzer;
    let seconds = a.blocks as f32 * BLOCK_MS as f32 / 1000.0;
    let pct = |n: u64| if a.blocks == 0 { 0.0 } else { n as f32 / a.blocks as f32 * 100.0 };
    SoundCheck {
        name: s.name.clone(),
        running: !s.stop.load(Ordering::Relaxed),
        seconds,
        audible_pct: pct(a.audible),
        dropouts: a.dropouts,
        dropouts_per_min: if seconds > 0.0 { a.dropouts as f32 / seconds * 60.0 } else { 0.0 },
        dropout_pct: pct(a.dropout_blocks),
        glitches: s.glitches,
        error: s.error.clone(),
    }
}

/// The current numbers (for a saved test result), without counting as the page asking.
pub fn now() -> Option<SoundCheck> {
    SHARED.lock().unwrap().as_ref().map(status_of)
}

/// Listen to this client (by its name in Peepshow: "Login 5", a character).
#[tauri::command]
pub fn soundcheck_start(name: String) -> Result<(), String> {
    soundcheck_stop();
    let handle = crate::clipboard::open_clients().into_iter().find(|(n, _)| *n == name).map(|(_, h)| h).ok_or("that client isn't open")?;
    let pid = imp::pid_of(handle).ok_or("couldn't find that client's program")?;
    let stop = Arc::new(AtomicBool::new(false));
    *SHARED.lock().unwrap() = Some(Shared { name: name.clone(), analyzer: Analyzer::default(), glitches: 0, error: None, stop: stop.clone(), asked: Instant::now() });
    log::info!("sound check: listening to {name} (pid {pid})");
    std::thread::Builder::new()
        .name("sound-check".into())
        .spawn(move || {
            if let Err(err) = imp::listen(pid, &stop) {
                log::info!("sound check stopped: {err}");
                if let Some(s) = SHARED.lock().unwrap().as_mut() {
                    s.error = Some(err);
                }
            }
            stop.store(true, Ordering::Relaxed);
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Start counting again (a new test began).
#[tauri::command]
pub fn soundcheck_reset() {
    if let Some(s) = SHARED.lock().unwrap().as_mut() {
        s.analyzer.reset();
        s.glitches = 0;
    }
}

#[tauri::command]
pub fn soundcheck_status() -> Option<SoundCheck> {
    let mut guard = SHARED.lock().unwrap();
    let s = guard.as_mut()?;
    s.asked = Instant::now();
    Some(status_of(s))
}

#[tauri::command]
pub fn soundcheck_stop() {
    if let Some(s) = SHARED.lock().unwrap().take() {
        s.stop.store(true, Ordering::Relaxed);
    }
}

/// Hand the listening thread's samples to the analyzer; false: stop listening.
fn deliver(mono: &[f32], nothing_blocks: u32, glitch: bool) -> bool {
    let mut guard = SHARED.lock().unwrap();
    let Some(s) = guard.as_mut() else { return false };
    if s.asked.elapsed() > PAGE_TIMEOUT {
        s.stop.store(true, Ordering::Relaxed);
        return false;
    }
    if nothing_blocks > 0 {
        s.analyzer.feed_nothing(nothing_blocks);
    }
    s.analyzer.feed(mono);
    if glitch {
        s.glitches += 1;
    }
    true
}

#[cfg(windows)]
mod imp {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};

    pub fn pid_of(handle: isize) -> Option<u32> {
        let mut pid = 0u32;
        // SAFETY: only reads which process owns the window.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(handle as _, &mut pid) };
        (pid != 0).then_some(pid)
    }

    pub fn listen(pid: u32, stop: &AtomicBool) -> Result<(), String> {
        let _ = wasapi::initialize_mta();
        let format = wasapi::WaveFormat::new(32, 32, wasapi::SampleType::Float, super::RATE, 2, None);
        let block_align = format.get_blockalign() as usize;
        let mut client = wasapi::AudioClient::new_application_loopback_client(pid, true).map_err(|x| x.to_string())?;
        client
            .initialize_client(&format, wasapi::Direction::Capture, wasapi::StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 }, None)
            .map_err(|x| x.to_string())?;
        let event = client.set_get_eventhandle().map_err(|x| x.to_string())?;
        let capture = client.get_audiocaptureclient().map_err(|x| x.to_string())?;
        client.start_stream().map_err(|x| x.to_string())?;
        let mut queue: VecDeque<u8> = VecDeque::new();
        // Where the next packet should start (100 ns units); a later one means sound was missing.
        let mut expected: Option<u64> = None;
        while !stop.load(Ordering::Relaxed) {
            while capture.get_next_packet_size().map_err(|x| x.to_string())?.unwrap_or(0) > 0 {
                let before = queue.len();
                let info = capture.read_from_device_to_deque(&mut queue).map_err(|x| x.to_string())?;
                let added = queue.len() - before;
                if info.flags.silent {
                    for b in queue.iter_mut().skip(before) {
                        *b = 0;
                    }
                }
                let frames = (added / block_align) as u64;
                let mut nothing = 0u32;
                if let Some(at) = expected {
                    // More than 15 ms later than expected: that much sound never came.
                    if info.timestamp > at + 150_000 {
                        let ms = ((info.timestamp - at) / 10_000).min(1000) as u32;
                        nothing = ms / super::BLOCK_MS;
                    }
                }
                expected = Some(info.timestamp + frames * 10_000_000 / super::RATE as u64);
                let whole = queue.len() / block_align * block_align;
                let bytes: Vec<u8> = queue.drain(..whole).collect();
                let samples: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
                let mono: Vec<f32> = samples.chunks_exact(2).map(|f| (f[0] + f[1]) / 2.0).collect();
                if !super::deliver(&mono, nothing, info.flags.data_discontinuity) {
                    let _ = client.stop_stream();
                    return Ok(());
                }
            }
            let _ = event.wait_for_event(200);
        }
        let _ = client.stop_stream();
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use std::sync::atomic::AtomicBool;

    pub fn pid_of(_handle: isize) -> Option<u32> {
        None
    }

    pub fn listen(_pid: u32, _stop: &AtomicBool) -> Result<(), String> {
        Err("the sound check needs Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(ms: usize) -> Vec<f32> {
        (0..ms * RATE / 1000).map(|i| (i as f32 * 0.05).sin() * 0.2).collect()
    }

    #[test]
    fn clean_sound_has_no_dropouts() {
        let mut a = Analyzer::default();
        a.feed(&tone(2000));
        assert_eq!(a.dropouts, 0);
        assert!(a.audible as f32 / a.blocks as f32 > 0.95);
    }

    #[test]
    fn gaps_in_sound_are_dropouts() {
        let mut a = Analyzer::default();
        for _ in 0..4 {
            a.feed(&tone(200));
            a.feed(&vec![0.0; 50 * RATE / 1000]);
        }
        a.feed(&tone(200));
        assert_eq!(a.dropouts, 4);
        // Sound that never came counts too.
        a.feed_nothing(10);
        a.feed(&tone(100));
        assert_eq!(a.dropouts, 5);
    }

    #[test]
    fn long_silence_is_not_a_dropout() {
        let mut a = Analyzer::default();
        a.feed(&tone(200));
        a.feed(&vec![0.0; 2 * RATE]);
        a.feed(&tone(200));
        assert_eq!(a.dropouts, 0);
    }
}
