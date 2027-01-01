//! 31 Dec (watch-sessions-plan: "highlights: clips stitched into one video"): cuts pieces out of our
//! own MP4 recordings and joins them into one file, without decoding anything: the pictures and the
//! sound are copied as they are. So it takes a moment, loses nothing, and doesn't need Windows to
//! be able to play H.265 (that's an extra from the Store).
//!
//! It reads what mfrec.rs writes: one `moov` with a video and maybe a sound track, and a whole
//! picture (a place a cut can start) every second.

use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Seconds from 1904 (an MP4's clock) to 1970.
const FROM_1904: u64 = 2_082_844_800;
/// A recording's index is a few hundred KB; more than this isn't one of ours.
const MAX_INDEX: u64 = 64 << 20;

#[derive(Clone, Debug, PartialEq)]
struct Sample {
    at: u64,
    size: u32,
    /// In the track's own clock.
    time: u64,
    long: u32,
    /// A whole picture: a cut can start here.
    whole: bool,
}

#[derive(Clone, Debug)]
struct Track {
    video: bool,
    clock: u32,
    /// Copied into the new file as they are: how to decode it, and its headers.
    tkhd: Vec<u8>,
    hdlr: Vec<u8>,
    header: Vec<u8>,
    dinf: Vec<u8>,
    stsd: Vec<u8>,
    samples: Vec<Sample>,
}

impl Track {
    fn same_kind(&self, other: &Track) -> bool {
        self.stsd == other.stsd && self.clock == other.clock
    }
}

/// One recording, by its index.
#[derive(Clone, Debug)]
pub struct Piece {
    path: PathBuf,
    /// When it started (seconds since 1970).
    pub started: u64,
    pub seconds: f64,
    ftyp: Vec<u8>,
    video: Track,
    sound: Option<Track>,
}

fn broken(what: &str) -> String {
    format!("this recording can't be read ({what})")
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|v| u32::from_be_bytes([v[0], v[1], v[2], v[3]]))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some((u32_at(b, at)? as u64) << 32 | u32_at(b, at + 4)? as u64)
}

/// The boxes directly inside `b`: name and contents.
fn boxes(b: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut found = Vec::new();
    let mut at = 0;
    while let (Some(size), Some(name)) = (u32_at(b, at), b.get(at + 4..at + 8)) {
        let (head, size) = match size {
            0 => (8, b.len() - at),
            1 => (16, u64_at(b, at + 8).unwrap_or(0) as usize),
            n => (8, n as usize),
        };
        let Some(inside) = at.checked_add(size).and_then(|end| b.get(at + head..end)) else { break };
        found.push(([name[0], name[1], name[2], name[3]], inside));
        at += size;
    }
    found
}

fn inside<'a>(b: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(b).into_iter().find(|(n, _)| n == name).map(|(_, inside)| inside)
}

/// A table's rows of `width` 32-bit numbers, after its version and count.
fn rows(b: &[u8], width: usize) -> Option<Vec<Vec<u32>>> {
    let count = u32_at(b, 4)? as usize;
    if b.len() < 8 + count.checked_mul(width * 4)? {
        return None;
    }
    (0..count).map(|i| (0..width).map(|j| u32_at(b, 8 + (i * width + j) * 4)).collect()).collect()
}

