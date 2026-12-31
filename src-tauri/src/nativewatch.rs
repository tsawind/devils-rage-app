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
/// 29 Dec: after a jump, until the next one can count: two Devoters went 2 seconds apart.
const FLARE_QUIET_MS: u64 = 1500;
/// How many looks a flare may take to come up (half a second).
const FLARE_LOOKS: usize = 4;
/// A flare is orange: green rises over blue by at least this share of what red gains. From Tsa's
/// recordings of 28 and 29 Dec: 0.28 to 0.8 for six jumps, about 0.2 when a window closes.
const FLARE_ORANGE: f64 = 0.24;
/// 30 Dec: the Alpha V911 flickers by itself (a third darker for half a second, then back): two false
/// jumps. A flare puts orange over whatever colour the hole is, so also what is only far above the
/// usual must get warmer by this share of what a flare needs. Ten jumps: 10 to 36 in two looks
/// of half a second; that hole by itself: under 5.
const SOME_ORANGE: f64 = 0.5;
/// And a second later it must still be the same picture (as `alike` counts): orbiting with the
/// camera turning (30 Dec 11:26) brought the sun through the box.
const SAME_PICTURE: f64 = 0.6;
/// A flare glows for about two seconds: this many looks after it came up it must still hold this
/// share of it. A flicker (29 Dec 8:57, too short to be on the recording) doesn't.
const FLARE_HOLDS: u32 = 3;
const FLARE_HELD: f64 = 0.35;
/// And this many looks after it (over a second) the picture must still be there: logging out
/// (29 Dec 11:23) hides every EVE window, which looks brighter, and then goes black.
const FLARE_STAYS: u32 = 10;
/// Darker than this on average is no hole: a black screen. What comes up out of it isn't a jump.
const BLACK: f64 = 6.0;
const BLACK_MS: u64 = 3000;
/// How long after a jump the hole's size is looked at again.
const SETTLED_MS: u64 = 15_000;
/// Smaller than this share of what it was: it reduced (0.6 on 29 Dec, however big the box is).
const SHRUNK: f64 = 0.78;
/// One of your own characters changed system this shortly before the flare: that was them. EVE
/// writes it 2 to 3 seconds before the flare is seen, which is told a second after.
const OWN_JUMP: Duration = Duration::from_secs(8);
/// After a window opened or closed over the hole (it fades in and out).
const WINDOW_MS: u64 = 1000;
/// Something gone (a ship, a signature, a pilot) waits this long: when the client logged out in
/// the meantime, it was only its lists going away.
const GONE_WAIT: Duration = Duration::from_secs(3);
/// How alike the box and the hole it learned are (1: the same). On Tsa's 18 recordings it's 0.8 to
/// 1 with the hole in it, whatever it does, and under 0.5 once the pilot left, a window covers it
/// or the client logs out.
const SAME_HOLE: f64 = 0.8;
const NO_HOLE: f64 = 0.5;
/// A picture as even as this is a window or a black screen.
const EVEN: f64 = 4.0;
/// Looked at once a second: this many to learn the hole, to say it's gone, and that it's back.
const SIGHT_LEARN: u32 = 10;
const SIGHT_GONE: u32 = 10;
const SIGHT_BACK: u32 = 4;
/// Only something with a glow in its middle is learned as the hole (a window may be over it when
/// the watch starts); after this long without one, whatever is there, unless a window was.
const SIGHT_ANYTHING: u64 = 120_000;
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

/// Red, and how far green is over blue, averaged over each part of a picture.
type Tint = [(f64, f64); TINT_W * TINT_H];
const TINT_W: usize = 8;
const TINT_H: usize = 6;
/// A flare is as big as the hole, not as the box drawn around it: its strongest quarter counts.
const TINT_PARTS: usize = TINT_W * TINT_H / 4;

/// From every other pixel of a picture (BGRA).
fn tint_of(bgra: &[u8], w: usize, h: usize) -> Tint {
    let mut sums = [(0i64, 0i64, 0i64); TINT_W * TINT_H];
    for (y, line) in bgra.chunks_exact(w.max(1) * 4).take(h).enumerate() {
        for (x, p) in line.chunks_exact(4).enumerate().skip(y % 2).step_by(2) {
            let sum = &mut sums[y * TINT_H / h * TINT_W + x * TINT_W / w];
            *sum = (sum.0 + p[2] as i64, sum.1 + p[1] as i64 - p[0] as i64, sum.2 + 1);
        }
    }
    sums.map(|(red, warm, n)| (red as f64 / n.max(1) as f64, warm as f64 / n.max(1) as f64))
}

/// Something came up that may be a jump.
struct Rising {
    looks: u32,
    /// How light it was before, and got.
    before: f64,
    top: f64,
    /// The picture before.
    picture: Vec<f64>,
    strength: u32,
}

/// 29 Dec: a jump, not just a big change. From Tsa's recordings: a hole that activates flares up
/// (everything brighter, nothing darker) and fades over two seconds; "Join Fleet?" opening over
/// the hole makes the box dark and plain, and closing it makes it bright again. So only a
/// brightening counts, and not the one that brings back what a window covered.
/// The flare is orange, which a hole's own ripples aren't: that's looked for on its own, so an
/// Archon's ripples don't hide the next jump. Other brightenings still count when they're far
/// above the usual (the page, detector.ts, has only that part).
struct JumpWatch {
    /// What came up and has yet to hold.
    rising: Option<Rising>,
    spike: SpikeWatch,
    before: Option<Vec<u8>>,
    behind: Option<Behind>,
    /// The last half second: colours, how light, and the picture.
    tints: std::collections::VecDeque<(Tint, f64, Vec<u8>)>,
    /// How much warmer a flare makes the hole, at least.
    warmer: f64,
    quiet_until: u64,
}

