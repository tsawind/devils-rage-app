//! 18 Dec (Tsa): the launcher scan on the Home screen (Omega time, PLEX, accounts), and "an easier
//! way to show the questionable intel about characters to mark them as spies ... mainly local files
//! and in-game launcher intel should bring up major signs". After Fenris's breach (disclosed
//! 11 Dec 2026: email, account name and character names taken together for most accounts), every
//! character on an account, and every account on one email, can be linked to the others.
//!
//! Everything here is read from this PC (the launcher survey, EVE's chat logs, Your accounts) and
//! stays on it: spy marks are this PC's incognito list, never sent anywhere.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

use tauri::AppHandle;

fn after(panel: &serde_json::Value, label: &str) -> Option<String> {
    let lines: Vec<&str> = panel.as_array()?.iter().filter_map(|l| l.as_str()).collect();
    let at = lines.iter().position(|l| l.contains(label))?;
    lines.get(at + 1).and_then(|l| l.split_once(':')).map(|(_, v)| v.trim().to_string())
}

/// The date in the launcher's Omega text ("2026-12-28"; since launcher 1.17.11 it can carry a
/// time and "UTC" after it).
pub fn date_of(text: &str) -> Option<String> {
    let d = text.trim().get(..10)?;
    let ok = d.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
    ok.then(|| d.to_string())
}

/// The EVE Online tab's last character: (name, security status, corporation).
pub fn last_played(account: &serde_json::Value) -> Option<(String, String, String)> {
    let lines: Vec<&str> = account["tabs"]["EVE Online"]["panel"].as_array()?.iter().filter_map(|l| l.as_str()).collect();
    let start = lines.iter().position(|l| l.starts_with("50006:"))?;
    let texts: Vec<String> = lines[start + 1..].iter().filter(|l| l.starts_with("50020:")).map(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()).unwrap_or_default()).take(3).collect();
    let [name, sec, corp] = <[String; 3]>::try_from(texts).ok()?;
    // A security status reads like "-0.60" / "5.00"; anything else isn't this block.
    if name.is_empty() || sec.parse::<f64>().is_err() {
        return None;
    }
    Some((name, sec, corp))
}

/// One account as the launcher showed it at the last "Read every account".
#[derive(Debug, Clone, serde::Serialize)]
pub struct LauncherAccount {
    pub login: String,
    pub omega: bool,
    /// Whether its Clone State was read at all (31 Dec: not read isn't Alpha).
    pub known: bool,
    pub omega_until: Option<String>,
    pub days_left: Option<i64>,
    pub plex: Option<u64>,
    pub last: Option<(String, String, String)>,
}

impl LauncherAccount {
    /// Alpha at the last launcher read, or its Omega's end date has passed since.
    pub fn is_alpha_now(&self) -> bool {
        self.known && (!self.omega || self.days_left.is_some_and(|d| d < 0))
    }
}

fn days_until(date: &str, today: (i64, i64, i64)) -> Option<i64> {
    let parts: Vec<i64> = date.split('-').filter_map(|p| p.parse().ok()).collect();
    let [y, m, d] = <[i64; 3]>::try_from(parts).ok()?;
    let days = |y: i64, m: i64, d: i64| -> i64 {
        // Days since 1970-01-01 (civil calendar).
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    };
    Some(days(y, m, d) - days(today.0, today.1, today.2))
}

fn today() -> (i64, i64, i64) {
    let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

pub fn accounts(survey: &serde_json::Value) -> Vec<LauncherAccount> {
    let now = today();
    survey["accounts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let login = a["account"].as_str()?.to_string();
            let clone = a["tabs"]["Clone State"]["tab"].as_str().unwrap_or_default().to_lowercase();
            let omega = clone.contains("omega");
            let known = omega || clone.contains("alpha");
            let omega_until = if omega { after(&a["tabs"]["Clone State"]["panel"], "EXPIRES ON").and_then(|d| date_of(&d)) } else { None };
            let plex = after(&a["tabs"]["PLEX"]["panel"], "PLEX BALANCE")
                .and_then(|p| p.replace([',', '.', ' '], "").parse::<u64>().ok())
                .or_else(|| a["tabs"]["PLEX"]["tab"].as_str().and_then(|t| t.trim_start_matches("PLEX").trim().replace(',', "").parse().ok()));
            Some(LauncherAccount { days_left: omega_until.as_deref().and_then(|d| days_until(d, now)), login, omega, known, omega_until, plex, last: last_played(a) })
        })
        .collect()
}

