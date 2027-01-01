//! 31 Dec (watch-sessions-plan, todo-24-dec: "watch session highlights: clips stitched into one
//! video"): a watch session (sessions.rs) is hours of video with a log beside it. This goes through
//! the log and cuts what happened out of the recordings: one moment to look at right away, or all
//! of them joined into one short video, with a subtitle file that says what and when.
//!
//! The cutting copies the recording as it is (mp4cut.rs), so it takes a second or two. Nothing
//! leaves the PC. Videos go to `Videos\Highlights`, outside the session's own folder: that one is
//! removed after 4 days.

use crate::mp4cut::{self, Cut, Piece};
use std::path::{Path, PathBuf};
use tauri::AppHandle;

/// What's shown around a moment. The watch says an activation about two seconds after it began.
const BEFORE: f64 = 8.0;
const AFTER: f64 = 10.0;
/// How long a subtitle stays.
const SAID: f64 = 6.0;
/// One after the other (18 seconds each): this many is 90 minutes. Nobody watches more.
const MAX_MOMENTS: usize = 300;

#[derive(Clone, Debug, PartialEq)]
pub struct Moment {
    /// Seconds since 1970.
    pub t: u64,
    /// What the page ticks on or off together.
    pub group: &'static str,
    pub text: String,
}

/// What happened in a session, from its log.
pub fn moments_in(log: &str) -> Vec<Moment> {
    log.lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|e| {
            // Logged as a number of seconds.
            let t = e["t"].as_u64()?;
            let summary = e["summary"].as_str().unwrap_or_default();
            let (group, text) = match e["kind"].as_str()? {
                "camera" => {
                    let kind = summary.strip_prefix("camera: ").unwrap_or(summary);
                    let (group, text) = match kind {
                        "activation" => ("hole", "Somebody jumped"),
                        "shrunk" => ("hole", "The hole got smaller"),
                        "blind" => ("hole", "Hole out of view"),
                        "sighted" => ("hole", "Hole in view again"),
                        "own jump" => ("ours", "One of ours jumped"),
                        "appeared" => ("seen", "New on the overview"),
                        "vanished" => ("seen", "Gone from the overview"),
                        "local_in" => ("seen", "New in Local"),
                        "local_out" => ("seen", "Gone from Local"),
                        "scan_new" => ("sigs", "New signature"),
                        "scan_gone" => ("sigs", "A signature is gone"),
                        other => ("seen", other),
                    };
                    (group, text.to_string())
                }
                "jump" => ("ours", format!("Jumped to {}", e["to"].as_str().unwrap_or("another system"))),
                "dscan" | "local" | "probe" => ("copies", summary.to_string()),
                "copy" => ("copies", summary.to_string()),
                _ => return None,
            };
            Some(Moment { t, group, text })
        })
        .collect()
}

/// A stretch of one recording, and the moments in it.
#[derive(Clone, Debug, PartialEq)]
struct Stretch {
    piece: usize,
    from: f64,
    to: f64,
}

/// Around each moment, those that run into each other as one. `pieces`: when each recording
/// started and how long it is, in order. What wasn't recorded is left out.
fn stretches(times: &[u64], pieces: &[(u64, f64)]) -> Vec<Stretch> {
    let mut times = times.to_vec();
    times.sort_unstable();
    let mut wanted: Vec<(f64, f64)> = Vec::new();
    for t in times {
        let (from, to) = (t as f64 - BEFORE, t as f64 + AFTER);
        match wanted.last_mut() {
            Some(last) if from <= last.1 => last.1 = to,
            _ => wanted.push((from, to)),
        }
    }
    let mut out = Vec::new();
    for (from, to) in wanted {
        for (i, (started, seconds)) in pieces.iter().enumerate() {
            let (a, b) = ((from - *started as f64).max(0.0), (to - *started as f64).min(*seconds));
            if b - a >= 1.0 {
                out.push(Stretch { piece: i, from: a, to: b });
            }
        }
    }
    out
}