fn samples_of(stbl: &[u8]) -> Option<Vec<Sample>> {
    let stsz = inside(stbl, b"stsz")?;
    let (same, count) = (u32_at(stsz, 4)?, u32_at(stsz, 8)? as usize);
    let sizes: Vec<u32> = if same > 0 { vec![same; count.min(50_000_000)] } else { (0..count).map(|i| u32_at(stsz, 12 + i * 4)).collect::<Option<_>>()? };
    let chunks: Vec<u64> = match inside(stbl, b"stco") {
        Some(stco) => rows(stco, 1)?.into_iter().map(|r| r[0] as u64).collect(),
        None => rows(inside(stbl, b"co64")?, 2)?.into_iter().map(|r| (r[0] as u64) << 32 | r[1] as u64).collect(),
    };
    let per_chunk = rows(inside(stbl, b"stsc")?, 3)?;
    let whole: Option<std::collections::HashSet<u32>> = match inside(stbl, b"stss") {
        Some(stss) => Some(rows(stss, 1)?.into_iter().map(|r| r[0]).collect()),
        None => None,
    };
    let mut long = rows(inside(stbl, b"stts")?, 2)?.into_iter().flat_map(|r| std::iter::repeat_n(r[1], r[0] as usize));
    let mut samples = Vec::with_capacity(count);
    let (mut time, mut rule) = (0u64, 0usize);
    for (i, chunk) in chunks.iter().enumerate() {
        while per_chunk.get(rule + 1).is_some_and(|next| next[0] as usize <= i + 1) {
            rule += 1;
        }
        let mut at = *chunk;
        for _ in 0..per_chunk.get(rule)?[1] {
            let n = samples.len();
            let Some(size) = sizes.get(n).copied() else { break };
            let lasts = long.next()?;
            samples.push(Sample { at, size, time, long: lasts, whole: whole.as_ref().is_none_or(|w| w.contains(&(n as u32 + 1))) });
            at += size as u64;
            time += lasts as u64;
        }
    }
    (samples.len() == count).then_some(samples)
}

fn track_of(trak: &[u8]) -> Option<Track> {
    let mdia = inside(trak, b"mdia")?;
    let hdlr = inside(mdia, b"hdlr")?;
    let video = match hdlr.get(8..12)? {
        b"vide" => true,
        b"soun" => false,
        _ => return None,
    };
    let mdhd = inside(mdia, b"mdhd")?;
    let clock = if mdhd.first() == Some(&1) { u32_at(mdhd, 20)? } else { u32_at(mdhd, 12)? };
    let minf = inside(mdia, b"minf")?;
    let stbl = inside(minf, b"stbl")?;
    (clock > 0).then_some(())?;
    Some(Track {
        video,
        clock,
        tkhd: inside(trak, b"tkhd")?.to_vec(),
        hdlr: hdlr.to_vec(),
        header: inside(minf, if video { b"vmhd" } else { b"smhd" })?.to_vec(),
        dinf: inside(minf, b"dinf")?.to_vec(),
        stsd: inside(stbl, b"stsd")?.to_vec(),
        samples: samples_of(stbl)?,
    })
}

impl Piece {
    /// Reads a recording's index. One that's still being written has none yet.
    pub fn read(path: &Path) -> Result<Piece, String> {
        let mut file = File::open(path).map_err(|e| e.to_string())?;
        let len = file.metadata().map_err(|e| e.to_string())?.len();
        let (mut at, mut ftyp, mut moov) = (0u64, None, None);
        while at + 8 <= len {
            let mut head = [0u8; 16];
            file.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
            let got = (len - at).min(16) as usize;
            file.read_exact(&mut head[..got]).map_err(|e| e.to_string())?;
            let (skip, size) = match u32_at(&head, 0).unwrap_or(0) {
                0 => (8, len - at),
                1 => (16, u64_at(&head, 8).unwrap_or(0)),
                n => (8, n as u64),
            };
            if size < skip || at + size > len {
                break;
            }
            let name = [head[4], head[5], head[6], head[7]];
            if &name == b"ftyp" || &name == b"moov" {
                if size > MAX_INDEX {
                    return Err(broken("its index is too big"));
                }
                let mut inside = vec![0u8; (size - skip) as usize];
                file.seek(SeekFrom::Start(at + skip)).map_err(|e| e.to_string())?;
                file.read_exact(&mut inside).map_err(|e| e.to_string())?;
                if &name == b"ftyp" { ftyp = Some(inside) } else { moov = Some(inside) }
            }
            at += size;
        }
        let moov = moov.ok_or_else(|| broken("it isn't finished"))?;
        let mvhd = inside(&moov, b"mvhd").ok_or_else(|| broken("no header"))?;
        let made = if mvhd.first() == Some(&1) { u64_at(mvhd, 4) } else { u32_at(mvhd, 4).map(u64::from) };
        let mut tracks: Vec<Track> = boxes(&moov).iter().filter(|(n, _)| n == b"trak").filter_map(|(_, t)| track_of(t)).collect();
        let sound = tracks.iter().position(|t| !t.video).map(|i| tracks.remove(i));
        let video = tracks.into_iter().find(|t| t.video && !t.samples.is_empty()).ok_or_else(|| broken("no pictures"))?;
        // Every sample has to be in the file, whatever its index says.
        if video.samples.iter().chain(sound.iter().flat_map(|s| &s.samples)).any(|s| s.at + s.size as u64 > len) {
            return Err(broken("part of it is missing"));
        }
        let seconds = video.samples.last().map_or(0.0, |s| (s.time + s.long as u64) as f64 / video.clock as f64);
        Ok(Piece {
            path: path.to_path_buf(),
            started: made.unwrap_or(0).saturating_sub(FROM_1904),
            seconds,
            ftyp: ftyp.unwrap_or_else(|| b"mp42\0\0\0\0mp41isom".to_vec()),
            video,
            sound,
        })
    }