impl JumpWatch {
    fn new(spreads: f64) -> JumpWatch {
        JumpWatch { rising: None, spike: SpikeWatch::new(spreads), before: None, behind: None, tints: Default::default(), warmer: warmer_for(10.0, false), quiet_until: 0 }
    }

    /// How strong the jump is (1–100), or 0 for none.
    fn push(&mut self, grey: Vec<u8>, tint: Tint, now: u64) -> u32 {
        let light = grey.iter().map(|v| *v as f64).sum::<f64>() / grey.len().max(1) as f64;
        let was = self.tints.iter().map(|(_, light, _)| *light).fold(light, f64::min);
        let changed = self.brightened(grey.clone(), now);
        let (flared, warm) = if self.behind.is_some() || self.spike.seen <= WARMUP { (0, 0.0) } else { self.flared(tint) };
        let changed = if warm >= self.warmer * SOME_ORANGE { changed } else { 0 };
        if self.behind.is_some() {
            // What a window's edge or fade does to the colours isn't a flare either.
            self.tints.clear();
            self.rising = None;
            return 0;
        }
        if self.tints.len() == FLARE_LOOKS {
            self.tints.pop_front();
        }
        let picture = self.tints.front().map_or(&grey, |(_, _, picture)| picture).iter().map(|v| *v as f64).collect();
        self.tints.push_back((tint, light, grey.clone()));
        if light < BLACK {
            self.quiet_until = now + BLACK_MS;
            self.rising = None;
            return 0;
        }
        if let Some(mut up) = self.rising.take() {
            up.looks += 1;
            up.top = up.top.max(light);
            if (up.looks == FLARE_HOLDS && light - up.before < (up.top - up.before) * FLARE_HELD) || light < up.before * 0.5 {
                return 0;
            }
            if up.looks < FLARE_STAYS {
                self.rising = Some(up);
                return 0;
            }
            if alike(&up.picture, &grey) < SAME_PICTURE {
                return 0;
            }
            self.quiet_until = now + FLARE_QUIET_MS.saturating_sub(FLARE_STAYS as u64 * 125);
            self.tints.clear();
            return up.strength;
        }
        let strength = changed.max(flared);
        if strength > 0 && now >= self.quiet_until {
            self.rising = Some(Rising { looks: 0, before: was, top: light, picture, strength });
        }
        0
    }

    /// The orange of a flare, come up within half a second: how strong it is (0: it's none), and
    /// how much warmer it got at all.
    fn flared(&self, tint: Tint) -> (u32, f64) {
        let up = self.tints.iter().map(|(was, _, _)| {
            let mut parts: Vec<(f64, f64)> = tint.iter().zip(was).map(|(now, was)| (now.1 - was.1, now.0 - was.0)).collect();
            parts.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
            let sum = parts[..TINT_PARTS].iter().fold((0.0, 0.0), |sum, part| (sum.0 + part.0, sum.1 + part.1));
            (sum.0 / TINT_PARTS as f64, sum.1 / TINT_PARTS as f64)
        });
        let (mut strength, mut most) = (0, 0.0f64);
        for (warm, red) in up {
            most = most.max(warm);
            if warm >= self.warmer && warm >= FLARE_ORANGE * red {
                strength = strength.max((50.0 + 50.0 * (warm - self.warmer) / self.warmer).min(100.0) as u32);
            }
        }
        (strength, most)
    }

    /// A brightening far above the usual.
    fn brightened(&mut self, grey: Vec<u8>, now: u64) -> u32 {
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

/// How alike two pictures are, however light each is: 1 the same, 0 nothing to do with each other.
fn alike(a: &[f64], b: &[u8]) -> f64 {
    let n = a.len().min(b.len()).max(1) as f64;
    let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().map(|v| *v as f64).sum::<f64>() / n);
    let (mut both, mut va, mut vb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        let (x, y) = (x - ma, *y as f64 - mb);
        both += x * y;
        va += x * x;
        vb += y * y;
    }
    // The spread of the new one: an even picture is like nothing.
    if (vb / n).sqrt() < EVEN || va <= 0.0 { 0.0 } else { both / (va * vb).sqrt() }
}

fn even(grey: &[u8]) -> bool {
    let n = grey.len().max(1) as f64;
    let mean = grey.iter().map(|v| *v as f64).sum::<f64>() / n;
    (grey.iter().map(|v| (*v as f64 - mean).powi(2)).sum::<f64>() / n).sqrt() < EVEN
}

/// The middle half of the box clearly lighter than the rest.
fn glows(grey: &[u8]) -> bool {
    let (mut middle, mut rest) = ((0u64, 0u64), (0u64, 0u64));
    for (i, v) in grey.iter().enumerate() {
        let (x, y) = (i % LOOK_W, i / LOOK_W);
        let inside = (LOOK_W / 4..LOOK_W * 3 / 4).contains(&x) && (LOOK_H / 4..LOOK_H * 3 / 4).contains(&y);
        let sum = if inside { &mut middle } else { &mut rest };
        *sum = (sum.0 + *v as u64, sum.1 + 1);
    }
    middle.0 * rest.1.max(1) * 100 > rest.0 * middle.1.max(1) * 115
}

/// 30 Dec: a hole nobody looks at isn't watched: Luigi warped off (29 Dec 10:14) and the mapper
/// still counted Delta as watched. Learns what the box normally looks like and says when that's
/// gone for a while, and when it's back.
#[derive(Default)]
struct SightWatch {
    usual: Vec<f64>,
    learned: u32,
    /// Seconds in a row that say otherwise than `blind`.
    turning: u32,
    /// Told that the hole can't be seen.
    blind: bool,
    looked: Option<u64>,
    begun: Option<u64>,
    /// A window was over it before the hole was learned: only a glow is the hole then.
    covered: bool,
    /// What it learned glows, as a hole does.
    glowing: bool,
    /// The last look showed something else than the hole.
    lost: bool,
}

impl SightWatch {
    /// A box that was drawn again (or a watch turned back on) is on the hole: it learns it anew
    /// and says it's back once it has.
    fn after(blind: bool) -> SightWatch {
        SightWatch { blind, ..SightWatch::default() }
    }