/// For Home: when the launcher was last read, and what it said (Omega ending soonest first).
#[tauri::command]
pub fn launcher_summary(app: AppHandle) -> serde_json::Value {
    let survey = crate::launch::read_survey(&app);
    let read_at = crate::shared::app_config(&app, "launcher-survey.json")
        .and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .map(|d| d.as_secs());
    let mut list = accounts(&survey);
    list.sort_by_key(|a| (a.omega, a.days_left.unwrap_or(i64::MAX)));
    let omega = list.iter().filter(|a| a.omega).count();
    let unread = list.iter().filter(|a| !a.known).count();
    let soon: Vec<&LauncherAccount> = list.iter().filter(|a| a.days_left.is_some_and(|d| d <= 14)).collect();
    let plex: u64 = list.iter().filter_map(|a| a.plex).sum();
    serde_json::json!({ "read_secs_ago": read_at, "accounts": list.len(), "omega": omega, "alpha": list.len() - omega - unread, "unread": unread, "plex": plex, "soon": soon, "list": list })
}

/// Characters whose Local chat logs are on this PC from the last `days` days (log header
/// "Listener:"), newest first, with when each was last seen.
fn chat_listeners(days: u64) -> BTreeMap<String, u64> {
    let mut out: BTreeMap<String, u64> = BTreeMap::new();
    let Some(dir) = crate::chatlog::default_dir() else { return out };
    let cutoff = SystemTime::now() - Duration::from_secs(days * 86_400);
    let mut files = Vec::new();
    for d in std::iter::once(dir.clone()).chain(std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir())) {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            if !name.starts_with("Local_") || !name.ends_with(".txt") {
                continue;
            }
            if let Ok(modified) = e.metadata().and_then(|m| m.modified()) {
                if modified >= cutoff {
                    files.push((p, modified));
                }
            }
        }
    }
    for (path, modified) in files.into_iter().take(3000) {
        if let Some(name) = listener(&path) {
            let ago = SystemTime::now().duration_since(modified).map(|d| d.as_secs()).unwrap_or(0);
            let entry = out.entry(name).or_insert(ago);
            *entry = (*entry).min(ago);
        }
    }
    out
}

/// The "Listener:" name in a chat log's header (UTF-16 LE).
fn listener(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut head = vec![0u8; 2048];
    let n = std::fs::File::open(path).ok()?.read(&mut head).ok()?;
    head.truncate(n & !1);
    let units: Vec<u16> = head.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let text = String::from_utf16_lossy(&units);
    let line = text.lines().find(|l| l.contains("Listener:"))?;
    Some(line.split_once("Listener:")?.1.trim().to_string()).filter(|n| !n.is_empty())
}