    /// Whether the two can be in one file: same size, same encoder, sound alike.
    pub fn fits(&self, other: &Piece) -> bool {
        self.video.same_kind(&other.video)
            && match (&self.sound, &other.sound) {
                (Some(a), Some(b)) => a.same_kind(b),
                (None, None) => true,
                _ => false,
            }
    }

    /// The pictures from the whole one at or before `from` up to `to` (seconds into the piece).
    fn pictures(&self, from: f64, to: f64) -> &[Sample] {
        let clock = self.video.clock as f64;
        let all = &self.video.samples;
        if from >= self.seconds {
            return &[];
        }
        let first = all.iter().rposition(|s| s.whole && s.time as f64 / clock <= from.max(0.0)).unwrap_or(0);
        let end = all.iter().position(|s| s.time as f64 / clock >= to).unwrap_or(all.len());
        &all[first..end.max(first)]
    }
}

/// A part of one recording, in seconds into it.
pub struct Cut<'a> {
    pub piece: &'a Piece,
    pub from: f64,
    pub to: f64,
}

fn make_box(name: &[u8; 4], inside: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(inside.len() + 8);
    out.extend((inside.len() as u32 + 8).to_be_bytes());
    out.extend(name);
    out.extend(inside);
    out
}

fn table(name: &[u8; 4], count: usize, numbers: impl IntoIterator<Item = u32>) -> Vec<u8> {
    let mut inside = vec![0u8; 4];
    inside.extend((count as u32).to_be_bytes());
    for n in numbers {
        inside.extend(n.to_be_bytes());
    }
    make_box(name, &inside)
}

fn put_u32(b: &mut [u8], at: usize, n: u32) {
    if let Some(space) = b.get_mut(at..at + 4) {
        space.copy_from_slice(&n.to_be_bytes());
    }
}