    /// "blind" or "sighted" when that changed. `grey`: None when the client drew nothing new.
    /// While you play that client you see it yourself: it's told when you've left it.
    fn push(&mut self, grey: Option<&[u8]>, playing: bool, now: u64) -> Option<&'static str> {
        let since = self.looked.map_or(1000, |at| now.saturating_sub(at));
        // EVE draws all the time: a client that stopped for a few seconds is minimized or stuck.
        if since < if grey.is_some() { 1000 } else { 3000 } {
            return None;
        }
        self.looked = Some(now);
        let begun = *self.begun.get_or_insert(now);
        let seconds = (since / 1000).clamp(1, 4) as u32;
        let grey = grey.filter(|grey| !even(grey));
        if self.learned < SIGHT_LEARN {
            let Some(grey) = grey else { return self.turn(false, seconds, playing) };
            if !glows(grey) && (self.covered || now < begun + SIGHT_ANYTHING) {
                self.learned = 0;
                return None;
            }
            if self.learned > 0 && alike(&self.usual, grey) < SAME_HOLE {
                self.learned = 0;
            }
            self.learned += 1;
            if self.learned == 1 {
                self.usual = grey.iter().map(|v| *v as f64).collect();
            }
            self.learn(grey, 1.0 / self.learned as f64);
            if self.learned < SIGHT_LEARN {
                self.turning = if self.blind { self.turning } else { 0 };
                return None;
            }
            self.glowing = glows(grey);
            self.turning = SIGHT_BACK;
            return self.turn(true, 0, playing);
        }
        let like = grey.map_or(0.0, |grey| alike(&self.usual, grey));
        self.lost = like < NO_HOLE;
        // It learned a window that was over it, and there's the hole.
        if like < NO_HOLE && !self.glowing && grey.is_some_and(glows) {
            self.learned = 0;
            return None;
        }
        if let Some(grey) = grey.filter(|_| like >= SAME_HOLE) {
            self.learn(grey, 0.01);
        }
        // In between is neither: it stays what it was.
        self.turn(if self.blind { like >= SAME_HOLE } else { like >= NO_HOLE }, seconds, playing)
    }

    /// 31 Dec: the watcher jumped away: said at once, also while you play that client (its windows
    /// come and go, so otherwise it waits until you've left it).
    fn leave(&mut self) -> bool {
        if self.blind || self.learned < SIGHT_LEARN {
            return false;
        }
        self.turning = 0;
        self.blind = true;
        self.lost = true;
        true
    }

    fn learn(&mut self, grey: &[u8], rate: f64) {
        for (usual, v) in self.usual.iter_mut().zip(grey) {
            *usual += (*v as f64 - *usual) * rate;
        }
    }

    fn turn(&mut self, sees: bool, seconds: u32, playing: bool) -> Option<&'static str> {
        if sees != self.blind {
            self.turning = 0;
            return None;
        }
        self.turning = self.turning.saturating_add(seconds);
        if self.turning < if sees { SIGHT_BACK } else { SIGHT_GONE } || (!sees && playing) {
            return None;
        }
        self.turning = 0;
        self.blind = !sees;
        self.covered = !sees && self.learned < SIGHT_LEARN;
        Some(if sees { "sighted" } else { "blind" })
    }
}

/// How many of a picture's dots have each brightness.
type Lights = [u16; 256];

fn lights_of(grey: &[u8]) -> Lights {
    let mut lights = [0u16; 256];
    for v in grey {
        lights[*v as usize] += 1;
    }
    lights
}

/// Half way from the picture's dark to its bright: where the hole's edge is.
fn edge_of(lights: &Lights) -> usize {
    let all: u32 = lights.iter().map(|n| *n as u32).sum();
    let at = |share: f64| {
        let mut left = (all as f64 * share) as i64;
        lights.iter().position(|n| {
            left -= *n as i64;
            left < 0
        })
    };
    (at(0.1).unwrap_or(0) + at(0.98).unwrap_or(0)) / 2
}

fn brighter_than(lights: &Lights, edge: usize) -> f64 {
    lights[(edge + 1).min(256)..].iter().map(|n| *n as f64).sum()
}