/// 24 Dec (Tsa: "I meant all my Spy characters"): everyone on an account, from its open row in the
/// launcher ("Girl Shady Tsawind Gallente Tsawind tsawind": the names run together, the account
/// last). Known names are cut out first, longest first; what's left between them is a name this PC
/// didn't know. A leftover of several words could be two characters (the bool says so).
pub fn row_characters(row: &str, account: &str, known: &[String]) -> Vec<(String, bool)> {
    // Empty slots aren't characters.
    let words: Vec<&str> = row.split_whitespace().collect();
    let empty = |at: usize| words.get(at..at + 3).is_some_and(|w| w.join(" ").eq_ignore_ascii_case(crate::launchergroup::EMPTY_SLOT));
    let words: Vec<&str> = (0..words.len()).filter(|&i| !(0..3).any(|back| i >= back && empty(i - back))).map(|i| words[i]).collect();
    let Some((last, words)) = words.split_last() else { return Vec::new() };
    if !last.eq_ignore_ascii_case(account.trim()) {
        return Vec::new();
    }
    let mut names: Vec<Vec<&str>> = known.iter().map(|n| n.split_whitespace().collect::<Vec<_>>()).filter(|n| !n.is_empty()).collect();
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    let mut out: Vec<(String, bool)> = Vec::new();
    let mut unknown: Vec<&str> = Vec::new();
    let mut at = 0;
    while at < words.len() {
        let hit = names.iter().find(|n| words.len() - at >= n.len() && n.iter().zip(&words[at..]).all(|(a, b)| a.eq_ignore_ascii_case(b)));
        if let Some(name) = hit {
            if !unknown.is_empty() {
                out.push((unknown.join(" "), unknown.len() > 1));
                unknown.clear();
            }
            out.push((words[at..at + name.len()].join(" "), false));
            at += name.len();
        } else {
            unknown.push(words[at]);
            at += 1;
        }
    }
    if !unknown.is_empty() {
        out.push((unknown.join(" "), unknown.len() > 1));
    }
    out
}

/// Login (lower case) → its characters, from the launcher's last read, its launch groups and who
/// played last; and the names that could be two characters (lower case).
fn who_is_where(survey: &serde_json::Value, launcher: &[LauncherAccount], seat: &crate::launch::SeatData, seen: &BTreeMap<String, u64>, state: &serde_json::Value) -> (BTreeMap<String, Vec<String>>, Vec<String>) {
    // Account → its characters (SeAT's copy, launch groups, the launcher's last played).
    let mut on_account: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for g in survey["manage_launch_groups"]["groups"].as_array().into_iter().flatten() {
        for m in g["members"].as_array().into_iter().flatten() {
            if let (Some(acc), Some(ch)) = (m["account"].as_str(), m["character"].as_str().filter(|c| !c.is_empty() && *c != "Character")) {
                let list = on_account.entry(acc.to_lowercase()).or_default();
                if !list.iter().any(|x| x.eq_ignore_ascii_case(ch)) {
                    list.push(ch.to_string());
                }
            }
        }
    }
    for a in launcher {
        if let Some((name, _, _)) = &a.last {
            let list = on_account.entry(a.login.to_lowercase()).or_default();
            if !list.iter().any(|x| x.eq_ignore_ascii_case(name)) {
                list.push(name.clone());
            }
        }
    }
    // Everyone on each account, from the launcher's own rows (not only who played last).
    let mut known: Vec<String> = on_account.values().flatten().cloned().collect();
    known.extend(seen.keys().cloned());
    known.extend(seat.accounts.iter().flat_map(|a| a.characters.iter().map(|c| c.name.clone())));
    known.extend(state["spies"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_string)));
    let mut unsure: Vec<String> = Vec::new();
    for a in survey["accounts"].as_array().into_iter().flatten() {
        let (Some(login), Some(row)) = (a["account"].as_str(), a["row"].as_str()) else { continue };
        for (name, maybe_two) in row_characters(row, login, &known) {
            if maybe_two {
                unsure.push(name.to_lowercase());
            }
            let list = on_account.entry(login.to_lowercase()).or_default();
            if !list.iter().any(|x| x.eq_ignore_ascii_case(&name)) {
                list.push(name);
            }
        }
    }
    if let Some(splits) = SPLITS.lock().unwrap().as_ref() {
        apply_splits(&mut on_account, &mut unsure, splits);
    }
    (on_account, unsure)
}

/// 26 Dec (Tsa's accounts 18 and 20 showed two characters as one name): runs of names worked out
/// against EVE's public lookup (run in lower case → its names), for as long as the app runs.
static SPLITS: std::sync::Mutex<Option<std::collections::HashMap<String, Vec<String>>>> = std::sync::Mutex::new(None);