fn clock(seconds: f64) -> String {
    let ms = (seconds.max(0.0) * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

/// "18:42:27" of a moment, by this PC's clock.
fn time_of_day(t: u64, offset: i64) -> String {
    let t = (t as i64 + offset).rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
}

/// How far this PC's clock is from UTC, in seconds: from the same moment in both.
fn local_offset() -> i64 {
    let stamp = crate::camrec::local_stamp();
    let n: Vec<i64> = stamp.split([' ', '-']).filter_map(|p| p.parse().ok()).collect();
    let [_, _, _, h, m, s] = n[..] else { return 0 };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let off = (h * 3600 + m * 60 + s - now.rem_euclid(86_400)).rem_euclid(86_400);
    // Quarters of an hour, -12 to +14.
    let off = (off + 450) / 900 * 900;
    if off > 50_400 { off - 86_400 } else { off }
}

/// The subtitles of one video: `shown` are its stretches with where each starts in it.
fn subtitles(shown: &[(Stretch, f64)], pieces: &[(u64, f64)], moments: &[Moment], offset: i64) -> String {
    let mut lines: Vec<(f64, String)> = Vec::new();
    for (stretch, at) in shown {
        let started = pieces[stretch.piece].0 as f64;
        for m in moments {
            let into = m.t as f64 - started;
            if into >= stretch.from && into < stretch.to {
                // A cut starts at the second before.
                lines.push((at + into - stretch.from.floor(), format!("{}  {}", time_of_day(m.t, offset), m.text)));
            }
        }
    }
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = String::new();
    for (i, (from, text)) in lines.iter().enumerate() {
        let next = lines.get(i + 1).map_or(f64::MAX, |l| l.0);
        out.push_str(&format!("{}\n{} --> {}\n{text}\n\n", i + 1, clock(*from), clock((from + SAID).min(next).max(from + 0.5))));
    }
    out
}

/// The session's recordings that are finished, in order.
fn pieces_of(dir: &Path) -> Vec<Piece> {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    let mut pieces: Vec<Piece> = files.filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("mp4"))).filter_map(|p| Piece::read(&p).ok()).collect();
    pieces.sort_by_key(|p| p.started);
    pieces
}

/// Cuts these moments out of the session in `dir` into `<name>.mp4` (and `<name> 2.mp4`… when the
/// client's window had another size in between). Returns the files and their seconds together.
fn make(dir: &Path, moments: &[Moment], out: &Path, name: &str, offset: i64) -> Result<(Vec<PathBuf>, f64), String> {
    let pieces = pieces_of(dir);
    let spans: Vec<(u64, f64)> = pieces.iter().map(|p| (p.started, p.seconds)).collect();
    let times: Vec<u64> = moments.iter().map(|m| m.t).collect();
    let wanted = stretches(&times, &spans);
    if wanted.is_empty() {
        return Err("That isn't recorded, or it's in the part that's being recorded right now (5 minutes each): try again a little later.".into());
    }
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let (mut files, mut seconds) = (Vec::new(), 0.0);
    let mut rest = &wanted[..];
    while let Some(first) = rest.first() {
        let together = rest.iter().position(|s| !pieces[s.piece].fits(&pieces[first.piece])).unwrap_or(rest.len());
        let (now, later) = rest.split_at(together);
        let file = crate::camrec::unused_path(out, &format!("{name}.mp4"));
        let cuts: Vec<Cut> = now.iter().map(|s| Cut { piece: &pieces[s.piece], from: s.from, to: s.to }).collect();
        let (starts, long) = mp4cut::join(&cuts, &file, pieces[first.piece].started)?;
        let shown: Vec<(Stretch, f64)> = now.iter().cloned().zip(starts).collect();
        // Players pick up a subtitle file with the same name by themselves.
        let _ = std::fs::write(file.with_extension("srt"), subtitles(&shown, &spans, moments, offset));
        files.push(file);
        seconds += long;
        rest = later;
    }
    Ok((files, seconds))
}

fn log_of(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("log.jsonl")).unwrap_or_default()
}

/// What happened in a session, for the Recordings page; whether each is in a finished recording.
#[tauri::command(async)]
pub fn session_moments(app: AppHandle, path: String) -> Result<Vec<serde_json::Value>, String> {
    let dir = crate::sessions::folder(&app, &path)?;
    let spans: Vec<(u64, f64)> = pieces_of(&dir).iter().map(|p| (p.started, p.seconds)).collect();
    Ok(moments_in(&log_of(&dir)).iter().map(|m| serde_json::json!({ "t": m.t, "group": m.group, "text": m.text, "recorded": !stretches(&[m.t], &spans).is_empty() })).collect())
}