/// A track's part of the new index. `samples`: where each landed in the new file.
fn write_track(track: &Track, id: u32, samples: &[Sample], movie_clock: u32) -> Vec<u8> {
    let long: u64 = samples.iter().map(|s| s.long as u64).sum();
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for s in samples {
        match runs.last_mut() {
            Some((n, of)) if *of == s.long => *n += 1,
            _ => runs.push((1, s.long)),
        }
    }
    let mut stbl = make_box(b"stsd", &track.stsd);
    stbl.extend(table(b"stts", runs.len(), runs.iter().flat_map(|(n, of)| [*n, *of])));
    if track.video {
        let whole: Vec<u32> = samples.iter().enumerate().filter(|(_, s)| s.whole).map(|(i, _)| i as u32 + 1).collect();
        stbl.extend(table(b"stss", whole.len(), whole.iter().copied()));
    }
    // One sample a chunk: simple, and these files are small.
    stbl.extend(table(b"stsc", 1, [1, 1, 1]));
    let mut stsz = vec![0u8; 8];
    stsz.extend((samples.len() as u32).to_be_bytes());
    samples.iter().for_each(|s| stsz.extend(s.size.to_be_bytes()));
    stbl.extend(make_box(b"stsz", &stsz));
    stbl.extend(table(b"co64", samples.len(), samples.iter().flat_map(|s| [(s.at >> 32) as u32, s.at as u32])));

    let mut minf = make_box(if track.video { b"vmhd" } else { b"smhd" }, &track.header);
    minf.extend(make_box(b"dinf", &track.dinf));
    minf.extend(make_box(b"stbl", &stbl));
    // Version 1: a length over 32 bits fits (sound counts 48,000 a second).
    let mut mdhd = vec![1u8, 0, 0, 0];
    mdhd.extend([0u8; 16]);
    mdhd.extend(track.clock.to_be_bytes());
    mdhd.extend(long.to_be_bytes());
    mdhd.extend([0x55, 0xc4, 0, 0]);
    let mut mdia = make_box(b"mdhd", &mdhd);
    mdia.extend(make_box(b"hdlr", &track.hdlr));
    mdia.extend(make_box(b"minf", &minf));

    let mut tkhd = track.tkhd.clone();
    let in_movie = (long as u128 * movie_clock as u128 / track.clock as u128) as u64;
    if tkhd.first() == Some(&1) {
        put_u32(&mut tkhd, 20, id);
        put_u32(&mut tkhd, 28, (in_movie >> 32) as u32);
        put_u32(&mut tkhd, 32, in_movie as u32);
    } else {
        put_u32(&mut tkhd, 12, id);
        put_u32(&mut tkhd, 20, in_movie as u32);
    }
    let mut trak = make_box(b"tkhd", &tkhd);
    trak.extend(make_box(b"mdia", &mdia));
    make_box(b"trak", &trak)
}

/// Joins the cuts into a new file at `out` (they must all `fit` the first). Says where each cut
/// starts in it, and how long the whole thing is, in seconds.
pub fn join(cuts: &[Cut], out: &Path, made: u64) -> Result<(Vec<f64>, f64), String> {
    let first = cuts.first().ok_or("nothing to cut")?.piece;
    if cuts.iter().any(|cut| !cut.piece.fits(first)) {
        return Err("these recordings are of different sizes".into());
    }
    // Whole before it has its name: nobody opens half a file.
    let making = out.with_extension("making");
    let made_it = write(cuts, first, &making, made).and_then(|done| std::fs::rename(&making, out).map(|()| done).map_err(|e| e.to_string()));
    if made_it.is_err() {
        let _ = std::fs::remove_file(&making);
    }
    made_it
}