/// 29 Dec (Tsa: "Now you can see what a reduced hole looks like"): the hole gets smaller at once
/// when it reduces, a few seconds after the jump that did it. Its size settles again after each
/// jump and is held against what it was before. Zooming changes it too, so only jumps count.
#[derive(Default)]
struct SizeWatch {
    /// The last minute, a picture a second.
    seen: std::collections::VecDeque<(u64, Lights)>,
    /// Since a jump: when to look, where the hole's edge was (how bright), and how big it was.
    waiting: Option<(u64, usize, f64)>,
}

impl SizeWatch {
    fn jumped(&mut self, now: u64) {
        let Some((edge, before)) = self.waiting.map(|(_, edge, before)| (edge, before)).or_else(|| self.usual()) else { return };
        self.waiting = Some((now + SETTLED_MS, edge, before));
    }

    fn usual(&self) -> Option<(usize, f64)> {
        if self.seen.len() < 10 {
            return None;
        }
        let mut edges: Vec<usize> = self.seen.iter().map(|(_, lights)| edge_of(lights)).collect();
        edges.sort_unstable();
        let edge = edges[edges.len() / 2];
        let mut sizes: Vec<f64> = self.seen.iter().map(|(_, lights)| brighter_than(lights, edge)).collect();
        sizes.sort_unstable_by(f64::total_cmp);
        // Its small end: ripples and passing light only make it look bigger.
        Some((edge, sizes[sizes.len() / 4]))
    }