fn apply_splits(on_account: &mut BTreeMap<String, Vec<String>>, unsure: &mut Vec<String>, splits: &std::collections::HashMap<String, Vec<String>>) {
    for list in on_account.values_mut() {
        let mut out: Vec<String> = Vec::new();
        for name in list.drain(..) {
            let names = match splits.get(&name.to_lowercase()) {
                Some(names) if unsure.contains(&name.to_lowercase()) => names.clone(),
                _ => vec![name],
            };
            for n in names {
                if !out.iter().any(|x| x.eq_ignore_ascii_case(&n)) {
                    out.push(n);
                }
            }
        }
        *list = out;
    }
    unsure.retain(|run| !splits.contains_key(run));
}

/// Work out the runs of names in the launcher's last read (asks EVE's public name lookup from this
/// PC). Only what's certain is kept; the rest stays marked "could be two characters".
pub async fn split_runs(app: &AppHandle) {
    let for_read = app.clone();
    let Ok(list) = tauri::async_runtime::spawn_blocking(move || characters_by_login(&for_read)).await else { return };
    let runs: Vec<String> = list.into_iter().filter(|(_, _, two)| *two).map(|(_, n, _)| n).collect();
    if runs.is_empty() {
        return;
    }
    let candidates: std::collections::BTreeSet<String> = runs.iter().flat_map(|r| name_splits(r)).flatten().collect();
    let mut ids = std::collections::HashMap::new();
    for chunk in candidates.into_iter().collect::<Vec<_>>().chunks(400) {
        ids.extend(crate::seatsync::esi_ids(chunk.to_vec()).await);
    }
    let local: std::collections::BTreeSet<u64> = crate::pcaccounts::all_chars().into_keys().collect();
    let mut guard = SPLITS.lock().unwrap();
    let splits = guard.get_or_insert_with(Default::default);
    for run in runs {
        if let Some((names, true)) = best_split(&run, &ids, &local) {
            splits.insert(run.to_lowercase(), names.into_iter().map(|(n, _)| n).collect());
        }
    }
}

/// Which of the spy check's rows "Mark all as spies" takes: on one of the launcher's accounts, not
/// on SeAT or the mapper, nothing decided yet, and a name we're sure of.
pub fn to_mark(rows: &[serde_json::Value]) -> Vec<String> {
    rows.iter().filter(|r| r["bulk"] == true).filter_map(|r| r["name"].as_str().map(str::to_string)).collect()
}

pub fn mark_all(app: &AppHandle) -> usize {
    let check = spy_check(app.clone());
    let names = to_mark(check["rows"].as_array().map(Vec::as_slice).unwrap_or_default());
    crate::incognito::set_spies(app, &names);
    names.len()
}

/// 26 Dec: `who_is_where` for Your accounts' own slots: (login, name, could it be two characters).
pub fn characters_by_login(app: &AppHandle) -> Vec<(String, String, bool)> {
    let survey = crate::launch::read_survey(app);
    let seat = crate::launch::load_seat(app);
    let (on_account, unsure) = who_is_where(&survey, &accounts(&survey), &seat, &chat_listeners(60), &crate::incognito::incognito_state());
    on_account.into_iter().flat_map(|(login, names)| names.into_iter().map(move |n| (login.clone(), n))).map(|(login, n)| { let two = unsure.contains(&n.to_lowercase()); (login, n, two) }).collect()
}

/// Every way to read a run of words as one to three names of one to three words each.
pub fn name_splits(run: &str) -> Vec<Vec<String>> {
    fn go(words: &[&str], left: usize) -> Vec<Vec<String>> {
        if words.is_empty() {
            return vec![Vec::new()];
        }
        if left == 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for n in 1..=words.len().min(3) {
            for rest in go(&words[n..], left - 1) {
                let mut names = vec![words[..n].join(" ")];
                names.extend(rest);
                out.push(names);
            }
        }
        out
    }
    go(&run.split_whitespace().collect::<Vec<_>>(), 3)
}