fn write(cuts: &[Cut], first: &Piece, out: &Path, made: u64) -> Result<(Vec<f64>, f64), String> {
    let failed = |e: std::io::Error| e.to_string();
    let mut file = BufWriter::with_capacity(1 << 20, File::create(out).map_err(failed)?);
    let ftyp = make_box(b"ftyp", &first.ftyp);
    file.write_all(&ftyp).map_err(failed)?;
    let media = ftyp.len() as u64;
    // Its size (64 bits) is filled in at the end.
    file.write_all(&[0, 0, 0, 1, b'm', b'd', b'a', b't', 0, 0, 0, 0, 0, 0, 0, 0]).map_err(failed)?;
    let mut at = media + 16;
    let (mut pictures, mut sounds): (Vec<Sample>, Vec<Sample>) = (Vec::new(), Vec::new());
    let (mut seen, mut heard) = (0u64, 0u64);
    let mut starts = Vec::new();
    for cut in cuts {
        let chosen = cut.piece.pictures(cut.from, cut.to);
        starts.push(seen as f64 / first.video.clock as f64);
        let Some(from) = chosen.first().map(|s| s.time as f64 / first.video.clock as f64) else { continue };
        let mut source = File::open(&cut.piece.path).map_err(failed)?;
        let mut copy = |sample: &Sample, at: &mut u64| -> Result<Sample, String> {
            let mut bytes = vec![0u8; sample.size as usize];
            source.seek(SeekFrom::Start(sample.at)).map_err(failed)?;
            source.read_exact(&mut bytes).map_err(failed)?;
            file.write_all(&bytes).map_err(failed)?;
            let landed = Sample { at: *at, ..sample.clone() };
            *at += sample.size as u64;
            Ok(landed)
        };
        for sample in chosen {
            pictures.push(copy(sample, &mut at)?);
            seen += sample.long as u64;
        }
        // Sound up to where the pictures are, so it never drifts however many cuts there are.
        let (Some(track), Some(_)) = (&cut.piece.sound, &first.sound) else { continue };
        let until = (seen as u128 * track.clock as u128 / first.video.clock as u128) as u64;
        for sample in track.samples.iter().skip_while(|s| (s.time as f64) < from * track.clock as f64) {
            if heard >= until {
                break;
            }
            sounds.push(copy(sample, &mut at)?);
            heard += sample.long as u64;
        }
    }
    if pictures.is_empty() {
        return Err("nothing was recorded at that moment".into());
    }
    let clock = first.video.clock;
    let mut mvhd = vec![0u8; 100];
    let stamp = (made + FROM_1904) as u32;
    put_u32(&mut mvhd, 4, stamp);
    put_u32(&mut mvhd, 8, stamp);
    put_u32(&mut mvhd, 12, clock);
    put_u32(&mut mvhd, 16, seen as u32);
    put_u32(&mut mvhd, 20, 0x0001_0000);
    mvhd[24] = 1;
    for (place, n) in [(36, 0x0001_0000), (52, 0x0001_0000), (68, 0x4000_0000), (96, 3)] {
        put_u32(&mut mvhd, place, n);
    }
    let mut moov = make_box(b"mvhd", &mvhd);
    moov.extend(write_track(&first.video, 1, &pictures, clock));
    if let Some(sound) = first.sound.as_ref().filter(|_| !sounds.is_empty()) {
        moov.extend(write_track(sound, 2, &sounds, clock));
    }
    file.write_all(&make_box(b"moov", &moov)).map_err(failed)?;
    file.seek(SeekFrom::Start(media + 8)).map_err(failed)?;
    file.write_all(&(at - media).to_be_bytes()).map_err(failed)?;
    file.into_inner().map_err(|e| e.to_string())?.sync_all().map_err(failed)?;
    Ok((starts, seen as f64 / clock as f64))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recording like ours: 2 pictures a second, a whole one each second, sound in frames of 1024.
    fn a_recording(path: &Path, started: u64, seconds: u32, look: u8) {
        let sample = |at: u64, size: u32, time: u64, long: u32, whole: bool| Sample { at, size, time, long, whole };
        let ftyp = make_box(b"ftyp", b"mp42\0\0\0\0mp41isom");
        let (mut media, mut pictures, mut sounds) = (Vec::new(), Vec::new(), Vec::new());
        let start = ftyp.len() as u64 + 8;
        for i in 0..seconds * 2 {
            pictures.push(sample(start + media.len() as u64, 10 + i % 3, i as u64 * 1000, 1000, i % 2 == 0));
            media.extend(vec![i as u8; 10 + i as usize % 3]);
        }
        for i in 0..(seconds * 48_000).div_ceil(1024) {
            sounds.push(sample(start + media.len() as u64, 5, i as u64 * 1024, 1024, true));
            media.extend([200, i as u8, 0, 0, 0]);
        }
        let track = |video: bool, clock: u32, samples: Vec<Sample>| Track {
            video,
            clock,
            tkhd: vec![0u8; 84],
            hdlr: [&[0u8; 8][..], if video { b"vide" } else { b"soun" }, &[0u8; 13][..]].concat(),
            header: vec![0u8; 12],
            dinf: vec![1, 2, 3],
            stsd: vec![look; 30],
            samples,
        };
        let mut mvhd = vec![0u8; 100];
        put_u32(&mut mvhd, 4, (started + FROM_1904) as u32);
        let mut moov = make_box(b"mvhd", &mvhd);
        moov.extend(write_track(&track(true, 2000, vec![]), 1, &pictures, 2000));
        moov.extend(write_track(&track(false, 48_000, vec![]), 2, &sounds, 2000));
        std::fs::write(path, [ftyp, make_box(b"mdat", &media), make_box(b"moov", &moov)].concat()).unwrap();
    }

    fn a_folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dr-mp4cut-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reads_when_it_started_and_how_long_it_is() {
        let dir = a_folder("read");
        a_recording(&dir.join("a.mp4"), 1_798_767_478, 30, 1);
        let piece = Piece::read(&dir.join("a.mp4")).unwrap();
        assert_eq!((piece.started, piece.seconds), (1_798_767_478, 30.0));
        assert_eq!(piece.video.samples.len(), 60);
        // Cut off while it was being written, or no recording at all.
        let whole = std::fs::read(dir.join("a.mp4")).unwrap();
        std::fs::write(dir.join("b.mp4"), &whole[..whole.len() - 40]).unwrap();
        assert!(Piece::read(&dir.join("b.mp4")).is_err());
        std::fs::write(dir.join("c.mp4"), b"hello").unwrap();
        assert!(Piece::read(&dir.join("c.mp4")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn joins_cuts_and_keeps_sound_and_picture_together() {
        let dir = a_folder("join");
        a_recording(&dir.join("a.mp4"), 1000, 60, 1);
        a_recording(&dir.join("b.mp4"), 1060, 60, 1);
        let (a, b) = (Piece::read(&dir.join("a.mp4")).unwrap(), Piece::read(&dir.join("b.mp4")).unwrap());
        // 10.5 isn't a whole picture: it starts at 10.
        let cuts = [Cut { piece: &a, from: 10.5, to: 20.0 }, Cut { piece: &a, from: 55.0, to: 99.0 }, Cut { piece: &b, from: -3.0, to: 4.0 }];
        let (starts, seconds) = join(&cuts, &dir.join("out.mp4"), 2000).unwrap();
        assert_eq!((starts, seconds), (vec![0.0, 10.0, 15.0], 19.0));
        let out = Piece::read(&dir.join("out.mp4")).unwrap();
        assert_eq!((out.started, out.seconds), (2000, 19.0));
        assert!(out.video.samples[0].whole && !out.video.samples[1].whole);
        let bytes = std::fs::read(dir.join("out.mp4")).unwrap();
        let first = |s: &Sample| bytes[s.at as usize];
        assert_eq!([0, 20, 30].map(|i| first(&out.video.samples[i])), [20, 110, 0]);
        let sound = out.sound.unwrap();
        assert!(sound.samples.iter().all(|s| first(s) == 200));
        // Within a frame of sound of the pictures.
        let heard = sound.samples.iter().map(|s| s.long as f64).sum::<f64>() / 48_000.0;
        assert!((heard - 19.0).abs() < 0.03, "{heard}");
        assert!(!dir.join("out.making").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn another_size_is_another_file() {
        let dir = a_folder("size");
        a_recording(&dir.join("a.mp4"), 1000, 10, 1);
        a_recording(&dir.join("b.mp4"), 1010, 10, 2);
        let (a, b) = (Piece::read(&dir.join("a.mp4")).unwrap(), Piece::read(&dir.join("b.mp4")).unwrap());
        assert!(!a.fits(&b));
        assert!(join(&[Cut { piece: &a, from: 0.0, to: 5.0 }, Cut { piece: &b, from: 0.0, to: 5.0 }], &dir.join("out.mp4"), 0).is_err());
        assert!(join(&[Cut { piece: &a, from: 40.0, to: 50.0 }], &dir.join("out.mp4"), 0).is_err());
        assert!(!dir.join("out.mp4").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