/// One video of every moment in these groups (`t` empty), or of the moments at `t`. Opens it.
#[tauri::command(async)]
pub fn session_highlights(app: AppHandle, path: String, groups: Vec<String>, t: Vec<u64>) -> Result<serde_json::Value, String> {
    let dir = crate::sessions::folder(&app, &path)?;
    let mut moments = moments_in(&log_of(&dir));
    moments.retain(|m| if t.is_empty() { groups.iter().any(|g| g == m.group) } else { t.contains(&m.t) });
    if moments.is_empty() {
        return Err("Nothing like that happened in this session.".into());
    }
    let left_out = moments.len().saturating_sub(MAX_MOMENTS);
    moments.truncate(MAX_MOMENTS);
    let offset = local_offset();
    let who = dir.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let session = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let name = if t.is_empty() { format!("{who} {session}") } else { format!("{who} {session} at {}", time_of_day(moments[0].t, offset).replace(':', "-")) };
    let out = crate::devrec::kind_dir(&app, crate::devrec::Kind::Videos)?.join("Highlights");
    let begun = std::time::Instant::now();
    let (files, seconds) = make(&dir, &moments, &out, &name, offset)?;
    log::info!("highlights: {} moments, {seconds:.0} s in {} file(s), made in {:.1} s", moments.len(), files.len(), begun.elapsed().as_secs_f64());
    use tauri_plugin_opener::OpenerExt;
    app.opener().open_path(files[0].to_string_lossy(), None::<&str>).map_err(|e| e.to_string())?;
    Ok(serde_json::json!({ "files": files.len(), "moments": moments.len(), "seconds": seconds.round(), "left_out": left_out, "name": files[0].file_name().map(|f| f.to_string_lossy().to_string()) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_happened_from_the_log() {
        let log = r#"{"character":"Marsella Scepter","kind":"started","system":"J145735","t":100}
{"kind":"camera","summary":"camera: activation","system":"J145735","t":200}
{"kind":"camera","summary":"camera: own jump","system":"J145735","t":210}
not a line
{"kind":"dscan","summary":"d-scan: 4 things · 2 Rifter","t":220}
{"from":"J145735","kind":"jump","t":230,"to":"J151817"}
{"kind":"stopped","t":240,"secs":140,"events":4}"#;
        let found = moments_in(log);
        assert_eq!(found.iter().map(|m| (m.t, m.group)).collect::<Vec<_>>(), [(200, "hole"), (210, "ours"), (220, "copies"), (230, "ours")]);
        assert_eq!(found[0].text, "Somebody jumped");
        assert_eq!(found[3].text, "Jumped to J151817");
    }

    #[test]
    fn moments_close_together_are_one_stretch_and_recordings_follow_on() {
        // Two recordings of 300 seconds, then a hole of 100 seconds, then one more.
        let pieces = [(1000, 300.0), (1300, 300.0), (1700, 300.0)];
        let s = |piece, from, to| Stretch { piece, from, to };
        assert_eq!(stretches(&[1105, 1100, 1200], &pieces), [s(0, 92.0, 115.0), s(0, 192.0, 210.0)]);
        assert_eq!(stretches(&[1298], &pieces), [s(0, 290.0, 300.0), s(1, 0.0, 8.0)]);
        assert_eq!(stretches(&[1002, 1650, 1695], &pieces), [s(0, 0.0, 12.0), s(2, 0.0, 5.0)]);
        assert!(stretches(&[10], &pieces).is_empty());
    }

    #[test]
    fn subtitles_say_what_and_when() {
        let moment = |t, text: &str| Moment { t, group: "hole", text: text.into() };
        let shown = [(Stretch { piece: 0, from: 92.5, to: 115.0 }, 0.0), (Stretch { piece: 1, from: 0.0, to: 8.0 }, 23.0)];
        let text = subtitles(&shown, &[(1000, 300.0), (1300, 300.0)], &[moment(1100, "One"), moment(1103, "Two"), moment(1301, "Three"), moment(1200, "Elsewhere")], -25_200);
        assert_eq!(text, "1\n00:00:08,000 --> 00:00:11,000\n17:18:20  One\n\n2\n00:00:11,000 --> 00:00:17,000\n17:18:23  Two\n\n3\n00:00:24,000 --> 00:00:30,000\n17:21:41  Three\n\n");
    }

    #[test]
    fn this_pcs_clock() {
        assert!((-43_200..=50_400).contains(&local_offset()));
        assert_eq!(time_of_day(0, -3600), "23:00:00");
    }
}