/// The reading of a run where every name is a real character (`ids`: lower-case name → id). One
/// whose characters all have settings files here (`local`) wins; else the one with fewest names.
/// The bool: sure of it.
pub fn best_split(run: &str, ids: &std::collections::HashMap<String, u64>, local: &std::collections::BTreeSet<u64>) -> Option<(Vec<(String, u64)>, bool)> {
    let mut real: Vec<Vec<(String, u64)>> = name_splits(run).into_iter().filter_map(|names| names.into_iter().map(|n| ids.get(&n.to_lowercase()).map(|id| (n, *id))).collect()).collect();
    let here: Vec<usize> = real.iter().enumerate().filter(|(_, names)| names.iter().all(|(_, id)| local.contains(id))).map(|(i, _)| i).collect();
    if let [only] = here[..] {
        return Some((real.swap_remove(only), true));
    }
    let sure = real.len() == 1;
    real.sort_by_key(Vec::len);
    real.into_iter().next().map(|names| (names, sure))
}

/// 18 Dec: every character this PC knows, with the signs that it's one of your spies (or
/// someone else's character on your PC), for Your accounts' "Spy check".
#[tauri::command]
pub fn spy_check(app: AppHandle) -> serde_json::Value {
    let survey = crate::launch::read_survey(&app);
    let seat = crate::launch::load_seat(&app);
    let launcher = accounts(&survey);
    // The corp most of your known characters fly for (from what the launcher showed).
    let mut corps: BTreeMap<String, usize> = BTreeMap::new();
    for a in &launcher {
        if let Some((name, _, corp)) = &a.last {
            if crate::incognito::is_public_name(name) {
                *corps.entry(corp.clone()).or_default() += 1;
            }
        }
    }
    let home_corp = corps.into_iter().max_by_key(|(_, n)| *n).map(|(c, _)| c);
    let seen = chat_listeners(60);
    let state = crate::incognito::incognito_state();
    let spies: Vec<String> = state["spies"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_lowercase)).collect();
    let (on_account, unsure) = who_is_where(&survey, &launcher, &seat, &seen, &state);
    let mut names: Vec<String> = on_account.values().flatten().cloned().collect();
    names.extend(seen.keys().cloned());
    names.extend(state["spies"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_string)));
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    let mut rows = Vec::new();
    for name in names {
        let public = crate::incognito::is_public_name(&name);
        let spy = spies.contains(&name.to_lowercase());
        let account = on_account.iter().find(|(_, chars)| chars.iter().any(|c| c.eq_ignore_ascii_case(&name))).map(|(a, _)| a.clone());
        let corp = launcher.iter().find_map(|a| a.last.as_ref().filter(|(n, _, _)| n.eq_ignore_ascii_case(&name)).map(|(_, sec, corp)| (sec.clone(), corp.clone())));
        let mut signs: Vec<String> = Vec::new();
        if let (Some((_, corp)), Some(home)) = (&corp, &home_corp) {
            if !corp.eq_ignore_ascii_case(home) {
                signs.push(format!("flies for {corp}, not {home}"));
            }
        }
        if !public {
            signs.push("not on Your accounts / SeAT or the mapper".into());
        }
        let mates: Vec<String> = account
            .as_ref()
            .and_then(|a| on_account.get(a))
            .map(|chars| chars.iter().filter(|c| !c.eq_ignore_ascii_case(&name) && crate::incognito::is_public_name(c)).cloned().collect())
            .unwrap_or_default();
        if !mates.is_empty() && (!public || spy) {
            // From this PC's own launcher (which characters share an account), never from leaked
            // data: the point is that the December breach leaked exactly this link to others.
            signs.push(format!("shares launcher account with {}: the December breach leaked which characters share an account, so others can link them", mates.join(", ")));
        }
        if unsure.contains(&name.to_lowercase()) {
            signs.push("read from the launcher's row, where names run together: could be two characters".into());
        }
        if let Some(ago) = seen.get(&name) {
            if !public {
                signs.push(format!("in Local on this PC {} ago", ago_text(*ago)));
            }
        }
        let seat_level = seat.accounts.iter().flat_map(|a| a.characters.iter()).find(|c| c.name.eq_ignore_ascii_case(&name)).map(|c| level_on_seat(c.level.as_deref()));
        let on_seat = seat_level.is_some();
        let level = crate::incognito::checked_level(&name).or(seat_level.map(str::to_string));
        let bulk = !public && !on_seat && !spy && level.is_none() && account.is_some() && !unsure.contains(&name.to_lowercase());
        rows.push(serde_json::json!({
            "bulk": bulk,
            "name": name, "account": account, "corp": corp.as_ref().map(|c| &c.1), "sec": corp.as_ref().map(|c| &c.0),
            "public": public, "on_seat": on_seat, "spy": spy, "signs": signs, "level": level,
            "seen_secs_ago": seen.get(&name),
        }));
    }
    rows.sort_by_key(|r| (r["spy"].as_bool() == Some(true), std::cmp::Reverse(r["signs"].as_array().map(|s| s.len()).unwrap_or(0))));
    serde_json::json!({ "home_corp": home_corp, "rows": rows, "launcher_read": !launcher.is_empty() })
}