    /// True once when the hole has become smaller. Every look; it measures once a second.
    fn push(&mut self, grey: &[u8], covered: bool, now: u64) -> bool {
        if covered || self.seen.back().is_some_and(|(at, _)| now < at + 1000) {
            return false;
        }
        while self.seen.front().is_some_and(|(at, _)| at + 60_000 < now) {
            self.seen.pop_front();
        }
        self.seen.push_back((now, lights_of(grey)));
        let Some((due, edge, before)) = self.waiting.filter(|(due, ..)| now >= *due) else { return false };
        let mut last: Vec<f64> = self.seen.iter().filter(|(at, _)| at + 7000 >= now).map(|(_, lights)| brighter_than(lights, edge)).collect();
        // A window was over it: look a little longer.
        if last.len() < 4 && now < due + 60_000 {
            return false;
        }
        self.waiting = None;
        last.sort_unstable_by(f64::total_cmp);
        let size = last[last.len() / 2];
        // Nearly nothing left that bright: that's another picture (the camera turned), not a hole.
        let shrunk = size < before * SHRUNK && size > before * 0.2;
        if shrunk {
            // From here on this is its size.
            self.seen.clear();
        }
        shrunk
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

/// And as how much warmer a flare makes the hole.
fn warmer_for(strictness: f64, playing: bool) -> f64 {
    6.0 + strict(strictness) + if playing { 3.0 } else { 0.0 }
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

// ---- Your own jumps ---------------------------------------------------------------------------

/// One of your characters on this PC changed system (its Local chat log said so).
struct OwnJump {
    at: Instant,
    from: String,
    to: String,
    /// The watching clients that saw it: one jump is one flare.
    seen_by: Vec<String>,
}

static OWN_JUMPS: Mutex<Vec<OwnJump>> = Mutex::new(Vec::new());

/// From the chat logs (location.rs).
pub fn own_jump(from: &str, to: &str) {
    let mut jumps = OWN_JUMPS.lock().unwrap();
    jumps.retain(|jump| jump.at.elapsed() < OWN_JUMP);
    jumps.push(OwnJump { at: Instant::now(), from: from.into(), to: to.into(), seen_by: Vec::new() });
}

/// Watching characters that just changed system themselves.
static LEFT: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());

/// From the chat logs (location.rs): this character is in another system now.
pub fn left_system(character: &str) {
    let mut left = LEFT.lock().unwrap();
    left.retain(|(name, at)| name != character && at.elapsed() < OWN_JUMP);
    left.push((character.into(), Instant::now()));
}

fn just_left(left: &mut Vec<(String, Instant)>, client: &str) -> bool {
    let Some(i) = left.iter().position(|(name, _)| name.eq_ignore_ascii_case(client)) else { return false };
    left.swap_remove(i).1.elapsed() < OWN_JUMP
}

/// Whether the flare `client` just saw in `system` was one of your own jumping: each jump
/// explains one flare, so someone coming right behind you still counts.
fn was_own(jumps: &mut [OwnJump], client: &str, system: &str) -> bool {
    let theirs = |jump: &&mut OwnJump| jump.at.elapsed() < OWN_JUMP && (jump.from == system || jump.to == system) && !jump.seen_by.iter().any(|by| by == client);
    let Some(jump) = jumps.iter_mut().find(theirs) else { return false };
    jump.seen_by.push(client.into());
    true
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

// ---- Is EVE itself there ----------------------------------------------------------------------

/// 31 Dec: how light the client's lightest parts (its windows' text) are. "Connection Lost" dims
/// everything under it to a sixth, and during a jump EVE's windows are gone for some seconds:
/// 16 and 28, against 80 to 111 all day long.
const UI_DARK: u32 = 40;
/// A client whose picture was never this light has hardly any windows: nothing to go by.
const UI_LIGHT: u32 = 70;

#[derive(Default)]
struct Windows {
    lightest: u32,
    dark: bool,
}

impl Windows {
    fn push(&mut self, bgra: &[u8]) {
        let mut counts = [0u32; 256];
        for px in bgra.chunks_exact(4).step_by(5) {
            counts[((px[2] as u32 * 77 + px[1] as u32 * 150 + px[0] as u32 * 29) >> 8) as usize] += 1;
        }
        // The lightest fiftieth of the picture starts here.
        let (mut left, mut now) = (counts.iter().sum::<u32>() / 50, 0);
        for (value, count) in counts.iter().enumerate().rev() {
            now = value as u32;
            if *count > left {
                break;
            }
            left -= count;
        }
        self.lightest = self.lightest.max(now);
        self.dark = now < UI_DARK && self.lightest >= UI_LIGHT;
    }
}

// ---- One trigger's memory ---------------------------------------------------------------------

struct Eye {
    trigger: Trigger,
    jump: JumpWatch,
    size: SizeWatch,
    sight: SightWatch,
    rows: RowWatch,
    last_rows: Option<i32>,
    /// How many rows there were before the last change.
    rows_before: i32,
    quiet_until: u64,
}

impl Eye {
    fn new(trigger: Trigger) -> Eye {
        let s = trigger.strictness;
        Eye { trigger, jump: JumpWatch::new(spreads_for(s, false)), size: SizeWatch::default(), sight: SightWatch::default(), rows: RowWatch::new(steady_for(s, false)), last_rows: None, rows_before: 0, quiet_until: 0 }
    }

    /// Look at the box's new picture (None: nothing in the window changed): kind and strength of a hit.
    /// `dark`: EVE's windows are gone or dimmed: a list then says nothing, and the hole isn't seen.
    fn look(&mut self, picture: Option<(usize, usize, &[u8])>, dark: bool, playing: bool, now: u64) -> Option<(&'static str, u32)> {
        if self.trigger.detect == Detect::Flash {
            let Some((w, h, bgra)) = picture else {
                return self.sight.push(None, playing, now).map(|kind| (kind, 100));
            };
            self.jump.spike.spreads = spreads_for(self.trigger.strictness, playing);
            self.jump.warmer = warmer_for(self.trigger.strictness, playing);
            let grey = shrink_grey(bgra, w, h, LOOK_W, LOOK_H);
            let sight = self.sight.push((!dark).then_some(&grey), playing, now);
            let shrunk = self.size.push(&grey, self.jump.behind.is_some(), now);
            let strength = self.jump.push(grey, tint_of(bgra, w, h), now);
            if strength > 0 {
                self.size.jumped(now);
                return Some(("activation", strength));
            }
            if let Some(kind) = sight {
                return Some((kind, 100));
            }
            return shrunk.then_some(("shrunk", 80));
        }
        if dark {
            return None;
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
        self.rows_before = count - change;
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
    let mut detail = detail.clone();
    // The chat logs are read here, in the Devils app, so it's here that a jump turns out to be yours.
    // Only that it was: never who (it may be an incognito character).
    if detail["kind"] == "activation" {
        let client = detail["client"].as_str().unwrap_or_default().to_string();
        let ours = crate::location::system_of(&client).is_some_and(|system| was_own(&mut OWN_JUMPS.lock().unwrap(), &client, &system));
        detail["ours"] = Value::Bool(ours);
        if ours {
            log::info!("watch: {client}: that jump was one of yours");
        }
    }
    let script = format!("window.dispatchEvent(new CustomEvent('devils-rage-app:{event}', {{ detail: {detail} }}));");
    crate::mainthread::run(move |app| {
        if let Some(view) = app.get_webview("cameras") {
            let _ = view.eval(script);
        }
    });
}

/// 30 Dec: something left a list. It didn't when the watcher itself did (the hole isn't in its box
/// any more), or when the list was only away for a moment (EVE draws its windows anew after a
/// jump): why not, or None when it really left.
fn did_not_leave(eyes: &[Eye], key: &str) -> Option<&'static str> {
    let list = eyes.iter().find(|e| e.trigger.key == key)?;
    // The overview is about where the watcher is; signatures and Local are the whole system's.
    if list.trigger.detect == Detect::Rows && eyes.iter().any(|e| e.trigger.detect == Detect::Flash && e.sight.glowing && e.sight.lost) {
        return Some("the watcher left the hole");
    }
    (list.last_rows.unwrap_or(0) >= list.rows_before).then_some("the list was back")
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
        let mut windows = Windows::default();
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
                    let blind: Vec<String> = kept.iter().filter(|e| e.sight.blind).map(|e| e.trigger.key.clone()).collect();
                    eyes = now.1.triggers.iter().map(|t| kept.iter().position(|e| e.trigger == *t).map_or_else(
                        || Eye { sight: SightWatch::after(blind.contains(&t.key)), ..Eye::new(t.clone()) },
                        |i| kept.swap_remove(i),
                    )).collect();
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
            if let Some((_, _, bgra)) = seen.as_ref().and_then(|s| s.small.as_ref()) {
                windows.push(bgra);
            }
            for (i, e) in eyes.iter_mut().enumerate() {
                let picture = seen.as_ref().and_then(|s| s.boxes.get(i)).map(|(w, h, bgra)| (*w, *h, bgra.as_slice()));
                if let Some((kind, strength)) = e.look(picture, windows.dark, playing, now) {
                    log::info!("watch: {name}: {kind} ({strength})");
                    let hit = serde_json::json!({ "client": name, "key": e.trigger.key, "kind": kind, "strength": strength, "playing": playing });
                    if handle_of(name) != Some(handle) && kind != "blind" {
                        log::info!("watch: {name}: logged out: that wasn't {kind}");
                    } else if is_gone(kind) {
                        gone.push((Instant::now(), hit));
                    } else {
                        tell("watch-hit", hit);
                    }
                }
            }
            if just_left(&mut LEFT.lock().unwrap(), name) {
                for e in eyes.iter_mut().filter(|e| e.trigger.detect == Detect::Flash) {
                    if e.sight.leave() {
                        log::info!("watch: {name}: jumped away");
                        tell("watch-hit", serde_json::json!({ "client": name, "key": e.trigger.key, "kind": "blind", "strength": 100, "playing": false }));
                    }
                }
            }
            if gone.first().is_some_and(|(at, _)| at.elapsed() >= GONE_WAIT) {
                let (_, hit) = gone.remove(0);
                let why = if handle_of(name) == Some(handle) { did_not_leave(&eyes, hit["key"].as_str().unwrap_or_default()) } else { Some("logged out") };
                match why {
                    None => tell("watch-hit", hit),
                    Some(why) => log::info!("watch: {name}: {why}: that wasn't something leaving"),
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

    fn light(grey: &[u8]) -> f64 {
        grey.iter().map(|v| *v as f64).sum::<f64>() / grey.len() as f64
    }

    /// Hits over a run of pictures, 8 a second, after a while of just the hole. What is lighter is
    /// warmer too, less than a flare on its own needs.
    fn jumps(pictures: impl IntoIterator<Item = Vec<u8>>) -> Vec<usize> {
        jumps_tinted(0.2, pictures)
    }

    fn jumps_tinted(warmth: f64, pictures: impl IntoIterator<Item = Vec<u8>>) -> Vec<usize> {
        let mut watch = JumpWatch::new(14.0);
        let breathing = (0..80).map(|i| hole(1.0 + (i as f64 / 5.0).sin() * 0.04));
        breathing.chain(pictures).enumerate().filter(|(i, p)| watch.push(p.clone(), [(light(p), light(p) * warmth); TINT_W * TINT_H], *i as u64 * 125) > 0).map(|(i, _)| i - 80).collect()
    }

    /// What the sight watch says over a run of pictures, one a second: the second and the word.
    fn sights(watch: &mut SightWatch, from: u64, pictures: impl IntoIterator<Item = Vec<u8>>) -> Vec<(u64, &'static str)> {
        pictures.into_iter().enumerate().filter_map(|(i, p)| watch.push(Some(&p), false, (from + i as u64) * 1000).map(|kind| (i as u64, kind))).collect()
    }

    /// The pilot's own ship on empty space, off to one side.
    fn ship() -> Vec<u8> {
        (0..LOOK_W * LOOK_H).map(|i| if (i / LOOK_W) % 9 < 2 && i % LOOK_W > 40 { 170 } else { 14 + ((i * 31) % 7) as u8 }).collect()
    }

    #[test]
    fn it_says_when_the_hole_cannot_be_seen_and_when_it_can_again() {
        let mut watch = SightWatch::default();
        let breathing = |n: u64| (0..n).map(|i| hole(1.0 + (i as f64 / 5.0).sin() * 0.3));
        // Whatever the hole does, brighter or darker, it's the hole.
        assert_eq!(sights(&mut watch, 0, breathing(300)), vec![]);
        // Something in front of it for a moment.
        assert_eq!(sights(&mut watch, 300, (0..8).map(|_| covered(1.0, 1.0)).chain(breathing(20))), vec![]);
        // Warped off, and back.
        assert_eq!(sights(&mut watch, 328, (0..60).map(|_| ship())), vec![(9, "blind")]);
        assert_eq!(sights(&mut watch, 388, breathing(20)), vec![(3, "sighted")]);
        // A window left over it.
        assert_eq!(sights(&mut watch, 408, (0..60).map(|_| vec![12; LOOK_W * LOOK_H])), vec![(9, "blind")]);
    }

    #[test]
    fn while_you_play_that_client_it_waits_until_you_leave_it() {
        let mut watch = SightWatch::default();
        sights(&mut watch, 0, (0..20).map(|_| hole(1.0)));
        assert!((20..60).all(|s| watch.push(Some(&ship()), true, s * 1000).is_none()));
        assert_eq!(watch.push(Some(&ship()), false, 60_000), Some("blind"));
    }

    #[test]
    fn a_client_that_draws_nothing_sees_nothing() {
        let mut watch = SightWatch::default();
        sights(&mut watch, 0, (0..20).map(|_| hole(1.0)));
        // A look eight times a second; a gap of two seconds is nothing.
        assert!((160..176).all(|i| watch.push(None, false, i * 125).is_none()));
        assert_eq!(watch.push(Some(&hole(1.0)), false, 22_000), None);
        let told: Vec<u64> = (177..400).filter(|i| watch.push(None, false, i * 125).is_some()).collect();
        assert_eq!(told.len(), 1);
        assert!((30..36).contains(&(told[0] / 8)), "{told:?}");
    }

    #[test]
    fn a_window_over_it_from_the_start_is_not_learned_as_the_hole() {
        let mut watch = SightWatch::default();
        assert_eq!(sights(&mut watch, 0, (0..60).map(|_| vec![12; LOOK_W * LOOK_H])), vec![(9, "blind")]);
        assert_eq!(sights(&mut watch, 60, (0..200).map(|_| ship())), vec![]);
        assert_eq!(sights(&mut watch, 260, (0..30).map(|_| hole(1.0))), vec![(9, "sighted")]);
        // Drawing the box again: it's on the hole.
        assert_eq!(sights(&mut watch, 290, (0..30).map(|_| ship())), vec![(9, "blind")]);
        let mut again = SightWatch::after(watch.blind);
        assert_eq!(sights(&mut again, 0, (0..30).map(|_| hole(0.6))), vec![(9, "sighted")]);
    }

    #[test]
    fn a_hole_that_flares_up_is_a_jump() {
        let flare = [1.9, 1.75, 1.6, 1.5, 1.4, 1.3, 1.2, 1.1, 1.05, 1.0];
        assert_eq!(jumps(flare.iter().copied().chain([1.0; 8]).map(hole)), vec![10]);
        // A flicker: gone again at once.
        assert_eq!(jumps([1.9, 1.9, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0].map(hole)), Vec::<usize>::new());
        // Logging out: brighter without EVE's windows, black, then the character screen.
        assert_eq!(jumps([1.9; 6].into_iter().chain([0.0; 8]).chain([2.0; 20]).map(hole)), Vec::<usize>::new());
    }

    #[test]
    fn a_hole_that_flickers_white_by_itself_is_not_a_jump() {
        // Darker for half a second and back, brighter than before.
        let flicker = [0.6, 0.6, 0.6, 0.6, 1.9, 1.75, 1.6, 1.5, 1.4, 1.3, 1.2, 1.1, 1.05, 1.0, 1.0, 1.0, 1.0, 1.0];
        assert_eq!(jumps_tinted(0.02, flicker.map(hole)), Vec::<usize>::new());
    }

    #[test]
    fn something_bright_coming_by_as_the_camera_turns_is_not_a_jump() {
        // The sun, and then other sky than there was.
        let turned = (0..30).map(|_| ship().iter().map(|v| v.saturating_add(30)).collect::<Vec<u8>>());
        assert_eq!(jumps([1.4, 1.9, 1.9, 1.7].map(hole).into_iter().chain(turned)), Vec::<usize>::new());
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
        let run = (0..40).map(|_| covered(1.0, 1.0)).chain((0..30).map(|_| hole(1.0))).chain([1.9, 1.75, 1.6, 1.5, 1.3, 1.1, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0].map(hole));
        assert_eq!(jumps(run), vec![80]);
    }

    /// Hits for a run of tints (red, warm) on a picture that hardly changes, 8 a second.
    fn flares(tints: impl IntoIterator<Item = (f64, f64)>) -> Vec<usize> {
        let mut watch = JumpWatch::new(14.0);
        let usual = (0..40).map(|i| (80.0 + (i % 5) as f64 * 3.0, 12.0 + (i % 5) as f64));
        usual.chain(tints).enumerate().filter(|(i, (red, warm))| watch.push(hole(0.96 + red / 2000.0), [(*red, *warm); TINT_W * TINT_H], *i as u64 * 125) > 0).map(|(i, _)| i - 40).collect()
    }

    #[test]
    fn an_orange_flare_is_a_jump_and_the_next_one_two_seconds_later_too() {
        // Up over half a second, then fading for two.
        let flare = || [6.0, 14.0, 22.0, 28.0].into_iter().chain((0..12).map(|i| 28.0 - i as f64 * 2.0)).map(|warm| (85.0 + warm * 1.8, 13.0 + warm));
        assert_eq!(flares(flare()), vec![12]);
        assert_eq!(flares(flare().chain(flare())), vec![12, 28]);
        // A window closing: brighter by far more red than orange.
        assert_eq!(flares((0..30).map(|_| (180.0, 26.0))), Vec::<usize>::new());
        // Ripples: warmer, but slowly.
        assert_eq!(flares((0..60).map(|i| (80.0 + i as f64, 12.0 + i as f64 * 0.8))), Vec::<usize>::new());
    }

    /// A hole `size` big (1.0: as it was).
    fn sized(size: f64) -> Vec<u8> {
        (0..LOOK_W * LOOK_H)
            .map(|i| {
                let (x, y) = ((i % LOOK_W) as f64 - 32.0, ((i / LOOK_W) as f64 - 18.0) * 1.7);
                (200.0 - (x * x + y * y).sqrt() * 8.0 / size).max(12.0) as u8
            })
            .collect()
    }

    /// When it said the hole got smaller: jumps at these seconds, its size by second.
    fn shrinks(jumps: &[u64], size: impl Fn(u64) -> f64, covered: impl Fn(u64) -> bool) -> Vec<u64> {
        let mut watch = SizeWatch::default();
        let mut said = Vec::new();
        for look in 0..8 * 120u64 {
            let (now, second) = (look * 125, look / 8);
            if watch.push(&sized(size(second)), covered(second), now) {
                said.push(second);
            }
            if look % 8 == 0 && jumps.contains(&second) {
                watch.jumped(now);
            }
        }
        said
    }

    #[test]
    fn a_hole_that_is_smaller_after_a_jump_reduced() {
        let never = |_| false;
        assert_eq!(shrinks(&[40, 44], |s| if s < 48 { 1.0 } else { 0.79 }, never), vec![59]);
        // Only jumps do that; zooming out doesn't.
        assert_eq!(shrinks(&[], |s| if s < 48 { 1.0 } else { 0.79 }, never), Vec::<u64>::new());
        // The same size after it, or bigger for a while from the ripples.
        assert_eq!(shrinks(&[40], |s| if (30..50).contains(&s) { 1.2 } else { 1.0 }, never), Vec::<u64>::new());
        // Once: the next jump finds it as it was left.
        assert_eq!(shrinks(&[40, 90], |s| if s < 48 { 1.0 } else { 0.79 }, never), vec![55]);
        // Not while a window is over it.
        assert_eq!(shrinks(&[40], |s| if s < 48 { 1.0 } else { 0.79 }, |s| s > 42 && s < 60), vec![63]);
    }

    #[test]
    fn your_own_jump_explains_one_flare_for_each_client_that_sees_it() {
        let own = |from: &str, to: &str| OwnJump { at: Instant::now(), from: from.into(), to: to.into(), seen_by: Vec::new() };
        let mut jumps = vec![own("J145735", "J101652"), own("Jita", "Perimeter")];
        assert!(was_own(&mut jumps, "Luigi", "J145735"));
        // Someone right behind.
        assert!(!was_own(&mut jumps, "Luigi", "J145735"));
        // The one watching on the other side sees the same jump.
        assert!(was_own(&mut jumps, "Marsella", "J101652"));
        assert!(!was_own(&mut jumps, "Luigi", "J211353"));
    }

    #[test]
    fn what_leaves_waits_to_see_whether_the_client_did() {
        assert!(["vanished", "scan_gone", "local_out"].into_iter().all(is_gone));
        assert!(!["appeared", "activation", "scan_new", "local_in"].into_iter().any(is_gone));
    }

    /// A client's picture: dark, with `text` as light as this over a twentieth of it.
    fn client(text: u8) -> Vec<u8> {
        (0..4000).flat_map(|i| if i % 20 == 0 { [text; 4] } else { [10; 4] }).collect()
    }

    #[test]
    fn a_client_that_lost_its_connection_has_no_list_and_sees_no_hole() {
        let mut windows = Windows::default();
        windows.push(&client(16));
        assert!(!windows.dark, "never was light");
        windows.push(&client(100));
        assert!(!windows.dark);
        windows.push(&client(16));
        assert!(windows.dark);
        windows.push(&client(80));
        assert!(!windows.dark);

        let trigger = |key: &str, detect| Trigger { key: key.into(), detect, rect: Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, strictness: 10.0 };
        let list = |rows: usize| (0..64 * 64).flat_map(|i| if (i / 64) % 16 < 6 && i / 64 / 16 < rows && i % 2 == 0 { [220u8; 4] } else { [20; 4] }).collect::<Vec<u8>>();
        let empties = |dark: bool| {
            let mut eye = Eye::new(trigger("list", Detect::Rows));
            let looks = (0..400u64).filter_map(|i| eye.look(Some((64, 64, &list(if i < 100 { 2 } else { 0 }))), dark && i >= 100, false, i * 125));
            looks.map(|(kind, _)| kind).collect::<Vec<_>>()
        };
        assert_eq!(empties(false), vec!["vanished"]);
        assert_eq!(empties(true), Vec::<&str>::new());
    }

    #[test]
    fn a_watcher_that_jumps_away_says_so_at_once_and_only_once() {
        let mut sight = SightWatch::default();
        assert!(!sight.leave(), "nothing learned yet");
        sights(&mut sight, 0, (0..20).map(|_| hole(1.0)));
        assert!(sight.leave());
        assert!(!sight.leave());
        let mut left = vec![("LuigiSquirrel".to_string(), Instant::now())];
        assert!(!just_left(&mut left, "Marsella Scepter"));
        assert!(just_left(&mut left, "LuigiSquirrel"));
        assert!(!just_left(&mut left, "LuigiSquirrel"));
    }

    #[test]
    fn nothing_left_when_the_watcher_did_or_the_list_came_back() {
        let trigger = |key: &str, detect| Trigger { key: key.into(), detect, rect: Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, strictness: 10.0 };
        let mut eyes = vec![Eye::new(trigger("hole", Detect::Flash)), Eye::new(trigger("list", Detect::Rows))];
        sights(&mut eyes[0].sight, 0, (0..20).map(|_| hole(1.0)));
        (eyes[1].rows_before, eyes[1].last_rows) = (2, Some(1));
        assert_eq!(did_not_leave(&eyes, "list"), None);
        eyes[1].last_rows = Some(2);
        assert_eq!(did_not_leave(&eyes, "list"), Some("the list was back"));
        eyes[1].last_rows = Some(1);
        sights(&mut eyes[0].sight, 20, [ship()]);
        assert_eq!(did_not_leave(&eyes, "list"), Some("the watcher left the hole"));
        // Signatures are the whole system's.
        eyes[1].trigger.detect = Detect::Scan;
        assert_eq!(did_not_leave(&eyes, "list"), None);
        eyes[1].trigger.detect = Detect::Rows;
        // A list on its own, without a hole beside it.
        assert_eq!(did_not_leave(&eyes[1..], "list"), None);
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
            assert_eq!(eye.look(Some((one.0, one.1, &one.2)), false, false, i * 125), None);
        }
        let three = tall(3);
        let mut hits = vec![eye.look(Some((three.0, three.1, &three.2)), false, false, 3000)];
        for i in 0..20 {
            hits.push(eye.look(None, false, false, 3125 + i * 125));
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