/// 26 Dec (Tsa: his full Devils "should have already been in SeAT"): a character on Your accounts was
/// decided there, so the spy check doesn't ask about it again.
fn level_on_seat(level: Option<&str>) -> &'static str {
    match level {
        Some("ally") => "ally",
        Some("public") => "public",
        _ => "full",
    }
}

fn ago_text(secs: u64) -> String {
    match secs {
        s if s < 3600 => format!("{} min", s / 60),
        s if s < 86_400 => format!("{} h", s / 3600),
        s => format!("{} days", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_launcher_survey_reads_omega_plex_and_last_character() {
        let survey = serde_json::json!({ "accounts": [
            { "account": "tsawind", "tabs": {
                "Clone State": { "tab": "Clone State Omega", "panel": ["50020:OMEGA STATUS EXPIRES ON:", "50020:2027-03-25"] },
                "PLEX": { "tab": "PLEX 0", "panel": ["50020:YOUR PLEX BALANCE:", "50020:1,025"] },
                "EVE Online": { "tab": "EVE Online Ready", "panel": ["50000:EVE Online Ready", "50006:EVE Online", "50000:CLIENT IS RUNNING", "50020:Tsawind", "50020:-0.60", "50020:The Devil's Rage", "50012:[value=100]"] } } },
            { "account": "alpha1", "tabs": { "Clone State": { "tab": "Clone State Alpha", "panel": [] }, "PLEX": { "tab": "PLEX 25", "panel": [] }, "EVE Online": { "panel": [] } } }
        ]});
        let list = accounts(&survey);
        assert_eq!(list.len(), 2);
        assert!(list[0].omega && list[0].omega_until.as_deref() == Some("2027-03-25") && list[0].plex == Some(1025));
        assert_eq!(list[0].last, Some(("Tsawind".into(), "-0.60".into(), "The Devil's Rage".into())));
        assert!(!list[1].omega && list[1].plex == Some(25) && list[1].last.is_none());
        // Clone State not read (31 Dec: Dagwar's Omega accounts): not Alpha, just not known.
        let part = accounts(&serde_json::json!({ "accounts": [{ "account": "obs1", "tabs": { "EVE Online": { "panel": [] } } }] }));
        assert!(!part[0].known && !part[0].is_alpha_now() && list[1].is_alpha_now());
    }

    #[test]
    fn everyone_on_an_account_comes_from_its_row() {
        let known = vec!["Tsawind".to_string(), "Tsawind Gallente".into(), "MyThai".into()];
        let names = |row: &str, account: &str| row_characters(row, account, &known);
        assert_eq!(names("Girl Tsawind Gallente Tsawind tsawind", "tsawind"), vec![("Girl".to_string(), false), ("Tsawind Gallente".into(), false), ("Tsawind".into(), false)]);
        assert_eq!(names("MyThai Someone tsawind11", "tsawind11"), vec![("MyThai".to_string(), false), ("Someone".into(), false)]);
        assert_eq!(names("Some One tsawind12", "tsawind12"), vec![("Some One".to_string(), true)]);
        assert!(names("tsawind13", "tsawind13").is_empty());
        assert_eq!(names("Observer89 Create a Capsuleer obs5", "obs5"), vec![("Observer89".to_string(), false)]);
        assert!(names("Create a Capsuleer obs6", "obs6").is_empty());
        assert!(names("Some One", "tsawind14").is_empty());
    }

    #[test]
    fn worked_out_runs_become_their_own_characters() {
        let mut on_account: BTreeMap<String, Vec<String>> = [("tsawind18".to_string(), vec!["Ronny".to_string(), "AAa AAAa".into()]), ("x".to_string(), vec!["Some One".to_string()])].into();
        let mut unsure = vec!["aaa aaaa".to_string(), "some one".into()];
        let splits = [("aaa aaaa".to_string(), vec!["AAa".to_string(), "AAAa".into()])].into();
        apply_splits(&mut on_account, &mut unsure, &splits);
        assert_eq!(on_account["tsawind18"], vec!["Ronny", "AAa", "AAAa"]);
        assert_eq!(on_account["x"], vec!["Some One"]);
        assert_eq!(unsure, vec!["some one"]);
    }

    #[test]
    fn characters_on_your_accounts_are_already_decided() {
        assert_eq!(level_on_seat(Some("devil")), "full");
        assert_eq!(level_on_seat(None), "full");
        assert_eq!(level_on_seat(Some("ally")), "ally");
        assert_eq!(level_on_seat(Some("public")), "public");
    }

    #[test]
    fn mark_all_takes_only_the_rows_meant_for_it() {
        let rows = [serde_json::json!({ "name": "A", "bulk": true }), serde_json::json!({ "name": "B", "bulk": false }), serde_json::json!({ "name": "C" })];
        assert_eq!(to_mark(&rows), vec!["A"]);
    }

    #[test]
    fn a_run_of_names_is_read_as_real_characters() {
        let ids = |list: &[(&str, u64)]| list.iter().map(|(n, i)| (n.to_string(), *i)).collect::<std::collections::HashMap<_, _>>();
        let local = |list: &[u64]| list.iter().copied().collect::<std::collections::BTreeSet<_>>();
        assert_eq!(name_splits("A B"), vec![vec!["A".to_string(), "B".into()], vec!["A B".to_string()]]);
        // Only one reading is real: sure.
        assert_eq!(best_split("Some One", &ids(&[("some one", 1)]), &local(&[])), Some((vec![("Some One".into(), 1)], true)));
        // Both are: the one with files on this PC.
        let both = ids(&[("some one", 1), ("some", 2), ("one", 3)]);
        assert_eq!(best_split("Some One", &both, &local(&[2, 3])), Some((vec![("Some".into(), 2), ("One".into(), 3)], true)));
        // Nothing to tell them apart: fewest names, not sure.
        assert_eq!(best_split("Some One", &both, &local(&[])), Some((vec![("Some One".into(), 1)], false)));
        assert_eq!(best_split("Some One", &ids(&[]), &local(&[])), None);
    }

    #[test]
    fn omega_that_ran_out_since_the_read_counts_as_alpha() {
        let account = |omega, days_left| LauncherAccount { login: "x".into(), omega, known: true, omega_until: None, days_left, plex: None, last: None };
        assert!(account(false, None).is_alpha_now());
        assert!(account(true, Some(-1)).is_alpha_now());
        assert!(!account(true, Some(0)).is_alpha_now());
        assert!(!account(true, None).is_alpha_now());
    }

    #[test]
    fn omega_dates_with_a_time_and_utc_are_read() {
        assert_eq!(date_of("2026-12-28"), Some("2026-12-28".into()));
        assert_eq!(date_of(" 2026-12-28 11:05 UTC"), Some("2026-12-28".into()));
        assert_eq!(date_of("in 3 days, UTC"), None);
        assert_eq!(date_of("–––––––"), None);
    }

    #[test]
    fn days_left_count_calendar_days() {
        assert_eq!(days_until("2027-03-25", (2026, 12, 18)), Some(97));
        assert_eq!(days_until("2026-12-18", (2026, 12, 18)), Some(0));
        assert_eq!(days_until("2024-03-01", (2024, 2, 28)), Some(2));
    }
}
