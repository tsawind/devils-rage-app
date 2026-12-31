//! Patch 63: launch groups, defined right in the app. A group is a named set of characters;
//! "Open launcher" (option A) starts the official EVE launcher, which does all the sign-in
//! itself — the app never holds any EVE password or token. (Direct launch, option B, is a
//! separate, experimental path discussed with Tsa; it is not wired here.)
//!
//! The list lives in launch-groups.json next to settings.json; characters are the EVE clients
//! open now plus whatever a group already names, so you build groups from who you actually run.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Command;
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub members: Vec<String>,
    /// Members switched off: kept in the group (one click to turn back on) but skipped when
    /// cycling. EVE-O Preview's "!Name" entries come in this way.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
    /// Patch 63b: a hotkey (e.g. the pedal's "F13") that cycles this group forward.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward_hotkey: Option<String>,
    /// And one that cycles it backward.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backward_hotkey: Option<String>,
    /// Patch 116 (stacks): the color of this group's square / frame on the previews (#rrggbb).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Patch 116: move a client's EVE window into this stack's spot when it joins (its square
    /// on the preview) and back to where it was when it leaves.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remember_windows: bool,
    /// Patch 120: in the group and set up, but put away for now: not cycled, no square or frame
    /// on its preview. Shown again from the Launch groups page.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<String>,
    /// 7 Dec (Tsa): which of this group's stacks each character cycles in ("" = none). Anyone not
    /// listed goes to the group's first stack.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub stack_pick: std::collections::BTreeMap<String, String>,
    /// 7 Dec (Tsa: "drag the Stacks: pills in each launch group"): this group's order of its
    /// stacks: its characters' squares in that order (first = furthest right) unless a character
    /// has its own, and the first one is where its characters cycle unless picked otherwise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stack_order: Vec<String>,
    /// 30 Nov (Tsa): keys that cycle just this group's login screens. They may be the same keys
    /// as another group's pedal: the key then goes with whatever client is in front.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_forward_hotkey: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_backward_hotkey: Option<String>,
    /// 1 Dec (Tsa's colour groups: "add any account, character, or entire launch profile"):
    /// every open client using one of these settings profiles ("2", "PI1") is in the group…
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<String>,
    /// …and every character on these accounts (Your accounts' names). This PC's groups only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<String>,
    /// 29 Dec: someone dragged its rows into an order of their own (not saved here: from the
    /// group's prefs).
    #[serde(skip)]
    pub dragged: bool,
}

/// Members in this PC's dragged order: listed ones first, in that order, then the rest as they were.
pub fn in_order(members: Vec<String>, order: &[String]) -> Vec<String> {
    let mut out: Vec<String> = order.iter().filter(|n| members.contains(n)).cloned().collect();
    out.extend(members.into_iter().filter(|m| !order.contains(m)));
    out
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Groups {
    #[serde(default)]
    groups: Vec<Group>,
}

fn store_path(app: &AppHandle) -> Option<PathBuf> {
    crate::shared::app_config(app, "launch-groups.json")
}

fn load(app: &AppHandle) -> Groups {
    store_path(app)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Your launch groups.
#[tauri::command]
pub fn launch_groups(app: AppHandle) -> Vec<Group> {
    load(&app).groups
}

/// Save the whole list (the editor sends it back after any change).
#[tauri::command]
pub fn save_launch_groups(app: AppHandle, groups: Vec<Group>) -> Result<(), String> {
    let path = store_path(&app).ok_or("no config folder")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let cleaned: Vec<Group> = groups
        .into_iter()
        .take(50)
        .map(|g| {
            let members: Vec<String> = g.members.into_iter().take(150).collect();
            // 1 Dec: kept even when not listed: profile / account rules bring members in.
            let skipped = g.skipped.into_iter().take(150).collect();
            let hidden = g.hidden.into_iter().take(150).collect();
            let rules = |list: Vec<String>| -> Vec<String> {
                let mut out: Vec<String> = list.into_iter().map(|p| p.trim().chars().take(40).collect::<String>()).filter(|p| !p.is_empty()).collect();
                out.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
                out.truncate(30);
                out
            };
            Group {
                dragged: false,
            id: g.id,
            name: g.name.chars().take(60).collect(),
            members,
            skipped,
            forward_hotkey: g.forward_hotkey.filter(|h| !h.trim().is_empty()),
            backward_hotkey: g.backward_hotkey.filter(|h| !h.trim().is_empty()),
            color: clean_color(g.color),
            remember_windows: g.remember_windows,
            hidden,
            stack_pick: g.stack_pick.into_iter().take(150).collect(),
            stack_order: g.stack_order.into_iter().take(30).collect(),
            login_forward_hotkey: g.login_forward_hotkey.filter(|h| !h.trim().is_empty()),
            login_backward_hotkey: g.login_backward_hotkey.filter(|h| !h.trim().is_empty()),
            profiles: rules(g.profiles),
            accounts: rules(g.accounts),
            }
        })
        .collect();
    let text = serde_json::to_string_pretty(&Groups { groups: cleaned }).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    #[cfg(desktop)]
    register_cycle_hotkeys(&app);
    crate::previews::refresh_modes(&app);
    Ok(())
}

/// Patch 63c: groups brought in from an EVE-O Preview config. A group with the same name is
/// replaced (so importing again updates it); the rest stay.
#[allow(dead_code)]
pub fn merge_imported(app: &AppHandle, imported: Vec<Group>) -> Result<usize, String> {
    let mut groups = load(app).groups;
    let count = imported.len();
    for group in imported {
        groups.retain(|known| known.name != group.name);
        crate::cycle::forget(&group.id);
        groups.push(group);
    }
    save_launch_groups(app.clone(), groups)?;
    Ok(count)
}

// ---- Patch 66: launch groups from SeAT (Your accounts) ------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SeatCharacter {
    pub id: u64,
    pub name: String,
    /// 20 Nov: how much it shares in SeAT (devil, ally, public), for the marks on previews and bars.
    #[serde(default)]
    pub level: Option<String>,
    /// 30 Nov: SeAT's last ESI location: docked (true) or in space (false), and the system.
    #[serde(default)]
    pub docked: Option<bool>,
    #[serde(default)]
    pub system: Option<String>,
    /// 17 Dec: the ship it's in (SeAT's last ESI copy), for the in-space warning ("in an Archon").
    #[serde(default)]
    pub ship: Option<String>,
    /// 6 Dec: when it last logged in (ESI, unix seconds), from any PC.
    #[serde(default)]
    pub last_login: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SeatAccount {
    pub id: u64,
    pub nickname: String,
    /// The client profile number it stands for ("29" → settings_29).
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub order: u32,
    /// Patch 74: the EVE account it is (the launcher's account number), when SeAT knows it.
    #[serde(default)]
    pub launcher_user_id: Option<u64>,
    #[serde(default)]
    pub characters: Vec<SeatCharacter>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SeatMember {
    pub name: String,
    pub account: String,
    #[serde(default)]
    pub character_id: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SeatGroup {
    pub id: u64,
    pub name: String,
    /// own | corp | corp-slot (Main / Second / Third).
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub members: Vec<SeatMember>,
    /// 28 Nov: accounts in the group at their login screen (no character).
    #[serde(default)]
    pub logins: Vec<SeatLogin>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeatLogin {
    pub account: String,
    #[serde(default)]
    pub account_id: u64,
}

/// "Login N" for each account (N: its place in Your accounts' order, as login screens are named).
pub(crate) fn login_labels(seat: &SeatData) -> std::collections::HashMap<String, String> {
    let mut accounts: Vec<&SeatAccount> = seat.accounts.iter().collect();
    accounts.sort_by_key(|a| nickname_key(&a.nickname));
    accounts.iter().enumerate().map(|(i, a)| (a.nickname.clone(), format!("Login {}", i + 1))).collect()
}

/// The number in "Login 12" (for putting login screens in order).
pub(crate) fn login_number(name: &str) -> Option<u32> {
    name.strip_prefix("Login ")?.trim().parse().ok()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SeatData {
    #[serde(default)]
    pub synced_at: i64,
    #[serde(default)]
    pub accounts: Vec<SeatAccount>,
    #[serde(default)]
    pub groups: Vec<SeatGroup>,
}

/// What this PC adds to a SeAT group: pedal keys, switched-off members, login screens.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GroupPrefs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward_hotkey: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backward_hotkey: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
    #[serde(default)]
    pub login_screens: bool,
    /// Patch 116 (stacks): the color of this group's square / frame on the previews (#rrggbb).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Patch 116: move a client's EVE window into this stack's spot when it joins (its square
    /// on the preview) and back to where it was when it leaves.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remember_windows: bool,
    /// Patch 120: in the group and set up, but put away for now: not cycled, no square or frame
    /// on its preview. Shown again from the Launch groups page.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<String>,
    /// 7 Dec (Tsa): which of this group's stacks each character cycles in ("" = none). Anyone not
    /// listed goes to the group's first stack.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub stack_pick: std::collections::BTreeMap<String, String>,
    /// 7 Dec: the group's order of its stacks (see Group).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stack_order: Vec<String>,
    /// 7 Dec (Tsa: "a way to hide an entire group from the eve launcher"): whether this PC keeps
    /// the group in the EVE launcher (checks, updates, Launch). None: your own groups yes, corp
    /// groups no, so nobody's app writes every corp layout into their launcher.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_launcher: Option<bool>,
    /// Patch 153: this PC's cycle order for a SeAT group (dragged on the Launch groups page);
    /// characters not listed keep Your accounts' order after the listed ones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<String>,
    /// 30 Nov: keys for just this group's login screens (see Group).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_forward_hotkey: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_backward_hotkey: Option<String>,
    /// 30 Nov: the client profile this group's rows use in the EVE launcher ("DailyLogin");
    /// none: each account's own numbered profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher_profile: Option<String>,
    /// 1 Dec (Tsa: "different profiles for different characters"): a character's own profile in
    /// this group, over `launcher_profile` (Tsawind Gallente on "1", Darkness Holder on "Scan").
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub member_profiles: std::collections::BTreeMap<String, String>,
    /// 7 Dec (Tsa: "group the characters together by account, dragging the whole group would
    /// change the order"): the accounts' launch order in this group (Your accounts nicknames).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub account_order: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SeatPrefs {
    #[serde(default)]
    groups: std::collections::BTreeMap<String, GroupPrefs>,
}

fn config_file(app: &AppHandle, name: &str) -> Option<PathBuf> {
    // The app's folder whichever program asks (Peepshow reads the app's groups: shared.rs).
    crate::shared::app_config(app, name)
}

fn write_json(path: PathBuf, value: &impl Serialize) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// 30 Nov (Tsa: "we need a warning check if logging into characters that are in space").
/// 17 Dec (Tsa: launching his PI 2 group put a character in an Archon in space, with no
/// warning): where each character is, from SeAT itself when it answers (the app's key, a few
/// seconds at most), else this PC's copy of Your accounts, which is only as new as the last time
/// that page synced. Name (lower case) → (docked, system, ship).
async fn whereabouts(app: &AppHandle) -> HashMap<String, (Option<bool>, String, Option<String>)> {
    let mut out: HashMap<String, (Option<bool>, String, Option<String>)> = HashMap::new();
    for c in load_seat(app).accounts.iter().flat_map(|a| a.characters.iter()) {
        out.insert(c.name.to_lowercase(), (c.docked, c.system.clone().unwrap_or_default(), c.ship.clone()));
    }
    match tokio::time::timeout(std::time::Duration::from_secs(6), crate::seatapi::get_json(app, "launch-groups.json")).await {
        Ok(Ok(v)) => {
            for c in v["accounts"].as_array().into_iter().flatten().flat_map(|a| a["characters"].as_array().cloned().unwrap_or_default()) {
                if let Some(n) = c["name"].as_str() {
                    out.insert(n.to_lowercase(), (c["docked"].as_bool(), c["system"].as_str().unwrap_or_default().to_string(), c["ship"].as_str().map(str::to_string)));
                }
            }
        }
        Ok(Err(e)) => log::info!("in-space check: SeAT not asked ({e}); using this PC's copy"),
        Err(_) => log::info!("in-space check: SeAT took too long; using this PC's copy"),
    }
    out
}

/// "J145735 · in an Archon" (what's known of it).
fn where_text(system: &str, ship: Option<&str>) -> String {
    let ship = ship.map(str::trim).filter(|s| !s.is_empty()).map(|s| format!("in {} {s}", if s.starts_with(['A', 'E', 'I', 'O', 'U']) { "an" } else { "a" }));
    [Some(system.trim().to_string()).filter(|s| !s.is_empty()), ship].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// The characters SeAT last saw in space, of these names: (name, "system · in a ship").
pub async fn in_space_now(app: &AppHandle, names: &[String]) -> Vec<(String, String)> {
    if names.is_empty() {
        return Vec::new();
    }
    let at = whereabouts(app).await;
    let mut out: Vec<(String, String)> = Vec::new();
    for n in names {
        if let Some((Some(false), system, ship)) = at.get(&n.trim().to_lowercase()) {
            if !out.iter().any(|(m, _)| m.eq_ignore_ascii_case(n.trim())) {
                out.push((n.trim().to_string(), where_text(system, ship.as_deref())));
            }
        }
    }
    out
}

#[tauri::command]
pub async fn characters_in_space(app: AppHandle, names: Vec<String>) -> Vec<(String, String)> {
    in_space_now(&app, &names).await
}

/// The characters a launch group logs in: the launcher's group as Peepshow last read it ("Read
/// every account") and the group of that name in Your accounts, both (17 Dec: a group changed in
/// the launcher since the last read was missed). Whether either knows the group at all.
pub fn group_characters(app: &AppHandle, group: &str) -> (Vec<String>, bool) {
    let survey = read_survey(app);
    let mut known = false;
    let mut names: Vec<String> = Vec::new();
    for g in survey["manage_launch_groups"]["groups"].as_array().into_iter().flatten().filter(|g| g["name"].as_str().is_some_and(|n| n.trim().eq_ignore_ascii_case(group.trim()))) {
        known = true;
        names.extend(g["members"].as_array().into_iter().flatten().filter_map(|m| m["character"].as_str()).map(|n| n.trim().to_string()).filter(|n| !n.is_empty()));
    }
    let seat = load_seat(app);
    if let Some(g) = seat.groups.iter().find(|g| g.name.eq_ignore_ascii_case(group.trim())) {
        known = true;
        let prefs = load_prefs(app).groups.get(&g.id.to_string()).cloned().unwrap_or_default();
        let logins_off = prefs.skipped.iter().any(|s| s == crate::cycle::LOGIN_SCREENS);
        names.extend(group_entries(g, &prefs, &login_labels(&seat), logins_off).into_iter().map(|(_, _, c)| c).filter(|c| !c.is_empty()));
    }
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    (names, known)
}

/// The characters a launch group logs in that SeAT last saw in space.
#[tauri::command]
pub async fn launch_group_in_space(app: AppHandle, group: String) -> Vec<(String, String)> {
    let (names, _) = group_characters(&app, &group);
    in_space_now(&app, &names).await
}

/// 17 Dec: before launching a group: who's in space, and whether the app knows who's in it.
#[tauri::command]
pub async fn launch_group_check(app: AppHandle, group: String) -> serde_json::Value {
    let (names, known) = group_characters(&app, &group);
    let away = in_space_now(&app, &names).await;
    serde_json::json!({ "away": away, "known": known, "characters": names })
}

/// 17 Dec: a PI launch group, by its name: "PI", "pi2", "PI 3", "PI-alts" (not "Pilots").
pub fn is_pi_group(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    n.strip_prefix("pi").is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphabetic()))
}

/// 17 Dec (Tsa: the PI page's Log in "should get tied together with having a PI launchgroup ...
/// then if any characters need to be launched separately"; "default for a single character should
/// be the default account profile, only use the PI profiles if it's part of a launch group for
/// that"): who's due goes in through the PI launch groups that have them (each row with the
/// profile the group gives it), in the launcher's order; anyone due in no PI group is logged in
/// on its own with its account's own profile (the launcher's account setting is never changed).
/// Characters already in game are left out. `due`: the PI page's due characters, in its order.
pub async fn pi_login_plan(app: &AppHandle, due: &[String]) -> serde_json::Value {
    let survey = read_survey(app);
    let mut pi_groups: Vec<String> = survey["manage_launch_groups"]["groups"].as_array().into_iter().flatten().filter_map(|g| g["name"].as_str()).filter(|n| is_pi_group(n)).map(str::to_string).collect();
    for g in load_seat(app).groups.iter().filter(|g| is_pi_group(&g.name)) {
        if !pi_groups.iter().any(|n| n.eq_ignore_ascii_case(&g.name)) {
            pi_groups.push(g.name.clone());
        }
    }
    let open: Vec<String> = crate::clipboard::open_eve_windows().into_iter().map(|(n, _)| n.to_lowercase()).collect();
    let is_open = |n: &str| open.iter().any(|o| o == &n.trim().to_lowercase());
    let mut left: Vec<String> = due.iter().map(|n| n.trim().to_string()).filter(|n| !n.is_empty() && !is_open(n)).collect();
    let mut groups = Vec::new();
    let mut everyone: Vec<String> = Vec::new();
    for g in &pi_groups {
        let (chars, _) = group_characters(app, g);
        let has = |n: &str| chars.iter().any(|c| c.eq_ignore_ascii_case(n));
        let covers: Vec<String> = left.iter().filter(|n| has(n)).cloned().collect();
        if covers.is_empty() {
            continue;
        }
        left.retain(|n| !has(n));
        let others: Vec<String> = chars.iter().filter(|c| !covers.iter().any(|d| d.eq_ignore_ascii_case(c)) && !is_open(c)).cloned().collect();
        let in_game: Vec<String> = chars.iter().filter(|c| is_open(c)).cloned().collect();
        everyone.extend(covers.iter().cloned());
        everyone.extend(others.iter().cloned());
        groups.push(serde_json::json!({ "name": g, "due": covers, "also": others, "in_game": in_game }));
    }
    everyone.extend(left.iter().cloned());
    let alone: Vec<serde_json::Value> = left.iter().map(|n| serde_json::json!({ "name": n, "account": login_of_character(app, n) })).collect();
    let away = in_space_now(app, &everyone).await;
    let in_game: Vec<&String> = due.iter().filter(|n| is_open(n)).collect();
    // 24 Dec (Tsa: "it should have probably know that account 2 was alpha too and warned me"):
    // who's on an account the last launcher read had as Alpha, or whose Omega has ended since.
    let accounts = crate::launcherintel::accounts(&survey);
    let alpha: Vec<(&String, String)> = everyone
        .iter()
        .filter_map(|n| {
            let login = login_of_character(app, n)?;
            accounts.iter().any(|a| a.login.eq_ignore_ascii_case(&login) && a.is_alpha_now()).then_some((n, login))
        })
        .collect();
    serde_json::json!({ "pi_groups": pi_groups, "groups": groups, "alone": alone, "in_game": in_game, "away": away, "alpha": alpha })
}

/// 30 Nov: the EVE launcher's launch groups (names), from Peepshow's last "Read every account".
#[tauri::command]
pub fn launcher_group_names(app: AppHandle) -> Vec<String> {
    let survey: serde_json::Value = crate::shared::app_config(&app, "launcher-survey.json")
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    survey["manage_launch_groups"]["groups"].as_array().into_iter().flatten().filter_map(|g| g["name"].as_str().map(str::to_string)).collect()
}

pub fn read_survey(app: &AppHandle) -> serde_json::Value {
    crate::shared::app_config(app, "launcher-survey.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// 30 Nov: the launcher's accounts (login names, in its order), from the last "Read every account".
#[tauri::command]
pub fn launcher_logins(app: AppHandle) -> Vec<String> {
    read_survey(&app)["accounts"].as_array().into_iter().flatten().filter_map(|a| a["account"].as_str().map(str::to_string)).collect()
}

/// The launcher login and own profile number of one of Your accounts (by nickname).
fn launcher_account_of(app: &AppHandle, seat: &SeatData, survey: &serde_json::Value, nickname: &str) -> Option<(String, Option<String>)> {
    let account = seat.accounts.iter().find(|a| a.nickname == nickname)?;
    let number: Option<u32> = account.profile.as_deref().and_then(|p| p.parse().ok());
    let by_number = survey["accounts"].as_array().into_iter().flatten().find(|a| number.is_some() && own_number(a) == number).and_then(|a| a["account"].as_str().map(str::to_string));
    let login = account.launcher_user_id.and_then(|n| login_of_account(app, n)).or(by_number)?;
    Some((login, number.map(|n| n.to_string())))
}

/// A launch group row: (launcher account, character or "" at the login screen, client profile).
pub type LauncherRow = (String, String, String);

/// What one group of Your accounts should be in the launcher, by this PC's switches: members
/// switched off or hidden aren't wanted (Tsa: "remove Darkness Holder"). Profiles: the group's
/// launcher profile if it has one, else each account's own. Also who has no known account.
fn wanted_rows(app: &AppHandle, group: &str) -> Result<(Vec<LauncherRow>, Vec<String>), String> {
    let seat = load_seat(app);
    let survey = read_survey(app);
    let g = seat.groups.iter().find(|g| g.name.eq_ignore_ascii_case(group.trim())).ok_or("No such group in Your accounts.")?;
    let prefs = load_prefs(app).groups.get(&g.id.to_string()).cloned().unwrap_or_default();
    let profile_for = |own: Option<String>| prefs.launcher_profile.clone().filter(|p| !p.is_empty()).or(own).unwrap_or_default();
    let profile_of = |name: &str, own: Option<String>| prefs.member_profiles.get(name).filter(|p| !p.trim().is_empty()).cloned().unwrap_or_else(|| profile_for(own));
    let labels = login_labels(&seat);
    let mut wanted: Vec<LauncherRow> = Vec::new();
    let mut unknown: Vec<String> = Vec::new();
    // 1 Dec (Tsa: Tsawind Gallente "launched, but not in the stack"): switched off only takes it
    // off the pedal; hidden ones aren't launched.
    // 7 Dec (Tsa: account 1 had Tsawind, Tsawind Gallente, Girl Shady and its login screen): the
    // launcher has one row per account, so the first of an account in this PC's order wins.
    let logins_off = prefs.skipped.iter().any(|s| s == crate::cycle::LOGIN_SCREENS);
    let entries = group_entries(g, &prefs, &labels, logins_off);
    let mut used: Vec<String> = Vec::new();
    let mut ranked: Vec<(usize, LauncherRow)> = Vec::new();
    for (key, account, character) in entries {
        if used.iter().any(|a| a.eq_ignore_ascii_case(&account)) {
            continue;
        }
        used.push(account.clone());
        match launcher_account_of(app, &seat, &survey, &account) {
            Some((login, own)) => {
                let rank = prefs.account_order.iter().position(|a| a.eq_ignore_ascii_case(&account)).unwrap_or(usize::MAX);
                ranked.push((rank, (login, character.clone(), profile_of(&key, own))));
            }
            None => unknown.push(if character.is_empty() { account } else { character }),
        }
    }
    // dev.357 (Tsa: the launcher starts a group's rows top to bottom, "that is the launch order"):
    // rows in account order, tsawind2 before tsawind9 before tsawind11.
    // 7 Dec: the accounts in this group's own order (dragged on the page), the rest after them in
    // account order: the launcher starts them top to bottom.
    ranked.sort_by(|(ra, a), (rb, b)| ra.cmp(rb).then_with(|| account_order(&a.0).cmp(&account_order(&b.0))));
    wanted.extend(ranked.into_iter().map(|(_, r)| r));
    Ok((wanted, unknown))
}

/// A group's characters and login screens that launch, in this PC's order: (key, account,
/// character or "" at the login screen). Hidden ones are left out. Keys: the character's name,
/// or "login:<account>".
fn group_entries(g: &SeatGroup, prefs: &GroupPrefs, labels: &HashMap<String, String>, logins_off: bool) -> Vec<(String, String, String)> {
    let mut all: Vec<(String, String, String)> = g.members.iter().map(|m| (m.name.clone(), m.account.clone(), m.name.clone())).collect();
    if !logins_off {
        all.extend(g.logins.iter().filter(|l| !labels.get(&l.account).is_some_and(|n| prefs.skipped.contains(n) || prefs.hidden.contains(n))).map(|l| (format!("login:{}", l.account), l.account.clone(), String::new())));
    }
    all.retain(|(key, _, _)| !prefs.hidden.contains(key));
    let rank = |k: &str| prefs.order.iter().position(|o| o == k).unwrap_or(usize::MAX);
    all.sort_by_key(|(k, _, _)| rank(k));
    all
}

/// 7 Dec: the pills a group can't launch because another of the same account comes first.
#[tauri::command]
pub fn group_same_account(app: AppHandle, group: String) -> Vec<String> {
    let seat = load_seat(&app);
    let Some(g) = seat.groups.iter().find(|g| g.name.eq_ignore_ascii_case(group.trim())) else { return Vec::new() };
    let prefs = load_prefs(&app).groups.get(&g.id.to_string()).cloned().unwrap_or_default();
    let logins_off = prefs.skipped.iter().any(|s| s == crate::cycle::LOGIN_SCREENS);
    let mut used: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for (key, account, _) in group_entries(g, &prefs, &login_labels(&seat), logins_off) {
        if used.iter().any(|a| a.eq_ignore_ascii_case(&account)) {
            out.push(key);
        } else {
            used.push(account);
        }
    }
    out
}

/// "Tsawind11" → ("tsawind", 11): letters, then the number at the end (none: 0).
fn account_order(login: &str) -> (String, u32) {
    let digits: String = login.chars().rev().take_while(char::is_ascii_digit).collect::<Vec<_>>().into_iter().rev().collect();
    (login[..login.len() - digits.len()].to_lowercase(), digits.parse().unwrap_or(0))
}

fn same_row(a: &LauncherRow, b: &LauncherRow) -> bool {
    a.0.eq_ignore_ascii_case(&b.0) && a.1.trim().eq_ignore_ascii_case(b.1.trim())
}

/// `have` (the launcher's rows, None: no such group) against `wanted`.
fn compare_rows(wanted: &[LauncherRow], have: Option<&[LauncherRow]>) -> serde_json::Value {
    let row = |r: &LauncherRow| serde_json::json!({ "account": r.0, "character": r.1, "profile": r.2 });
    let have = have.unwrap_or_default();
    let missing: Vec<_> = wanted.iter().filter(|w| !have.iter().any(|h| same_row(w, h))).map(row).collect();
    let extra: Vec<_> = have.iter().filter(|h| !wanted.iter().any(|w| same_row(w, h))).map(row).collect();
    let profile: Vec<_> = wanted
        .iter()
        .filter_map(|w| have.iter().find(|h| same_row(w, h)).filter(|h| !w.2.is_empty() && !h.2.trim().eq_ignore_ascii_case(w.2.trim())).map(|h| serde_json::json!({ "account": w.0, "character": w.1, "has": h.2, "wants": w.2 })))
        .collect();
    // dev.357: the rows both have, in the launcher's order, must follow `wanted`'s order.
    let at: Vec<usize> = have.iter().filter_map(|h| wanted.iter().position(|w| same_row(w, h))).collect();
    let order = at.windows(2).any(|p| p[0] > p[1]);
    serde_json::json!({ "missing": missing, "extra": extra, "profile": profile, "order": order })
}

/// Keep the survey's copy of one launcher group up to date after a live look (None: it's gone).
fn remember_launcher_group(app: &AppHandle, group: &str, rows: Option<&[LauncherRow]>) {
    let Some(path) = crate::shared::app_config(app, "launcher-survey.json") else { return };
    let mut survey = read_survey(app);
    if !survey["manage_launch_groups"]["groups"].is_array() {
        survey["manage_launch_groups"]["groups"] = serde_json::json!([]);
    }
    if let Some(list) = survey["manage_launch_groups"]["groups"].as_array_mut() {
        let at = list.iter().position(|g| g["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(group.trim())));
        let entry = rows.map(|rows| serde_json::json!({ "name": group.trim(), "members": rows.iter().map(|r| serde_json::json!({ "account": r.0, "character": r.1, "profile": r.2 })).collect::<Vec<_>>() }));
        match (at, entry) {
            (Some(i), Some(e)) => list[i] = e,
            (Some(i), None) => {
                list.remove(i);
            }
            (None, Some(e)) => list.push(e),
            (None, None) => {}
        }
    }
    if let Ok(text) = serde_json::to_string_pretty(&survey) {
        let _ = std::fs::write(path, text);
    }
}

/// 30 Nov (Tsa: "how does this know it matches the launcher? Doesn't it need to go into the
/// manage details?"): one group of Your accounts against the launcher's group of the same name,
/// looked at live (Manage launch groups opened, the group read, closed again; nothing changed).
/// With the launcher shut, from the last Read every account. Lists missing rows, rows only in
/// the launcher and rows on the wrong client profile.
#[tauri::command]
pub async fn launcher_group_check(app: AppHandle, group: String) -> serde_json::Value {
    let name = group.trim().to_string();
    let live = tauri::async_runtime::spawn_blocking(move || crate::launchergroup::read_group(&name)).await.map_err(|e| e.to_string()).and_then(|r| r);
    check_against(&app, &group, live)
}

/// 7 Dec (Tsa: "it could just check the entire in-game launch groups at once"): every named
/// group read in one visit to the launcher's Manage screen; group name -> the same answer as
/// `launcher_group_check`.
#[tauri::command]
pub async fn launcher_groups_check(app: AppHandle, groups: Vec<String>) -> serde_json::Value {
    let names: Vec<String> = groups.iter().map(|g| g.trim().to_string()).filter(|g| !g.is_empty()).take(60).collect();
    let asked = names.clone();
    let live = tauri::async_runtime::spawn_blocking(move || crate::launchergroup::read_groups(&asked)).await.map_err(|e| e.to_string()).and_then(|r| r);
    let mut out = serde_json::Map::new();
    for group in &names {
        let one = match &live {
            Ok(all) => Ok(all.iter().find(|(n, _)| n == group).and_then(|(_, rows)| rows.clone())),
            Err(e) => Err(e.clone()),
        };
        out.insert(group.clone(), check_against(&app, group, one));
    }
    serde_json::Value::Object(out)
}

/// One group's wanted rows against what the launcher has (`live`: read now, or why it couldn't).
fn check_against(app: &AppHandle, group: &str, live: Result<Option<Vec<LauncherRow>>, String>) -> serde_json::Value {
    let (wanted, unknown) = match wanted_rows(app, group) {
        Ok(x) => x,
        Err(e) => return serde_json::json!({ "error": e }),
    };
    let (have, source): (Option<Vec<LauncherRow>>, String) = match live {
        Ok(rows) => {
            remember_launcher_group(app, group, rows.as_deref());
            (rows, "live".into())
        }
        Err(e) => {
            let survey = read_survey(app);
            let launcher = survey["manage_launch_groups"]["groups"].as_array().into_iter().flatten().find(|x| x["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(group.trim())));
            let rows = launcher.map(|x| {
                x["members"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|m| (m["account"].as_str().unwrap_or_default().to_string(), m["character"].as_str().unwrap_or_default().to_string(), m["profile"].as_str().unwrap_or_default().to_string()))
                    .collect()
            });
            (rows, format!("from the last Read every account (couldn't look live: {e})"))
        }
    };
    let mut out = compare_rows(&wanted, have.as_deref());
    out["in_launcher"] = serde_json::json!(have.is_some());
    out["unknown"] = serde_json::json!(unknown);
    out["source"] = serde_json::json!(source);
    out
}

/// Make the launcher's group match: create it if it has none, remove rows it shouldn't have,
/// set rows on the wrong profile, add the missing rows. Typed in through the Manage screen with
/// the launcher in front; it stops at the first thing that doesn't go as expected.
#[tauri::command]
pub async fn launcher_group_update(app: AppHandle, group: String, rebuild: Option<bool>, ignore_order: Option<bool>, force: Option<bool>) -> Result<String, String> {
    if !in_launcher(&app, &group) {
        return Err(format!("“{group}” is set to stay out of the EVE launcher on this PC (switch it on on the Launch groups page first)."));
    }
    let (wanted, _) = wanted_rows(&app, &group)?;
    let name = group.trim().to_string();
    let (rebuild, ignore_order, force) = (rebuild.unwrap_or(false), ignore_order.unwrap_or(false), force.unwrap_or(false));
    let profiles = profile_folders();
    let (said, rows) = tauri::async_runtime::spawn_blocking(move || {
        let first = crate::launchergroup::sync_group(&name, &wanted, rebuild || force, ignore_order, force, &profiles);
        // 7 Dec (Tsa: Daisy2 "could have just restarted itself"): one more go after a hiccup,
        // unless you pressed Esc. A rebuild starts the group over; an edit carries on.
        match first {
            Err(e) if !crate::launchergroup::esc_pressed() => {
                log::warn!("launcher update of {name}: {e}; trying once more");
                std::thread::sleep(std::time::Duration::from_secs(3));
                crate::launchergroup::sync_group(&name, &wanted, rebuild || force, ignore_order, force, &profiles).map_err(|again| format!("{again} (and before that: {e})"))
            }
            other => other,
        }
    })
    .await
    .map_err(|e| e.to_string())?
        // 7 Dec: whatever stopped it after Esc, say Esc (the page stops "Update all" on it).
        .map_err(|e| if crate::launchergroup::esc_pressed() && !e.contains("you pressed Esc") { format!("{e} (Stopped: you pressed Esc.)") } else { e })
        .inspect_err(|e| log::warn!("launcher update of {group}: {e}"))?;
    remember_launcher_group(&app, &group, Some(&rows));
    Ok(said)
}

/// 7 Dec (Tsa: "let the app delete them with warnings"): delete a group in the EVE launcher. Only
/// ones this PC doesn't keep there: old groups, or ones switched out of the launcher here.
#[tauri::command]
pub async fn launcher_group_delete(app: AppHandle, group: String) -> Result<String, String> {
    let ours = load_seat(&app).groups.iter().any(|g| g.name.eq_ignore_ascii_case(group.trim()));
    if ours && in_launcher(&app, &group) {
        return Err(format!("“{group}” is one of your launch groups kept in the EVE launcher here: switch it out of the launcher first."));
    }
    let name = group.trim().to_string();
    let said = tauri::async_runtime::spawn_blocking(move || crate::launchergroup::delete_group(&name)).await.map_err(|e| e.to_string())?.inspect_err(|e| log::warn!("launcher delete of {group}: {e}"))?;
    remember_launcher_group(&app, &group, None);
    Ok(said)
}

/// 7 Dec: rename a group in the EVE launcher too, after it was renamed here.
#[tauri::command]
pub async fn launcher_group_rename(app: AppHandle, from: String, to: String) -> Result<String, String> {
    let (from, to) = (from.trim().to_string(), to.trim().to_string());
    if from.is_empty() || to.is_empty() || from == to {
        return Err("Nothing to rename.".into());
    }
    let (f, t) = (from.clone(), to.clone());
    let said = tauri::async_runtime::spawn_blocking(move || crate::launchergroup::rename_group(&f, &t)).await.map_err(|e| e.to_string())?.inspect_err(|e| log::warn!("launcher rename of {from}: {e}"))?;
    let rows = read_survey(&app)["manage_launch_groups"]["groups"]
        .as_array()
        .and_then(|list| list.iter().find(|g| g["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(&from))))
        .and_then(|g| g["members"].as_array().cloned());
    if let Some(members) = rows {
        let rows: Vec<LauncherRow> = members.iter().filter_map(|m| Some((m["account"].as_str()?.to_string(), m["character"].as_str()?.to_string(), m["profile"].as_str().unwrap_or("").to_string()))).collect();
        remember_launcher_group(&app, &from, None);
        remember_launcher_group(&app, &to, Some(&rows));
    }
    Ok(said)
}

/// 7 Dec: this PC's client profiles (EVE's settings_* folders), the launcher's profile list.
fn profile_folders() -> Vec<String> {
    let Ok(root) = crate::profiles::root() else { return Vec::new() };
    std::fs::read_dir(root)
        .map(|dirs| dirs.flatten().filter(|d| d.path().is_dir()).filter_map(|d| crate::profiles::profile_of(&d.file_name().to_string_lossy()).map(str::to_string)).collect())
        .unwrap_or_default()
}

/// 7 Dec: whether this PC keeps a SeAT group in the EVE launcher (its switch; else own groups
/// yes, corp groups no). Groups SeAT doesn't have: yes.
fn in_launcher(app: &AppHandle, group: &str) -> bool {
    let Some(g) = load_seat(app).groups.into_iter().find(|g| g.name.eq_ignore_ascii_case(group.trim())) else { return true };
    load_prefs(app).groups.get(&g.id.to_string()).and_then(|p| p.in_launcher).unwrap_or(g.kind == "own")
}

/// 30 Nov (Home's launch row): every launcher account in its order with its own profile number and
/// its characters (Your accounts), and every client profile the launcher's groups use.
#[tauri::command]
pub fn launcher_board(app: AppHandle) -> serde_json::Value {
    let survey = read_survey(&app);
    let info: serde_json::Value = crate::shared::app_config(&app, "pc-account-info.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let seat = load_seat(&app);
    let mut accounts = Vec::new();
    for a in survey["accounts"].as_array().into_iter().flatten() {
        let Some(login) = a["account"].as_str() else { continue };
        let own = own_number(a);
        let number = number_of_login(&info, login);
        let seat_account = seat
            .accounts
            .iter()
            .find(|s| number.is_some() && s.launcher_user_id == number)
            .or_else(|| seat.accounts.iter().find(|s| own.is_some() && s.profile.as_deref().and_then(|p| p.parse::<u32>().ok()) == own));
        let characters: Vec<String> = seat_account.map(|s| s.characters.iter().map(|c| c.name.clone()).collect()).unwrap_or_default();
        accounts.push(serde_json::json!({ "login": login, "profile": own.map(|n| n.to_string()), "characters": characters }));
    }
    let mut profiles: Vec<String> = Vec::new();
    for g in survey["manage_launch_groups"]["groups"].as_array().into_iter().flatten() {
        for m in g["members"].as_array().into_iter().flatten() {
            if let Some(p) = m["profile"].as_str().filter(|p| !p.is_empty()) {
                if !profiles.iter().any(|x| x.eq_ignore_ascii_case(p)) {
                    profiles.push(p.to_string());
                }
            }
        }
    }
    // 1 Dec: and every profile folder on this PC (Scan wasn't in any launcher group yet).
    if let Ok(root) = crate::profiles::root() {
        for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some(p) = name.strip_prefix("settings_").filter(|p| !p.is_empty() && entry.path().is_dir()) {
                if !profiles.iter().any(|x| x.eq_ignore_ascii_case(p)) {
                    profiles.push(p.to_string());
                }
            }
        }
    }
    profiles.sort_by_key(|p| (p.parse::<u32>().is_err(), p.parse::<u32>().unwrap_or(0), p.to_lowercase()));
    serde_json::json!({ "accounts": accounts, "profiles": profiles })
}

/// 30 Nov: the launcher account a character is on: SeAT's account for it, then the launcher's name
/// for that account (by its EVE account number, else by its numbered profile).
pub fn login_of_character(app: &AppHandle, character: &str) -> Option<String> {
    let seat = load_seat(app);
    let account = seat.accounts.iter().find(|a| a.characters.iter().any(|c| c.name.eq_ignore_ascii_case(character.trim())))?;
    if let Some(login) = account.launcher_user_id.and_then(|n| login_of_account(app, n)) {
        return Some(login);
    }
    let number: u32 = account.profile.as_deref()?.parse().ok()?;
    read_survey(app)["accounts"].as_array()?.iter().find(|a| own_number(a) == Some(number)).and_then(|a| a["account"].as_str().map(str::to_string))
}

/// 30 Nov (Home): log one character in by name (its account is looked up).
#[tauri::command]
pub async fn launch_character_named(app: AppHandle, character: String) -> Result<String, String> {
    let character = character.trim().to_string();
    let login = login_of_character(&app, &character).ok_or(format!("Don't know which launcher account \"{character}\" is on (Your accounts, then Read every account in Peepshow)."))?;
    tauri::async_runtime::spawn_blocking(move || crate::launchergroup::play_character_now(&login, &character)).await.map_err(|e| e.to_string())?
}

/// The launcher's name for an EVE account number (its login, as the clients' sign-ins said).
pub fn login_of_account(app: &AppHandle, number: u64) -> Option<String> {
    let info: serde_json::Value = crate::shared::app_config(app, "pc-account-info.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok())?;
    info["accounts"][number.to_string()]["login"].as_str().map(str::to_string)
}

/// An account's own numbered client profile from the survey (Account Settings → Choose Profile).
fn own_number(account: &serde_json::Value) -> Option<u32> {
    account["tabs"]["Account Settings"]["panel"].as_array()?.iter().filter_map(|l| l.as_str()).find(|l| l.starts_with("50003:")).and_then(|l| {
        let v = l.split("value=").nth(1)?;
        v.trim_end_matches(']').split(',').next()?.trim().parse::<u32>().ok()
    })
}

/// The EVE account number the clients' sign-ins gave for this launcher login.
fn number_of_login(info: &serde_json::Value, login: &str) -> Option<u64> {
    info["accounts"].as_object().into_iter().flatten().find(|(_, v)| v["login"].as_str().is_some_and(|l| l.eq_ignore_ascii_case(login))).and_then(|(k, _)| k.parse::<u64>().ok())
}

/// 30 Nov: the launcher's launch groups for Your accounts: each row's account (EVE account number
/// and/or its own profile number) and character (none = at the login screen).
#[cfg_attr(not(test), allow(dead_code))]
fn launcher_group_rows(survey: &serde_json::Value, info: &serde_json::Value) -> Vec<serde_json::Value> {
    let numbers: std::collections::HashMap<String, u32> = survey["accounts"].as_array().into_iter().flatten().filter_map(|a| Some((a["account"].as_str()?.to_lowercase(), own_number(a)?))).collect();
    survey["manage_launch_groups"]["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| {
            let name = g["name"].as_str()?;
            let rows: Vec<serde_json::Value> = g["members"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| {
                    let login = m["account"].as_str()?;
                    let character = m["character"].as_str().filter(|c| !c.is_empty() && *c != "Character");
                    Some(serde_json::json!({ "launcher_user_id": number_of_login(info, login), "number": numbers.get(&login.to_lowercase()), "character": character }))
                })
                .collect();
            Some(serde_json::json!({ "name": name, "rows": rows }))
        })
        .collect()
}

/// 30 Dec: only the accounts that are in Your accounts (SeAT matches by account number, else by
/// their own profile number). The launcher's other accounts stay on this PC.
fn only_your_accounts(rows: Vec<serde_json::Value>, seat: &SeatData) -> Vec<serde_json::Value> {
    rows.into_iter()
        .filter(|row| {
            let user = row["launcher_user_id"].as_u64();
            let number = row["number"].as_u64().map(|n| n.to_string());
            seat.accounts.iter().any(|a| (user.is_some() && a.launcher_user_id == user) || (number.is_some() && a.profile == number))
        })
        .collect()
}

/// 30 Nov: Omega end date and PLEX of each account from the launcher survey, as SeAT takes them.
fn launcher_status_rows(survey: &serde_json::Value, info: &serde_json::Value) -> Vec<serde_json::Value> {
    let after = |panel: &serde_json::Value, label: &str| -> Option<String> {
        let lines: Vec<&str> = panel.as_array()?.iter().filter_map(|l| l.as_str()).collect();
        let at = lines.iter().position(|l| l.contains(label))?;
        lines.get(at + 1).and_then(|l| l.split_once(':')).map(|(_, v)| v.trim().to_string())
    };
    let mut out = Vec::new();
    for account in survey["accounts"].as_array().into_iter().flatten() {
        let Some(login) = account["account"].as_str() else { continue };
        let number = number_of_login(info, login);
        let own = own_number(account);
        if number.is_none() && own.is_none() {
            continue;
        }
        let clone = account["tabs"]["Clone State"]["tab"].as_str().unwrap_or_default().to_lowercase();
        if !clone.contains("omega") && !clone.contains("alpha") {
            continue;
        }
        let alpha = clone.contains("alpha");
        let until = after(&account["tabs"]["Clone State"]["panel"], "EXPIRES ON").and_then(|d| crate::launcherintel::date_of(&d));
        let plex = after(&account["tabs"]["PLEX"]["panel"], "PLEX BALANCE").and_then(|p| p.replace([',', '.', ' '], "").parse::<u64>().ok());
        out.push(serde_json::json!({ "launcher_user_id": number, "number": own, "alpha": alpha, "omega_until": if alpha { None } else { until }, "plex": plex }));
    }
    out
}

/// 24 Dec (Tsa: account 02 still said Omega after a scan that read it as Alpha): what the last
/// launcher read said about a login, and when. Newer than the client's last sign-in, it wins.
pub fn survey_tier(survey: &serde_json::Value, login: &str) -> Option<(&'static str, u64)> {
    let account = survey["accounts"].as_array()?.iter().find(|a| a["account"].as_str().is_some_and(|l| l.eq_ignore_ascii_case(login)))?;
    let clone = account["tabs"]["Clone State"]["tab"].as_str()?.to_lowercase();
    let tier = if clone.contains("alpha") { "alpha" } else if clone.contains("omega") { "omega" } else { return None };
    Some((tier, survey["at"].as_u64().unwrap_or(0)))
}

/// Send the launcher survey's Omega dates and PLEX to Your accounts whenever Peepshow writes a
/// new one (checked every 20 s; the Devils app has the SeAT session, Peepshow doesn't).
pub fn follow_launcher_survey(app: AppHandle) {
    std::thread::spawn(move || {
        let mut sent: Option<std::time::SystemTime> = None;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(20));
            let Some(path) = crate::shared::app_config(&app, "launcher-survey.json") else { continue };
            let Some(stamp) = std::fs::metadata(&path).and_then(|m| m.modified()).ok() else { continue };
            if sent == Some(stamp) {
                continue;
            }
            let survey: serde_json::Value = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            let info: serde_json::Value = crate::shared::app_config(&app, "pc-account-info.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            let seat = load_seat(&app);
            if seat.accounts.is_empty() {
                // Your accounts not read yet: look again in a while.
                continue;
            }
            let rows = only_your_accounts(launcher_status_rows(&survey, &info), &seat);
            sent = Some(stamp);
            if rows.is_empty() {
                continue;
            }
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let Ok((cookies, Some(xsrf))) = seat_session(&app) else { return };
                let sent = crate::http_client()
                    .post(format!("{}/devilsrage/accounts/launcher-status", crate::SEAT_URL))
                    .header("Accept", "application/json")
                    .header("Cookie", cookies)
                    .header("X-XSRF-TOKEN", xsrf)
                    .header("X-Requested-With", "XMLHttpRequest")
                    .json(&serde_json::json!({ "accounts": rows }))
                    .timeout(std::time::Duration::from_secs(20))
                    .send()
                    .await;
                match sent {
                    Ok(r) if r.status().is_success() => {
                        log::info!("launcher survey: Omega dates and PLEX sent to Your accounts ({})", r.text().await.unwrap_or_default());
                        // 26 Dec (Tsa renewed 02, scanned from Home, and Your accounts kept its old
                        // copy): the open page loads the new dates.
                        if let Some(view) = app.get_webview("accounts") {
                            let _ = view.eval("window.dispatchEvent(new CustomEvent('devils-rage-app:launcher-sent'));");
                        }
                    }
                    Ok(r) => log::info!("launcher survey: SeAT didn't take the Omega dates / PLEX ({})", r.status()),
                    Err(e) => log::info!("launcher survey: couldn't send the Omega dates / PLEX ({e})"),
                }
                // 7 Dec (Tsa: Daisy Bhaals and Devil 12 - 26 came back after deleting them): the
                // launcher's groups no longer go into Your accounts. Your accounts and the Launch
                // groups page lead; the launcher follows (Check / Update launcher).
            });
        }
    });
}

/// 7 Dec: Your accounts as this PC keeps them (youraccounts.rs), the master both programs change.
pub fn load_seat(app: &AppHandle) -> SeatData {
    let _ = app;
    crate::youraccounts::load().view()
}

fn load_prefs(app: &AppHandle) -> SeatPrefs {
    config_file(app, "seat-group-prefs.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Sort key for an account nickname, numbers by value ("2" before "10"), like the pages do.
pub(crate) fn nickname_key(nickname: &str) -> (u8, u64, String) {
    match nickname.trim().parse::<u64>() {
        Ok(n) => (0, n, String::new()),
        Err(_) => (1, 0, nickname.to_lowercase()),
    }
}

/// Patch 74: tie login screens to accounts. Account N in Your accounts order owns "Login N".
/// 25 Nov: accounts SeAT has no EVE account number for get one from this PC: a character of theirs
/// seen logged in here (its sign-in token named the EVE account), else the EVE account this PC
/// tied to it the first time that login screen showed up (clipboard.rs).
pub fn set_account_logins(app: &AppHandle, seat: &SeatData) {
    let mut accounts: Vec<&SeatAccount> = seat.accounts.iter().collect();
    accounts.sort_by_key(|a| nickname_key(&a.nickname));
    let users = account_users(app, &accounts);
    crate::clipboard::set_account_logins(
        accounts.iter().zip(&users).map(|(a, u)| (a.profile.clone().filter(|p| !p.trim().is_empty()), *u)).collect(),
        accounts.iter().map(|a| a.id).collect(),
    );
}

/// The EVE account number of each account (same order): SeAT's, else from a character of theirs
/// seen logged in on this PC, else the one this PC tied to it (clipboard.rs).
pub fn account_users(app: &AppHandle, accounts: &[&SeatAccount]) -> Vec<Option<u64>> {
    let mut users: Vec<Option<u64>> = accounts.iter().map(|a| a.launcher_user_id).collect();
    let seen = crate::pcaccounts::seen(app);
    for (i, account) in accounts.iter().enumerate() {
        if users[i].is_some() {
            continue;
        }
        let found = account.characters.iter().find_map(|c| seen.get(&c.name).copied());
        if let Some(user) = found.filter(|u| !users.contains(&Some(*u))) {
            users[i] = Some(user);
        }
    }
    // 28 Nov: an EVE login name ending in an account's number ("tsawind13" for account 13) ties
    // the two, before the first-come guesses below (Tsa's Alphas got each other's numbers that
    // way: account 13 had tsawind26).
    for (user, info) in crate::pcaccounts::infos(app) {
        if users.contains(&Some(user)) {
            continue;
        }
        let Some(n) = info.login.as_deref().and_then(trailing_number) else { continue };
        let matches: Vec<usize> = (0..accounts.len()).filter(|i| users[*i].is_none() && trailing_number(&accounts[*i].nickname) == Some(n)).collect();
        if let [i] = matches[..] {
            users[i] = Some(user);
        }
    }
    for (user, id) in crate::clipboard::learned_logins() {
        if users.contains(&Some(user)) {
            continue;
        }
        if let Some(i) = accounts.iter().position(|a| a.id == id) {
            if users[i].is_none() {
                users[i] = Some(user);
            }
        }
    }
    users
}

/// The number a name ends in: "tsawind13" → 13, "07" → 7, "tsawind" → None.
pub(crate) fn trailing_number(name: &str) -> Option<u32> {
    let digits: String = name.chars().rev().take_while(|c| c.is_ascii_digit()).collect::<Vec<_>>().into_iter().rev().collect();
    digits.parse().ok()
}

/// Read the saved accounts once on start-up so login screens get their account's number.
pub fn load_account_logins(app: &AppHandle) {
    let seat = load_seat(app);
    set_account_logins(app, &seat);
    tell_seat_users(app, &seat);
}

/// 27 Nov: accounts SeAT has no EVE account number for, whose number this PC knows for sure (a
/// character of theirs logged in here and its sign-in named the account): tell SeAT, so every
/// PC numbers their login screens right and Your accounts can show it. Guesses (a login screen
/// that took a free number) are never sent. Quietly does nothing without a SeAT session
/// (Peepshow).
fn tell_seat_users(app: &AppHandle, seat: &SeatData) {
    let seen = crate::pcaccounts::seen(app);
    let mut pairs: Vec<serde_json::Value> = Vec::new();
    let known: Vec<u64> = seat.accounts.iter().filter_map(|a| a.launcher_user_id).collect();
    for account in seat.accounts.iter().filter(|a| a.launcher_user_id.is_none()) {
        let Some(user) = account.characters.iter().find_map(|c| seen.get(&c.name).copied()) else { continue };
        if known.contains(&user) || pairs.iter().any(|p| p["launcher_user_id"] == user) {
            continue;
        }
        pairs.push(serde_json::json!({ "account_id": account.id, "launcher_user_id": user }));
    }
    if pairs.is_empty() {
        return;
    }
    let app = app.clone();
    // Off the main thread: reading the page's cookies there can hang on Windows.
    tauri::async_runtime::spawn(async move {
        let Ok((cookies, Some(xsrf))) = seat_session(&app) else { return };
        let sent = crate::http_client()
            .post(format!("{}/devilsrage/accounts/launcher-ids", crate::SEAT_URL))
            .header("Accept", "application/json")
            .header("Cookie", cookies)
            .header("X-XSRF-TOKEN", xsrf)
            .header("X-Requested-With", "XMLHttpRequest")
            .json(&serde_json::json!({ "ids": pairs }))
            .timeout(std::time::Duration::from_secs(20))
            .send()
            .await;
        match sent {
            Ok(r) if r.status().is_success() => {
                let body: serde_json::Value = r.json().await.unwrap_or_default();
                let saved = body["saved"].as_u64().unwrap_or(0);
                log::info!("told SeAT {saved} EVE account numbers it didn't have");
                if saved > 0 {
                    if let Ok(data) = fetch_seat(&app).await {
                        let _ = store_seat(&app, &data);
                    }
                }
            }
            Ok(r) => log::info!("SeAT didn't take the EVE account numbers ({})", r.status()),
            Err(e) => log::info!("couldn't tell SeAT the EVE account numbers ({e})"),
        }
    });
}

/// This PC's pedal keys and switches for one SeAT group (defaults when none saved).
pub(crate) fn seat_group_prefs(app: &AppHandle, id: u64) -> GroupPrefs {
    load_prefs(app).groups.remove(&id.to_string()).unwrap_or_default()
}

/// The Your accounts page handed us fresh groups (seatsync.rs).
pub fn store_seat(app: &AppHandle, data: &SeatData) -> Result<(), String> {
    // SeAT's copy as it came (older Peepshows read it), then merged into this PC's master.
    write_json(config_file(app, "seat-groups.json").ok_or("no config folder")?, data)?;
    log::info!("launch groups from SeAT: {} accounts, {} groups", data.accounts.len(), data.groups.len());
    crate::youraccounts::take_seat(data);
    let data = &load_seat(app);
    set_account_logins(app, data);
    crate::incognito::load(app);
    #[cfg(desktop)]
    register_cycle_hotkeys(app);
    crate::previews::refresh_modes(app);
    Ok(())
}

/// 7 Dec: Your accounts changed on this PC (an account or characters added): login screens, what's
/// public and the pedal keys follow.
pub fn accounts_changed(app: &AppHandle) {
    let data = load_seat(app);
    set_account_logins(app, &data);
    crate::incognito::load(app);
    #[cfg(desktop)]
    register_cycle_hotkeys(app);
}

/// The groups made on this PC, for SeAT to bring in (names only; login screens aren't characters).
pub fn local_for_import(app: &AppHandle) -> Vec<serde_json::Value> {
    load(app)
        .groups
        .into_iter()
        .map(|g| {
            // Patch 74: incognito characters never leave this PC.
            let members: Vec<String> = g.members.into_iter().filter(|m| m != crate::cycle::LOGIN_SCREENS && !g.skipped.contains(m) && crate::incognito::is_public_name(m)).collect();
            serde_json::json!({ "name": g.name, "members": members })
        })
        .filter(|g| g["members"].as_array().is_some_and(|m| !m.is_empty()))
        .collect()
}

/// After SeAT took them: keep a copy (launch-groups.imported.json) and clear the PC's list,
/// carrying each group's pedal keys over to the SeAT group of the same name.
pub fn retire_local(app: &AppHandle) -> Result<(), String> {
    let local = load(app).groups;
    let seat = load_seat(app);
    let mut prefs = load_prefs(app);
    for group in &local {
        if let Some(target) = seat.groups.iter().find(|s| s.name == group.name || s.name == format!("{} (mine)", group.name)) {
            let entry = prefs.groups.entry(target.id.to_string()).or_default();
            entry.forward_hotkey = entry.forward_hotkey.take().or(group.forward_hotkey.clone());
            entry.backward_hotkey = entry.backward_hotkey.take().or(group.backward_hotkey.clone());
            entry.login_screens = entry.login_screens || group.members.iter().any(|m| m == crate::cycle::LOGIN_SCREENS);
        }
    }
    write_json(config_file(app, "seat-group-prefs.json").ok_or("no config folder")?, &prefs)?;
    if let Some(path) = store_path(app) {
        if path.exists() {
            let _ = std::fs::copy(&path, path.with_file_name("launch-groups.imported.json"));
        }
        write_json(path, &Groups { groups: Vec::new() })?;
    }
    #[cfg(desktop)]
    register_cycle_hotkeys(app);
    Ok(())
}

/// Every group the pedal can cycle: SeAT's (with this PC's keys and switches), then the PC's own.
pub fn all_groups(app: &AppHandle) -> Vec<Group> {
    let prefs = load_prefs(app).groups;
    let seat = load_seat(app);
    let accounts = seat.accounts.clone();
    let labels = login_labels(&seat);
    // 1 Dec (Tsa: a client "should be tied to the profile that it launched with"): an open client
    // is in a SeAT group's stack only when it runs a profile that group launches it with.
    let running: std::collections::HashMap<String, String> = crate::clipboard::open_eve_windows().into_iter().filter_map(|(n, h)| crate::startline::settings_folder_of_window(h).map(|p| (n, p))).collect();
    let survey = if running.is_empty() { serde_json::Value::Null } else { read_survey(app) };
    let own_profile: std::collections::HashMap<String, String> = accounts.iter().flat_map(|a| a.characters.iter().filter_map(move |c| a.profile.clone().map(|p| (c.name.clone(), p)))).collect();
    let mut out: Vec<Group> = seat
        .groups
        .into_iter()
        .map(|g| {
            let p = prefs.get(&g.id.to_string()).cloned().unwrap_or_default();
            let launcher_rows: Vec<(String, String)> = survey["manage_launch_groups"]["groups"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|lg| lg["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(&g.name)))
                .flat_map(|lg| lg["members"].as_array().cloned().unwrap_or_default())
                .filter_map(|m| Some((m["character"].as_str()?.to_string(), m["profile"].as_str()?.to_string())))
                .collect();
            let names: Vec<String> = g.members.into_iter().map(|m| m.name).filter(|name| profile_fits(name, &running, &p, &launcher_rows, &own_profile)).collect();
            let mut members: Vec<String> = in_order(names, &p.order);
            // 28 Nov: its own login screens ("Login N"), in Login order; then only those cycle,
            // not every login screen on the PC.
            let mut own: Vec<String> = g.logins.iter().filter_map(|l| labels.get(&l.account).cloned()).collect();
            own.sort_by_key(|n| login_number(n).unwrap_or(u32::MAX));
            own.dedup();
            if !own.is_empty() {
                members.extend(own);
            } else if p.login_screens {
                members.push(crate::cycle::LOGIN_SCREENS.to_string());
            }
            Group { dragged: !p.order.is_empty(), id: format!("seat-{}", g.id), name: g.name, members, skipped: p.skipped, forward_hotkey: p.forward_hotkey, backward_hotkey: p.backward_hotkey, color: p.color, remember_windows: p.remember_windows, hidden: p.hidden, stack_pick: p.stack_pick, stack_order: p.stack_order, login_forward_hotkey: p.login_forward_hotkey, login_backward_hotkey: p.login_backward_hotkey, ..Default::default() }
        })
        .collect();
    let mut local = load(app).groups;
    if local.iter().any(|g| !g.profiles.is_empty() || !g.accounts.is_empty()) {
        let open = crate::clipboard::open_eve_windows();
        let profile_of: Vec<(String, Option<String>)> = open.iter().map(|(n, h)| (n.clone(), crate::startline::settings_folder_of_window(*h))).collect();
        for g in &mut local {
            g.members.extend(rule_members(g, &accounts, &profile_of));
        }
    }
    out.extend(local);
    out
}

/// 1 Dec: is this member's open client (if any) running a profile its group launches it with?
/// Its own profile in the group, the group's profile, its row's profile in the launcher; with
/// none of those set, its account's own numbered profile. Closed or not-yet-read: yes.
fn profile_fits(name: &str, running: &std::collections::HashMap<String, String>, p: &GroupPrefs, launcher_rows: &[(String, String)], own_profile: &std::collections::HashMap<String, String>) -> bool {
    let Some(now) = running.get(name) else { return true };
    let mut expected: Vec<&str> = Vec::new();
    expected.extend(p.member_profiles.get(name).map(String::as_str));
    expected.extend(p.launcher_profile.as_deref());
    expected.extend(launcher_rows.iter().filter(|(c, _)| c.eq_ignore_ascii_case(name)).map(|(_, pr)| pr.as_str()));
    expected.retain(|e| !e.trim().is_empty());
    if expected.is_empty() {
        match own_profile.get(name) {
            Some(own) => expected.push(own.as_str()),
            None => return true,
        }
    }
    expected.iter().any(|e| e.trim().eq_ignore_ascii_case(now.trim()))
}

/// 1 Dec: who a group's profile / account rules bring in that isn't listed already, in account
/// order: characters on its accounts, and open clients on its settings profiles.
fn rule_members(g: &Group, accounts: &[SeatAccount], open: &[(String, Option<String>)]) -> Vec<String> {
    let mut ordered: Vec<&SeatAccount> = accounts.iter().collect();
    ordered.sort_by_key(|a| nickname_key(&a.nickname));
    let place = |name: &str| ordered.iter().position(|a| a.characters.iter().any(|c| c.name == name)).unwrap_or(usize::MAX);
    let mut add: Vec<String> = Vec::new();
    for a in ordered.iter().filter(|a| g.accounts.iter().any(|w| w.trim().eq_ignore_ascii_case(a.nickname.trim()))) {
        add.extend(a.characters.iter().map(|c| c.name.clone()));
    }
    for (name, profile) in open {
        if profile.as_ref().is_some_and(|p| g.profiles.iter().any(|w| w.trim().eq_ignore_ascii_case(p.trim()))) {
            add.push(name.clone());
        }
    }
    add.retain(|n| !g.members.contains(n));
    add.sort_by_key(|n| place(n));
    add.dedup();
    add
}

/// Patch 66b: the app asks SeAT itself, signed in as you (the SeAT page's own cookies), instead
/// of waiting for the Your accounts page to hand the groups over.
pub(crate) fn seat_session(app: &AppHandle) -> Result<(String, Option<String>), String> {
    let view = app.get_webview(crate::PAGES_VIEW).ok_or("the app's page view isn't open")?;
    let url: tauri::Url = crate::SEAT_URL.parse().map_err(|e| format!("{e}"))?;
    let cookies = view.cookies_for_url(url).map_err(|e| e.to_string())?;
    if cookies.is_empty() {
        return Err("not signed in to SeAT in the app yet: open SeAT or Your accounts once".into());
    }
    let header = cookies.iter().map(|c| format!("{}={}", c.name(), c.value())).collect::<Vec<_>>().join("; ");
    // Laravel takes its XSRF-TOKEN cookie back as X-XSRF-TOKEN for anything that saves.
    let xsrf = cookies.iter().find(|c| c.name() == "XSRF-TOKEN").map(|c| percent_decode(c.value()));
    Ok((header, xsrf))
}

/// Patch 149: a session that can save. The page view's XSRF cookie expires with the SeAT session,
/// so ask SeAT for a fresh one first (the remembered login signs us back in) and use the cookies
/// it hands back; fall back to what the page view has.
pub(crate) async fn seat_write_session(app: &AppHandle) -> Result<(String, String), String> {
    let (cookies, xsrf) = seat_session(app)?;
    let mut jar: Vec<(String, String)> = cookies.split("; ").filter_map(|c| c.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))).collect();
    if let Ok(response) = crate::http_client()
        .get(format!("{}/devilsrage/accounts/mine.json", crate::SEAT_URL))
        .header("Accept", "application/json")
        .header("Cookie", &cookies)
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
    {
        for value in response.headers().get_all(reqwest::header::SET_COOKIE) {
            let Ok(text) = value.to_str() else { continue };
            let Some((name, rest)) = text.split(';').next().and_then(|c| c.split_once('=')) else { continue };
            jar.retain(|(k, _)| k != name);
            jar.push((name.to_string(), rest.to_string()));
        }
    }
    let fresh = jar.iter().find(|(k, _)| k == "XSRF-TOKEN").map(|(_, v)| percent_decode(v)).or(xsrf);
    let header = jar.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
    Ok((header, fresh.ok_or("SeAT's session is missing: open SeAT in the app once, then try again")?))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Patch 123: your characters' assets and your division hangar from SeAT, saved on this PC
/// (assets-snapshot.json); with `offline` (or SeAT unreachable), the last saved copy.
#[tauri::command]
pub async fn seat_assets(app: AppHandle, offline: bool, system: Option<String>, as_user: Option<i64>) -> Result<serde_json::Value, String> {
    // Viewing as another member (SeAT admins) or another system keeps its own saved copy.
    let file = match (&system, as_user) {
        (None, None) => "assets-snapshot.json".to_string(),
        _ => format!("assets-snapshot-{}-{}.json", system.as_deref().unwrap_or("home").replace(|c: char| !c.is_ascii_alphanumeric(), "_"), as_user.unwrap_or(0)),
    };
    let path = config_file(&app, &file).ok_or("no config folder")?;
    let saved = || std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    if offline {
        return saved().ok_or_else(|| "Nothing saved on this PC yet: load from SeAT once.".to_string());
    }
    let fresh: Result<serde_json::Value, String> = async {
        // 7 Dec: with the app's own key when it has one (no SeAT page or session needed).
        if crate::seatapi::key(&app).is_some() {
            let mut rest = String::from("assets.json?");
            if let Some(sys) = &system {
                rest.push_str(&format!("system={}&", sys.replace(|c: char| !c.is_ascii_alphanumeric() && c != '-', "")));
            }
            if let Some(u) = as_user {
                rest.push_str(&format!("as={u}"));
            }
            match crate::seatapi::get_json(&app, &rest).await {
                Ok(data) => return Ok(data),
                Err(e) => log::info!("Assets (app key): {e}; trying the sign-in"),
            }
        }
        let (cookies, _) = seat_session(&app)?;
        let response = crate::http_client()
            .get(format!("{}/devilsrage/assets.json", crate::SEAT_URL))
            .query(&[("system", system.clone().unwrap_or_default()), ("as", as_user.map(|u| u.to_string()).unwrap_or_default())])
            .header("Accept", "application/json")
            .header("Cookie", cookies)
            .timeout(std::time::Duration::from_secs(90))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("SeAT answered {} (sign in to SeAT in the app again?)", response.status()));
        }
        response.json::<serde_json::Value>().await.map_err(|_| "SeAT didn't send assets (signed out? open SeAT once)".to_string())
    }
    .await;
    match fresh {
        Ok(data) => {
            write_json(path.clone(), &data)?;
            Ok(data)
        }
        Err(err) => saved().map(|mut d| {
            d["offlineBecause"] = serde_json::Value::String(err.clone());
            d
        }).ok_or(err),
    }
}

/// Patch 124: set or clear a plan on SeAT: scope "corp" (War / Being evicted, directors) or
/// "me" (Vacation, the others' directors see it).
#[tauri::command]
pub async fn seat_asset_mode(app: AppHandle, scope: String, mode: Option<String>, threat: Option<u8>, days: Option<u32>) -> Result<String, String> {
    let said = asset_mode_on_seat(&app, &scope, &mode, threat, days).await?;
    // 7 Dec (Tsa: "I remove the Being evicted but it comes back"): the page opens on this PC's
    // saved copy, which still had the old mode. The copy gets the new mode too.
    if let Some(path) = config_file(&app, "assets-snapshot.json") {
        if let Some(mut saved) = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) {
            let key = if scope == "corp" { "corp_mode" } else { "my_mode" };
            saved[key] = match &mode {
                Some(m) if scope == "corp" => serde_json::json!({ "mode": m, "since": chrono_now_iso() }),
                Some(m) => serde_json::json!({ "mode": m }),
                None => serde_json::Value::Null,
            };
            let _ = write_json(path, &saved);
        }
    }
    Ok(said)
}

/// The plan on SeAT: with the app's key when it has one, else the sign-in.
async fn asset_mode_on_seat(app: &AppHandle, scope: &str, mode: &Option<String>, threat: Option<u8>, days: Option<u32>) -> Result<String, String> {
    let body = serde_json::json!({ "scope": scope, "mode": mode, "threat": threat, "days": days });
    if crate::seatapi::key(app).is_some() {
        let (status, said) = crate::seatapi::post_json(app, "assets/mode", body.clone()).await?;
        if status >= 300 {
            return Err(said["message"].as_str().map(str::to_string).unwrap_or_else(|| format!("SeAT answered {status}")));
        }
        return Ok(said["message"].as_str().unwrap_or("Saved.").to_string());
    }
    let (cookies, xsrf) = crate::launch::seat_write_session(app).await?;
    let response = crate::http_client()
        .post(format!("{}/devilsrage/assets/mode", crate::SEAT_URL))
        .header("Accept", "application/json")
        .header("Cookie", cookies)
        .header("X-XSRF-TOKEN", xsrf)
        .header("X-Requested-With", "XMLHttpRequest")
        .json(&body)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = response.status();
    let said: serde_json::Value = response.json().await.unwrap_or_default();
    if !status.is_success() {
        return Err(said["message"].as_str().map(str::to_string).unwrap_or_else(|| format!("SeAT answered {status}")));
    }
    Ok(said["message"].as_str().unwrap_or("Saved.").to_string())
}

/// A change on the Assets page, sent to SeAT with the app's key, else with the SeAT sign-in.
async fn seat_asset_post(app: &AppHandle, rest: &str, body: serde_json::Value) -> Result<serde_json::Value, String> {
    let (status, said) = if crate::seatapi::key(app).is_some() {
        crate::seatapi::post_json(app, rest, body).await?
    } else {
        let (cookies, xsrf) = crate::launch::seat_write_session(app).await?;
        let response = crate::http_client()
            .post(format!("{}/devilsrage/{rest}", crate::SEAT_URL))
            .header("Accept", "application/json")
            .header("Cookie", cookies)
            .header("X-XSRF-TOKEN", xsrf)
            .header("X-Requested-With", "XMLHttpRequest")
            .json(&body)
            .timeout(std::time::Duration::from_secs(30))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        (response.status().as_u16(), response.json().await.unwrap_or_default())
    };
    if !(200..300).contains(&status) {
        return Err(said["message"].as_str().map(str::to_string).unwrap_or_else(|| format!("SeAT answered {status}")));
    }
    Ok(said)
}

/// 29 Dec (Tsa: a "set desto" on Assets): sets the in-game destination of your own characters that
/// are online, through SeAT, the mapper and EVE's own API. No systems: who is online and may.
#[tauri::command]
pub async fn seat_asset_waypoint(app: AppHandle, pilots: Vec<i64>, systems: Vec<i64>, add: bool) -> Result<serde_json::Value, String> {
    seat_asset_post(&app, "assets/waypoint", serde_json::json!({ "pilots": pilots, "systems": systems, "add": add })).await
}

/// 18 Dec (Tsa: Discord bot alerts added and removed per row on Assets): one system's alert on or
/// off (SeAT asks the mapper, whose bot DMs you when an exit opens near there). This PC's saved
/// copy gets the change too, so the bell stays as set.
#[tauri::command]
pub async fn seat_asset_watch(app: AppHandle, system: i64, on: bool, max_jumps: Option<u8>) -> Result<String, String> {
    let body = serde_json::json!({ "system": system, "on": on, "max_jumps": max_jumps.unwrap_or(5) });
    let said = seat_asset_post(&app, "assets/watch", body).await?;
    if let Some(path) = config_file(&app, "assets-snapshot.json") {
        if let Some(mut saved) = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) {
            if let Some(places) = saved["places"].as_array_mut() {
                for place in places.iter_mut().filter(|p| p["id"].as_i64() == Some(system)) {
                    place["watch"] = if on { serde_json::json!(max_jumps.unwrap_or(5)) } else { serde_json::Value::Null };
                }
            }
            let _ = write_json(path, &saved);
        }
    }
    Ok(said["message"].as_str().unwrap_or("Saved.").to_string())
}

/// 7 Dec (Tsa: Assets "should be easy"): the Devils app keeps this PC's Assets copy fresh in the
/// background (every 30 minutes, with its key), so the page opens current and works offline.
pub fn start_assets_refresh(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(30 * 60)).await;
            if crate::seatapi::key(&app).is_some() {
                if let Err(e) = seat_assets(app.clone(), false, None, None).await {
                    log::info!("Assets: background refresh failed ({e})");
                }
            }
        }
    });
}

/// Now as an ISO time (UTC), for the saved copy's "since".
fn chrono_now_iso() -> String {
    iso_of(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0))
}

fn iso_of(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Patch 125: which characters the EVE launcher loaded for each account, from its logs on this
/// PC (%APPDATA%\EVE Online\logs): "Fetching details for N character(s) { characterIds: [...] }"
/// then "Fetched N character details { userId: ... }". The latest log wins.
pub fn launcher_accounts() -> Vec<(u64, Vec<u64>)> {
    let Some(dir) = dirs::config_dir().map(|d| d.join("EVE Online").join("logs")) else { return Vec::new() };
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .map(|r| {
            r.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("eve-online-launcher-") && n.ends_with(".log")))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    let mut accounts: std::collections::BTreeMap<u64, Vec<u64>> = std::collections::BTreeMap::new();
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        accounts_from_log(&text, &mut accounts);
    }
    accounts.into_iter().filter(|(_, c)| !c.is_empty()).collect()
}

/// One launcher log: each "characterIds: [...]" belongs to the next "character details ... userId".
pub fn accounts_from_log(text: &str, accounts: &mut std::collections::BTreeMap<u64, Vec<u64>>) {
    const IDS: &str = "characterIds: [";
    const DONE: &str = "character details";
    let mut pending: Vec<u64> = Vec::new();
    let mut rest = text;
    loop {
        let fetching = rest.find(IDS);
        let fetched = rest.find(DONE);
        match (fetching, fetched) {
            (Some(a), b) if b.is_none_or(|b| a < b) => {
                let after = &rest[a + IDS.len()..];
                let end = after.find(']').unwrap_or(0);
                pending = after[..end].split(',').filter_map(|n| n.trim().parse().ok()).collect();
                rest = &after[end..];
            }
            (_, Some(b)) => {
                let after = &rest[b + DONE.len()..];
                let line = after.lines().next().unwrap_or("");
                let user = line.find("userId:").and_then(|i| line[i + 7..].trim_start().split(|c: char| !c.is_ascii_digit()).next().and_then(|n| n.parse::<u64>().ok()));
                if let Some(user) = user.filter(|_| !pending.is_empty()) {
                    // A character moved to another account: drop it from the old one.
                    for list in accounts.values_mut() {
                        list.retain(|c| !pending.contains(c));
                    }
                    accounts.insert(user, std::mem::take(&mut pending));
                }
                rest = after;
            }
            _ => break,
        }
    }
}

/// Patch 125: group Your accounts on SeAT from the launcher's logs. Only characters SeAT already
/// has for you are sent (characters it doesn't know never leave this PC).
#[tauri::command]
pub async fn group_accounts_from_launcher(app: AppHandle) -> Result<String, String> {
    let found = launcher_accounts();
    if found.is_empty() {
        return Err("No accounts in the EVE launcher's logs on this PC (open the launcher once).".into());
    }
    let (cookies, xsrf) = crate::launch::seat_write_session(&app).await?;
    let client = crate::http_client();
    let mine: serde_json::Value = client
        .get(format!("{}/devilsrage/accounts/mine.json", crate::SEAT_URL))
        .header("Accept", "application/json")
        .header("Cookie", cookies.clone())
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|_| "SeAT didn't answer (signed out? open SeAT once)".to_string())?;
    let known: std::collections::HashSet<u64> = mine["character_ids"].as_array().map(|a| a.iter().filter_map(|v| v.as_u64()).collect()).unwrap_or_default();
    let accounts: Vec<serde_json::Value> = found
        .into_iter()
        .filter_map(|(user, chars)| {
            let chars: Vec<u64> = chars.into_iter().filter(|c| known.contains(c)).take(3).collect();
            (!chars.is_empty()).then(|| serde_json::json!({ "user_id": user, "character_ids": chars }))
        })
        .collect();
    if accounts.is_empty() {
        return Err("None of the launcher's characters are on SeAT for you.".into());
    }
    let response = client
        .post(format!("{}/devilsrage/accounts/launcher-import", crate::SEAT_URL))
        .header("Accept", "application/json")
        .header("Cookie", cookies)
        .header("X-XSRF-TOKEN", xsrf)
        .header("X-Requested-With", "XMLHttpRequest")
        .json(&serde_json::json!({ "accounts": accounts }))
        .timeout(std::time::Duration::from_secs(60))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = response.status();
    let body: serde_json::Value = response.json().await.unwrap_or_default();
    if !status.is_success() {
        return Err(body["message"].as_str().map(str::to_string).unwrap_or_else(|| format!("SeAT answered {status}")));
    }
    Ok(body["message"].as_str().unwrap_or("Done.").to_string())
}

pub(crate) async fn fetch_seat(app: &AppHandle) -> Result<SeatData, String> {
    // 7 Dec: with the app's own key when it has one (no SeAT page or session needed).
    if crate::seatapi::key(app).is_some() {
        match crate::seatapi::get_json(app, "launch-groups.json").await {
            Ok(v) => match serde_json::from_value::<SeatData>(v) {
                Ok(data) => return Ok(data),
                Err(e) => log::info!("SeAT (app key): Your accounts unreadable ({e}); trying the sign-in"),
            },
            Err(e) => log::info!("SeAT (app key): {e}; trying the sign-in"),
        }
    }
    let data = fetch_seat_signed_in(app).await?;
    // Signed in: make the app's own key for next time.
    if crate::seatapi::key(app).is_none() {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(e) = crate::seatapi::ensure_key(&app).await {
                log::info!("SeAT: no app key yet ({e})");
            }
        });
    }
    Ok(data)
}

async fn fetch_seat_signed_in(app: &AppHandle) -> Result<SeatData, String> {
    let (cookies, _) = seat_session(app)?;
    let response = crate::http_client()
        .get(format!("{}/devilsrage/launch-groups.json", crate::SEAT_URL))
        .header("Accept", "application/json")
        .header("Cookie", cookies)
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("SeAT answered {} (sign in to SeAT in the app again?)", response.status()));
    }
    response.json::<SeatData>().await.map_err(|_| "SeAT didn't send launch groups (signed out? open Your accounts once)".to_string())
}

/// Read your accounts and launch groups from SeAT now.
#[tauri::command]
pub async fn seat_refresh(app: AppHandle) -> Result<String, String> {
    // 6 Dec: in Peepshow (no SeAT sign-in of its own) the Devils app reads Your accounts for it.
    if crate::clienttools::on() {
        if !crate::clienttools::held(crate::clienttools::APP_LOCK) {
            return Err("reading Your accounts goes through the Devils app: open it, then refresh".into());
        }
        crate::mailbox::send(crate::mailbox::To::App, serde_json::json!({ "do": "seat-refresh" }));
        return Ok("Asked the Devils app to read Your accounts (a few seconds).".into());
    }
    // 7 Dec: what changed on this PC goes to SeAT first, then SeAT's copy comes back.
    let sent = if crate::youraccounts::pending() { Some(crate::groupsetup::push_your_accounts(&app).await) } else { None };
    let data = fetch_seat(&app).await?;
    store_seat(&app, &data)?;
    // Omega and PLEX this PC's launcher shows (the allowlist), with the app's key.
    if crate::seatapi::key(&app).is_some() {
        if let Err(e) = crate::seatapi::send_accounts_info(&app).await {
            log::info!("SeAT: Omega / PLEX not sent ({e})");
        }
    }
    let note = match sent {
        Some(Ok(n)) if n > 0 => format!(" {n} change(s) from this PC sent first."),
        Some(Err(e)) => format!(" This PC's changes not sent yet ({e})."),
        _ => String::new(),
    };
    Ok(format!("{} accounts, {} launch groups from Your accounts.{note}", data.accounts.len(), data.groups.len()))
}

/// Bring this PC's groups (e.g. from EVE-O Preview) into Your accounts, then read SeAT again.
#[tauri::command]
pub async fn seat_import_local(app: AppHandle) -> Result<String, String> {
    let groups = local_for_import(&app);
    if groups.is_empty() {
        return Err("No groups on this PC to bring in.".into());
    }
    let (cookies, xsrf) = crate::launch::seat_write_session(&app).await?;
    let response = crate::http_client()
        .post(format!("{}/devilsrage/launch-groups/import", crate::SEAT_URL))
        .header("Accept", "application/json")
        .header("Cookie", cookies)
        .header("X-XSRF-TOKEN", xsrf)
        .header("X-Requested-With", "XMLHttpRequest")
        .header("Referer", format!("{}/devilsrage/your-accounts", crate::SEAT_URL))
        .json(&serde_json::json!({ "groups": groups }))
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("SeAT answered {}", response.status()));
    }
    let report: serde_json::Value = response.json().await.unwrap_or_default();
    let data = fetch_seat(&app).await?;
    store_seat(&app, &data)?;
    retire_local(&app)?;
    let missing = report["missing"].as_array().map(|m| m.len()).unwrap_or(0);
    Ok(format!(
        "Brought in: {} new group(s), {} character(s) ticked{}.",
        report["made"].as_i64().unwrap_or(0),
        report["ticked"].as_i64().unwrap_or(0),
        if missing > 0 { format!(", {missing} not found in your accounts") } else { String::new() }
    ))
}

/// SeAT's accounts and groups with this PC's settings for each, for the Launch groups page.
#[tauri::command]
pub fn seat_launch_groups(app: AppHandle) -> serde_json::Value {
    let seat = load_seat(&app);
    let prefs = load_prefs(&app).groups;
    let groups: Vec<serde_json::Value> = seat
        .groups
        .iter()
        .map(|g| serde_json::json!({ "group": g, "prefs": prefs.get(&g.id.to_string()).cloned().unwrap_or_default() }))
        .collect();
    serde_json::json!({ "syncedAt": seat.synced_at, "accounts": seat.accounts, "groups": groups, "seat": crate::SEAT_URL })
}

/// Save this PC's settings for one SeAT group.
#[tauri::command]
pub fn save_seat_group_prefs(app: AppHandle, id: u64, prefs: GroupPrefs) -> Result<(), String> {
    let mut all = load_prefs(&app);
    let clean = GroupPrefs {
        forward_hotkey: prefs.forward_hotkey.filter(|h| !h.trim().is_empty()),
        backward_hotkey: prefs.backward_hotkey.filter(|h| !h.trim().is_empty()),
        skipped: prefs.skipped.into_iter().take(150).collect(),
        login_screens: prefs.login_screens,
        color: clean_color(prefs.color),
        remember_windows: prefs.remember_windows,
        hidden: prefs.hidden.into_iter().take(150).collect(),
        stack_pick: prefs.stack_pick.into_iter().take(150).collect(),
        stack_order: prefs.stack_order.into_iter().take(30).collect(),
        in_launcher: prefs.in_launcher,
        order: prefs.order.into_iter().take(150).collect(),
        login_forward_hotkey: prefs.login_forward_hotkey.filter(|h| !h.trim().is_empty()),
        login_backward_hotkey: prefs.login_backward_hotkey.filter(|h| !h.trim().is_empty()),
        launcher_profile: prefs.launcher_profile.map(|p| p.trim().chars().take(40).collect::<String>()).filter(|p| !p.is_empty()),
        account_order: prefs.account_order.into_iter().take(150).collect(),
        member_profiles: prefs.member_profiles.into_iter().map(|(k, v)| (k, v.trim().chars().take(40).collect::<String>())).filter(|(_, v)| !v.is_empty()).take(100).collect(),
    };
    crate::cycle::forget(&format!("seat-{id}"));
    all.groups.insert(id.to_string(), clean);
    write_json(config_file(&app, "seat-group-prefs.json").ok_or("no config folder")?, &all)?;
    #[cfg(desktop)]
    register_cycle_hotkeys(&app);
    crate::previews::refresh_modes(&app);
    Ok(())
}

fn has_hotkey(group: &Group) -> bool {
    [&group.forward_hotkey, &group.backward_hotkey, &group.login_forward_hotkey, &group.login_backward_hotkey].iter().any(|h| h.as_deref().is_some_and(|h| !h.trim().is_empty()))
}

/// Colors for stacks that haven't picked one: orange, green, blue, purple, cyan, pink.
const STACK_COLORS: [&str; 6] = ["#ff8c1a", "#3ccf4e", "#3d8bff", "#b36bff", "#20c8d8", "#ff5fa2"];

fn clean_color(color: Option<String>) -> Option<String> {
    color.filter(|c| c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|ch| ch.is_ascii_hexdigit()))
}

/// Patch 116: the stacks (groups with a pedal / hotkey), in the stack order (patch 120: set on the
/// Launch groups page; stacks not in it yet follow, as the page lists them).
pub fn stack_groups(app: &AppHandle) -> Vec<Group> {
    stack_groups_from(app, &all_groups(app))
}

fn stack_groups_from(app: &AppHandle, groups: &[Group]) -> Vec<Group> {
    let defs = load_stacks_with(app, groups);
    let placed = placed_now(app, &defs, groups);
    let facts = pedal_facts(app);
    defs.iter().enumerate().map(|(i, d)| stack_as_group(d, i, groups, &placed, &facts)).collect()
}

/// What decides a stack's order: whose clients are open, and each character's account (its place
/// in Your accounts' order).
#[derive(Default)]
struct PedalFacts {
    open: HashSet<String>,
    account: HashMap<String, usize>,
}

fn pedal_facts(app: &AppHandle) -> PedalFacts {
    let mut accounts = load_seat(app).accounts;
    accounts.sort_by_key(|a| nickname_key(&a.nickname));
    PedalFacts {
        open: crate::clipboard::open_clients().into_iter().map(|(name, _)| name).collect(),
        account: accounts.iter().enumerate().flat_map(|(i, a)| a.characters.iter().map(move |c| (c.name.clone(), i))).collect(),
    }
}

/// Which stack each character is in now: its launch groups' pick, then the squares clicked.
fn placed_now(app: &AppHandle, defs: &[StackDef], groups: &[Group]) -> HashMap<String, String> {
    let mut placed = place_in_stacks(defs, groups, &load_group_order(app));
    if defs.iter().any(|d| !d.joined.is_empty()) {
        let running: HashMap<String, String> = crate::clipboard::open_clients().into_iter().filter_map(|(n, h)| Some((n, crate::startline::known_profile_of_window(h).flatten()?))).collect();
        place_joined(&mut placed, defs, &running);
    }
    placed
}

/// A "name|profile" join counts while that character runs that profile (or it isn't known).
fn place_joined(placed: &mut HashMap<String, String>, defs: &[StackDef], running: &HashMap<String, String>) {
    for d in defs {
        for (name, profile) in d.joined.iter().filter_map(|j| j.split_once('|')) {
            if profile.is_empty() || running.get(name).is_none_or(|now| now.eq_ignore_ascii_case(profile)) {
                placed.insert(name.to_string(), d.id.clone());
            }
        }
    }
}

fn joined_as(entry: &str, name: &str) -> bool {
    entry.split_once('|').is_some_and(|(n, _)| n == name)
}

/// 7 Dec (Tsa): which stack each character cycles in. Its launch groups that joined stacks are
/// read in page order (higher wins); the first one decides: the character's pick in that group,
/// or the group's first stack. "" = none. Characters launched with another group's profile
/// aren't in this group here (all_groups), so how a client was launched decides first.
fn place_in_stacks(defs: &[StackDef], groups: &[Group], order: &[String]) -> HashMap<String, String> {
    let mut in_stacks: Vec<&Group> = groups.iter().filter(|g| defs.iter().any(|d| d.groups.contains(&g.id))).collect();
    in_stacks.sort_by_key(|g| order.iter().position(|o| *o == g.name || *o == g.id).unwrap_or(usize::MAX));
    let mut placed: HashMap<String, String> = HashMap::new();
    for g in in_stacks {
        let mut mine: Vec<&str> = defs.iter().filter(|d| d.groups.contains(&g.id)).map(|d| d.id.as_str()).collect();
        // 7 Dec: in the group's own order of its stacks (the first is its characters' default).
        mine.sort_by_key(|id| g.stack_order.iter().position(|s| s == id).unwrap_or(usize::MAX));
        for m in g.members.iter().filter(|m| !g.hidden.contains(m)) {
            if placed.contains_key(m) {
                continue;
            }
            let pick = match g.stack_pick.get(m) {
                Some(p) if p.is_empty() || mine.contains(&p.as_str()) => p.clone(),
                _ => mine.first().map(|s| s.to_string()).unwrap_or_default(),
            };
            placed.insert(m.clone(), pick);
        }
    }
    placed
}

/// The launch groups' order on the page (names), which decides ties between groups.
fn load_group_order(app: &AppHandle) -> Vec<String> {
    config_file(app, "group-order.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// 7 Dec (Tsa: "enough room for all of those launch groups, and more, on the home screen"): the
/// launch groups with a Launch button on Home, kept in a file both programs share (it was each
/// window's own storage, so ☆ Home pressed in Peepshow never reached the app's Home). None = never
/// set (Home then takes what the app's window had).
#[tauri::command]
pub fn home_launch(app: AppHandle) -> Option<Vec<String>> {
    config_file(&app, "home-launch.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok())
}

#[tauri::command]
pub fn set_home_launch(app: AppHandle, names: Vec<String>) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    let names: Vec<String> = names.into_iter().map(|n| n.trim().to_string()).filter(|n| !n.is_empty() && seen.insert(n.to_lowercase())).take(100).collect();
    write_json(config_file(&app, "home-launch.json").ok_or("no config folder")?, &names)
}

/// 7 Dec: the page reads its order from the shared file (both programs show the same order).
#[tauri::command]
pub fn group_order(app: AppHandle) -> Vec<String> {
    load_group_order(&app)
}

#[tauri::command]
pub fn save_group_order(app: AppHandle, names: Vec<String>) -> Result<(), String> {
    write_json(config_file(&app, "group-order.json").ok_or("no config folder")?, &names.into_iter().take(100).collect::<Vec<_>>())?;
    register_cycle_hotkeys(&app);
    crate::previews::refresh_modes(&app);
    Ok(())
}

/// 6 Dec (Tsa: "disconnect the Stacks from the in-game launch groups"): a stack is its own thing,
/// kept on this PC: a name, a colour, pedal keys and a window spot. Launch groups join it (all
/// their members, the ones launched with that group's profile), characters can be added straight,
/// and any member can be switched off in it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StackDef {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub forward_hotkey: Option<String>,
    #[serde(default)]
    pub backward_hotkey: Option<String>,
    #[serde(default)]
    pub remember_windows: bool,
    /// Launch groups that joined (their ids).
    #[serde(default)]
    pub groups: Vec<String>,
    /// Characters (or "Login N") added straight to the stack.
    #[serde(default)]
    pub members: Vec<String>,
    /// Switched off in this stack (not cycled).
    #[serde(default)]
    pub skipped: Vec<String>,
    /// Taken out of this stack altogether.
    #[serde(default)]
    pub hidden: Vec<String>,
    /// Before 29 Dec: the cycle order. Not used any more (see `stack_as_group`).
    #[serde(default)]
    pub order: Vec<String>,
    /// 7 Dec (Tsa: remove squares from the previews): no square for this stack on the previews.
    #[serde(default)]
    pub off_previews: bool,
    /// 24 Dec (Tsa: Marsella's DPS square wouldn't light): characters put in from their preview's
    /// square, "name|profile" (the profile they ran then). They win over their launch groups.
    #[serde(default)]
    pub joined: Vec<String>,
}

fn stacks_file(app: &AppHandle) -> Option<PathBuf> {
    config_file(app, "stacks.json")
}

/// The stacks, made once from the old pedal-key groups the first time (see `migrate_stacks`).
pub fn load_stacks(app: &AppHandle) -> Vec<StackDef> {
    load_stacks_with(app, &all_groups(app))
}

fn load_stacks_with(app: &AppHandle, groups: &[Group]) -> Vec<StackDef> {
    let Some(path) = stacks_file(app) else { return Vec::new() };
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => migrate_stacks(app, groups),
    }
}

/// First run of 6 Dec's stacks: every group with pedal keys becomes a stack (SeAT groups join
/// it; this PC's own groups, EVE-O Preview's imports, hand over their members and go). A copy of
/// the old files stays next to them.
fn migrate_stacks(app: &AppHandle, groups: &[Group]) -> Vec<StackDef> {
    let order = load_stack_order(app);
    let mut old: Vec<&Group> = groups.iter().filter(|g| [&g.forward_hotkey, &g.backward_hotkey].iter().any(|h| h.as_deref().is_some_and(|h| !h.trim().is_empty()))).collect();
    old.sort_by_key(|g| order.iter().position(|id| *id == g.id).unwrap_or(usize::MAX));
    let stacks: Vec<StackDef> = old.iter().map(|g| stack_from_group(g)).collect();
    // 6 Dec: done on the side: the caller may hold the hotkey or window locks (Peepshow hung at
    // start-up when this ran inside the hotkey setup).
    {
        let app = app.clone();
        let ids: Vec<String> = old.iter().map(|g| g.id.clone()).collect();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            for id in ids {
                crate::clientwindows::rename_stack(&app, &id, &format!("stack-{id}"));
            }
            register_cycle_hotkeys(&app);
        });
    }
    for name in ["launch-groups.json", "seat-group-prefs.json"] {
        if let Some(from) = config_file(app, name) {
            let _ = std::fs::copy(&from, from.with_extension("before-stacks.json"));
        }
    }
    if let Some(path) = stacks_file(app) {
        let _ = write_json(path, &stacks);
    }
    // This PC's own groups were only ever pedal cycles: their members now live in the stack.
    let mut local = load(app).groups;
    let before = local.len();
    local.retain(|g| !old.iter().any(|o| o.id == g.id) || [&g.login_forward_hotkey, &g.login_backward_hotkey].iter().any(|h| h.as_deref().is_some_and(|h| !h.trim().is_empty())));
    for g in local.iter_mut().filter(|g| old.iter().any(|o| o.id == g.id)) {
        g.forward_hotkey = None;
        g.backward_hotkey = None;
    }
    if local.len() != before || old.iter().any(|o| !o.id.starts_with("seat-")) {
        // Written straight (save_launch_groups re-registers the hotkeys, which may be what's
        // asking for the stacks right now).
        if let Some(path) = store_path(app) {
            let _ = write_json(path, &Groups { groups: local });
        }
    }
    log::info!("stacks: made {} stack(s) from the old pedal-key groups", stacks.len());
    stacks
}

/// One old pedal-key group as a stack.
fn stack_from_group(g: &Group) -> StackDef {
    let seat = g.id.starts_with("seat-");
    StackDef {
        id: format!("stack-{}", g.id),
        name: g.name.clone(),
        color: g.color.clone(),
        forward_hotkey: g.forward_hotkey.clone(),
        backward_hotkey: g.backward_hotkey.clone(),
        remember_windows: g.remember_windows,
        groups: if seat { vec![g.id.clone()] } else { Vec::new() },
        members: if seat { Vec::new() } else { g.members.clone() },
        skipped: g.skipped.clone(),
        hidden: g.hidden.clone(),
        order: Vec::new(),
        off_previews: false,
        joined: Vec::new(),
    }
}

/// Adds a character to a stack's order: at the end, or (`by_account`) before the first one whose
/// account comes after its own.
fn slot_in(members: &mut Vec<String>, name: &str, by_account: bool, account: &HashMap<String, usize>) {
    let at = account.get(name).filter(|_| by_account).and_then(|mine| members.iter().position(|m| account.get(m).is_some_and(|theirs| theirs > mine)));
    members.insert(at.unwrap_or(members.len()), name.to_string());
}

/// A stack as the cycling code's `Group`: its own members, then its launch groups' members.
///
/// 29 Dec (Tsa: "my pedal order is off somehow"): by account number, as the previews are stacked.
/// Only when the launch group that's running (the most of its clients open, else the smaller one)
/// has rows someone dragged does that group keep its own order, with the others slotted in.
/// Ticking a square used to put its character first and freeze the whole list like that: ticked
/// from top to bottom, the pedal went backwards. What older versions saved in `order` is ignored.
fn stack_as_group(d: &StackDef, index: usize, groups: &[Group], placed: &HashMap<String, String>, facts: &PedalFacts) -> Group {
    // 7 Dec (Tsa: "get rid of all the characters in the Stacks"): a stack's characters come from
    // its launch groups only: the ones placed in it (place_in_stacks).
    let mut members: Vec<String> = Vec::new();
    let mut mine: Vec<&Group> = d.groups.iter().filter_map(|gid| groups.iter().find(|g| g.id == *gid)).collect();
    mine.sort_by_key(|g| (std::cmp::Reverse(g.members.iter().filter(|m| facts.open.contains(*m)).count()), g.members.len()));
    if facts.open.is_empty() {
        mine.sort_by_key(|g| d.groups.iter().position(|id| *id == g.id));
    }
    for (i, g) in mine.into_iter().enumerate() {
        for m in g.members.iter().filter(|m| placed.get(*m).is_some_and(|p| *p == d.id)) {
            if !members.contains(m) {
                slot_in(&mut members, m, i > 0 || !g.dragged, &facts.account);
            }
        }
    }
    // And who was put in from their preview's square.
    for (m, _) in d.joined.iter().filter_map(|j| j.split_once('|')) {
        if placed.get(m).is_some_and(|p| *p == d.id) && !members.iter().any(|x| x == m) {
            slot_in(&mut members, m, true, &facts.account);
        }
    }
    Group {
        id: d.id.clone(),
        name: d.name.clone(),
        members,
        skipped: d.skipped.clone(),
        forward_hotkey: d.forward_hotkey.clone(),
        backward_hotkey: d.backward_hotkey.clone(),
        color: Some(d.color.clone().unwrap_or_else(|| STACK_COLORS[index % STACK_COLORS.len()].to_string())),
        remember_windows: d.remember_windows,
        hidden: d.hidden.clone(),
        ..Default::default()
    }
}

/// 7 Dec (Tsa: "grab the square and re-arrange", per character, the same in every group while
/// on the same profile): each character's order of the stack squares, "name|profile" -> stack
/// ids (first = furthest right on its preview).
fn square_orders(app: &AppHandle) -> std::collections::BTreeMap<String, Vec<String>> {
    config_file(app, "square-order.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn square_order_of(app: &AppHandle, name: &str, profile: &str) -> Vec<String> {
    let all = square_orders(app);
    all.get(&format!("{name}|{profile}")).or_else(|| all.get(&format!("{name}|"))).cloned().unwrap_or_default()
}

/// 7 Dec (Tsa: "for Tsawind I want the green and red, but not the – or blue"): squares a
/// character doesn't show, "name|profile" -> stack ids (and "none" for the pill's "–").
fn square_hides(app: &AppHandle) -> std::collections::BTreeMap<String, Vec<String>> {
    config_file(app, "square-hide.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

#[tauri::command]
pub fn square_hide_get(app: AppHandle) -> std::collections::BTreeMap<String, Vec<String>> {
    square_hides(&app)
}

#[tauri::command]
pub fn square_hide_save(app: AppHandle, name: String, profile: String, ids: Vec<String>) -> Result<(), String> {
    let mut all = square_hides(&app);
    let key = format!("{name}|{profile}");
    if ids.is_empty() {
        all.remove(&key);
    } else {
        all.insert(key, ids.into_iter().take(30).collect());
    }
    write_json(config_file(&app, "square-hide.json").ok_or("no config folder")?, &all)?;
    crate::previews::refresh_modes(&app);
    Ok(())
}

#[tauri::command]
pub fn square_order_get(app: AppHandle) -> std::collections::BTreeMap<String, Vec<String>> {
    square_orders(&app)
}

#[tauri::command]
pub fn square_order_save(app: AppHandle, name: String, profile: String, ids: Vec<String>) -> Result<(), String> {
    let mut all = square_orders(&app);
    all.insert(format!("{name}|{profile}"), ids.into_iter().take(30).collect());
    write_json(config_file(&app, "square-order.json").ok_or("no config folder")?, &all)?;
    crate::previews::refresh_modes(&app);
    Ok(())
}

/// 7 Dec (Tsa: "simplify the login windows to have one option for cycling next and previous"):
/// one pair of keys for every login screen, on this PC.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LoginKeys {
    #[serde(default)]
    pub forward: Option<String>,
    #[serde(default)]
    pub backward: Option<String>,
}

/// The login keys; the first time, a launch group's login keys if one had them.
pub fn login_keys(app: &AppHandle, groups: &[Group]) -> LoginKeys {
    if let Some(keys) = config_file(app, "login-keys.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()) {
        return keys;
    }
    let set = |h: &Option<String>| h.clone().filter(|h| !h.trim().is_empty());
    groups.iter().find(|g| set(&g.login_forward_hotkey).is_some() || set(&g.login_backward_hotkey).is_some()).map(|g| LoginKeys { forward: set(&g.login_forward_hotkey), backward: set(&g.login_backward_hotkey) }).unwrap_or_default()
}

#[tauri::command]
pub fn login_keys_get(app: AppHandle) -> LoginKeys {
    login_keys(&app, &all_groups(&app))
}

#[tauri::command]
pub fn login_keys_save(app: AppHandle, keys: LoginKeys) -> Result<(), String> {
    let clean = LoginKeys { forward: keys.forward.filter(|h| !h.trim().is_empty()), backward: keys.backward.filter(|h| !h.trim().is_empty()) };
    write_json(config_file(&app, "login-keys.json").ok_or("no config folder")?, &clean)?;
    register_cycle_hotkeys(&app);
    Ok(())
}

/// The New launch group wizard's pedal keys: the group joins the stack on those keys, or a new
/// stack named after it is made.
pub fn join_stack_by_keys(app: &AppHandle, group_id: &str, name: &str, forward: Option<String>, backward: Option<String>) -> Result<(), String> {
    let forward = forward.filter(|h| !h.trim().is_empty());
    let backward = backward.filter(|h| !h.trim().is_empty());
    if forward.is_none() && backward.is_none() {
        return Ok(());
    }
    let mut stacks = load_stacks(app);
    let same = |h: &Option<String>, k: &Option<String>| h.is_some() && h.as_deref().map(str::to_ascii_uppercase) == k.as_deref().map(str::to_ascii_uppercase);
    if let Some(d) = stacks.iter_mut().find(|d| same(&forward, &d.forward_hotkey) || same(&backward, &d.backward_hotkey)) {
        if !d.groups.iter().any(|g| g == group_id) {
            d.groups.push(group_id.to_string());
        }
    } else {
        stacks.push(StackDef { id: format!("stack-{group_id}"), name: name.to_string(), forward_hotkey: forward, backward_hotkey: backward, groups: vec![group_id.to_string()], ..Default::default() });
    }
    save_stacks(app, &stacks)
}

/// EVE-O Preview's cycle groups, imported as stacks (replacing earlier imports of the same number).
pub fn import_stacks(app: &AppHandle, imported: Vec<StackDef>) -> Result<(), String> {
    let mut stacks = load_stacks(app);
    for d in imported {
        stacks.retain(|s| s.id != d.id);
        stacks.push(d);
    }
    save_stacks(app, &stacks)
}

fn save_stacks(app: &AppHandle, stacks: &[StackDef]) -> Result<(), String> {
    write_json(stacks_file(app).ok_or("no config folder")?, &stacks.iter().take(30).cloned().collect::<Vec<_>>())?;
    register_cycle_hotkeys(app);
    crate::previews::refresh_modes(app);
    Ok(())
}

/// The Stacks section of the Launch groups page: each stack as saved, plus who's in it now.
#[tauri::command]
pub fn stacks_get(app: AppHandle) -> Vec<serde_json::Value> {
    let groups = all_groups(&app);
    let defs = load_stacks_with(&app, &groups);
    let placed = placed_now(&app, &defs, &groups);
    let facts = pedal_facts(&app);
    defs.iter()
        .enumerate()
        .map(|(i, d)| {
            let g = stack_as_group(d, i, &groups, &placed, &facts);
            let mut v = serde_json::to_value(d).unwrap_or_default();
            v["color"] = serde_json::json!(g.color);
            v["now"] = serde_json::json!(g.members);
            v
        })
        .collect()
}

/// Save the stacks (the page sends the whole list).
#[tauri::command]
pub fn stacks_save(app: AppHandle, stacks: Vec<StackDef>) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    let cleaned: Vec<StackDef> = stacks
        .into_iter()
        .filter(|d| !d.id.trim().is_empty() && seen.insert(d.id.clone()))
        .map(|d| StackDef {
            name: d.name.trim().chars().take(40).collect(),
            color: clean_color(d.color),
            forward_hotkey: d.forward_hotkey.filter(|h| !h.trim().is_empty()),
            backward_hotkey: d.backward_hotkey.filter(|h| !h.trim().is_empty()),
            members: d.members.into_iter().take(150).collect(),
            skipped: d.skipped.into_iter().take(150).collect(),
            hidden: d.hidden.into_iter().take(150).collect(),
            order: d.order.into_iter().take(150).collect(),
            groups: d.groups.into_iter().take(30).collect(),
            joined: d.joined.into_iter().take(150).collect(),
            ..d
        })
        .collect();
    save_stacks(&app, &cleaned)
}

fn load_stack_order(app: &AppHandle) -> Vec<String> {
    config_file(app, "stack-order.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Patch 120: the stacks in order (first = the square furthest right on the previews).
#[tauri::command]
pub fn stack_order(app: AppHandle) -> Vec<serde_json::Value> {
    stack_groups(&app)
        .iter()
        .enumerate()
        .map(|(i, g)| serde_json::json!({ "id": g.id, "name": g.name, "color": g.color.clone().unwrap_or_else(|| STACK_COLORS[i % STACK_COLORS.len()].to_string()) }))
        .collect()
}

/// Patch 120: save the stack order (the page's ▲ ▼).
#[tauri::command]
pub fn save_stack_order(app: AppHandle, ids: Vec<String>) -> Result<(), String> {
    // 6 Dec: the stacks' own list is the order.
    let mut stacks = load_stacks(&app);
    stacks.sort_by_key(|d| ids.iter().position(|id| *id == d.id).unwrap_or(usize::MAX));
    write_json(stacks_file(&app).ok_or("no config folder")?, &stacks)?;
    crate::previews::refresh_modes(&app);
    Ok(())
}

/// The settings profile a character's open client is running ("" when not open or unknown).
fn running_profile(name: &str) -> String {
    crate::clipboard::open_clients().into_iter().find(|(n, _)| n == name).and_then(|(_, h)| crate::startline::known_profile_of_window(h).flatten()).unwrap_or_default()
}

/// 7 Dec (Tsa: Luigi showed all 3 squares: "shouldn't they all be turned off by default?"):
/// squares a character shows although none of its launch groups joined that stack, from its
/// preview's right-click menu. "name|profile" -> stack ids.
fn square_shows(app: &AppHandle) -> std::collections::BTreeMap<String, Vec<String>> {
    config_file(app, "square-show.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Every stack for this character's preview, in its square order, with its state ("on" cycled,
/// "off" switched off in it, "out" not in it) and whether its square shows. A square shows when
/// one of the character's launch groups joined that stack or it's in the stack now, unless
/// removed for it (right-click on the page, or its preview's menu); others only when added
/// from its preview's menu. Stacks with "Square on the previews" off never show.
fn squares_of(app: &AppHandle, name: &str) -> Vec<(serde_json::Value, bool)> {
    let defs = load_stacks(app);
    let hidden_squares: Vec<String> = defs.iter().filter(|d| d.off_previews).map(|d| d.id.clone()).collect();
    let profile = running_profile(name);
    let groups = all_groups(app);
    let mut mine = square_order_of(app, name, &profile);
    if mine.is_empty() {
        // 7 Dec (Tsa): else the order of the Stacks pills in its launch group (the highest on the
        // page that has it and an order).
        let page = load_group_order(app);
        let mut its: Vec<&Group> = groups.iter().filter(|g| !g.stack_order.is_empty() && g.members.iter().any(|m| m == name) && !g.hidden.iter().any(|h| h == name)).collect();
        its.sort_by_key(|g| page.iter().position(|o| *o == g.name || *o == g.id).unwrap_or(usize::MAX));
        mine = its.first().map(|g| g.stack_order.clone()).unwrap_or_default();
    }
    let key = format!("{name}|{profile}");
    let hidden_here: Vec<String> = square_hides(app).get(&key).cloned().unwrap_or_default();
    let shown_here: Vec<String> = square_shows(app).get(&key).cloned().unwrap_or_default();
    // Stacks its launch groups joined (the groups it's in with the profile it's running).
    let its_groups: Vec<&str> = groups.iter().filter(|g| g.members.iter().any(|m| m == name) && !g.hidden.iter().any(|h| h == name)).map(|g| g.id.as_str()).collect();
    let mut stacks: Vec<(usize, Group)> = stack_groups_from(app, &groups).into_iter().enumerate().collect();
    if !mine.is_empty() {
        stacks.sort_by_key(|(i, g)| (mine.iter().position(|id| *id == g.id).unwrap_or(usize::MAX), *i));
    }
    stacks
        .iter()
        .filter(|(_, g)| !hidden_squares.contains(&g.id))
        .map(|(i, g)| {
            let state = if !g.members.iter().any(|m| m == name) || g.hidden.iter().any(|h| h == name) {
                "out"
            } else if g.skipped.iter().any(|s| s == name) {
                "off"
            } else {
                "on"
            };
            let natural = state != "out" || defs.iter().any(|d| d.id == g.id && d.groups.iter().any(|gid| its_groups.contains(&gid.as_str())));
            let shown = shown_here.contains(&g.id) || (natural && !hidden_here.contains(&g.id));
            let square = serde_json::json!({
                "id": g.id,
                "name": g.name,
                "color": g.color.clone().unwrap_or_else(|| STACK_COLORS[i % STACK_COLORS.len()].to_string()),
                "remember": g.remember_windows,
                "state": state,
                "shown": shown,
            });
            (square, shown)
        })
        .collect()
}

/// Where this character stands in each stack whose square shows on its preview.
pub fn stacks_for(app: &AppHandle, name: &str) -> Vec<serde_json::Value> {
    squares_of(app, name).into_iter().filter(|(_, shown)| *shown).map(|(s, _)| s).collect()
}

/// Every stack's square for a preview's right-click menu, shown or not.
#[tauri::command]
pub fn preview_squares(app: AppHandle, name: String) -> Vec<serde_json::Value> {
    if crate::clipboard::is_login_label(&name) {
        return Vec::new();
    }
    squares_of(&app, &name).into_iter().map(|(s, _)| s).collect()
}

/// Show or remove one stack's square on a character's preview (for the profile it's running).
#[tauri::command]
pub fn set_square_shown(app: AppHandle, name: String, id: String, shown: bool) -> Result<(), String> {
    let key = format!("{name}|{}", running_profile(&name));
    let mut hides = square_hides(&app);
    let mut shows = square_shows(&app);
    let mut h: Vec<String> = hides.remove(&key).unwrap_or_default();
    let mut s: Vec<String> = shows.remove(&key).unwrap_or_default();
    h.retain(|x| *x != id);
    s.retain(|x| *x != id);
    if shown {
        s.push(id);
    } else {
        h.push(id);
    }
    if !h.is_empty() {
        hides.insert(key.clone(), h.into_iter().take(30).collect());
    }
    if !s.is_empty() {
        shows.insert(key, s.into_iter().take(30).collect());
    }
    write_json(config_file(&app, "square-hide.json").ok_or("no config folder")?, &hides)?;
    write_json(config_file(&app, "square-show.json").ok_or("no config folder")?, &shows)?;
    crate::previews::refresh_modes(&app);
    Ok(())
}

/// Patch 116: a preview's square for one stack. On: the character joins it (switched back on,
/// or added at the end of its list); off: switched off in it. With the stack's "remember window
/// locations", its EVE window moves into the stack's spot and back out (clientwindows.rs).
pub fn set_stack_member(app: &AppHandle, group_id: &str, name: &str, on: bool) -> Result<(), String> {
    let group = stack_groups(app).into_iter().find(|g| g.id == group_id).ok_or("That stack is gone")?;
    let mut stacks = load_stacks(app);
    let natural = group.members.iter().any(|m| m == name);
    if on && !natural {
        // Out of any other stack it was put in by its square.
        for other in stacks.iter_mut() {
            other.joined.retain(|j| !joined_as(j, name));
        }
    }
    let d = stacks.iter_mut().find(|d| d.id == group_id).ok_or("That stack is gone")?;
    d.skipped.retain(|s| s != name);
    if on {
        // 7 Dec (Tsa: "when I check the red square, Tsawind moves to the bottom left, on top of the
        // stack of DPS"): it joins (straight, when no launch group put it there); its window moves to the stack's spot and comes to the front.
        d.hidden.retain(|s| s != name);
        if !natural {
            d.joined.push(format!("{name}|{}", running_profile(name)));
        }
        d.order.clear();
    } else if d.joined.iter().any(|j| joined_as(j, name)) {
        // Joined from its preview: unticking takes it out again (its window goes home).
        d.joined.retain(|j| !joined_as(j, name));
    } else {
        d.skipped.push(name.to_string());
    }
    write_json(stacks_file(app).ok_or("no config folder")?, &stacks)?;
    // Stacks it's still cycled in that move windows (for where its window goes on leaving).
    let still_on: Vec<String> = stack_groups(app)
        .into_iter()
        .filter(|g| g.id != group_id && g.remember_windows && g.members.iter().any(|m| m == name) && !g.skipped.iter().any(|s| s == name) && !g.hidden.iter().any(|s| s == name))
        .map(|g| g.id)
        .collect();
    crate::clientwindows::stack_changed(app, name, group_id, on, group.remember_windows, &still_on);
    // 6 Dec (Tsa: "should only be able to be in one stack at the same time"): switching a client
    // on in one stack switches it off in every other stack it's cycled in.
    if on {
        let others: Vec<String> = stack_groups(app)
            .into_iter()
            .filter(|g| g.id != group_id && g.members.iter().any(|m| m == name) && !g.skipped.iter().any(|s| s == name) && !g.hidden.iter().any(|s| s == name))
            .map(|g| g.id)
            .collect();
        for other in others {
            if let Err(err) = set_stack_member(app, &other, name, false) {
                log::warn!("stacks: couldn't take {name} out of {other}: {err}");
            }
        }
        // On top of the stack: in front, so the pedal goes on from it.
        crate::clientkeys::bring(app, name);
    }
    Ok(())
}

/// Every group (SeAT's and this PC's), e.g. for Client settings' "tick a launch group".
#[tauri::command]
pub fn all_launch_groups(app: AppHandle) -> Vec<Group> {
    all_groups(&app)
}

/// Characters to build groups from: the EVE clients open now (so you pick who you actually run).
#[tauri::command]
pub fn launch_known_characters() -> Vec<String> {
    crate::clipboard::open_eve_windows().into_iter().map(|(name, _)| name).collect()
}

/// Live state for the launch-groups page: which characters are open, how many clients sit at
/// the login screen, and which client is in front.
#[tauri::command]
pub fn launch_status() -> serde_json::Value {
    serde_json::json!({
        "open": crate::clipboard::open_eve_windows().into_iter().map(|(name, _)| name).collect::<Vec<_>>(),
        "logins": crate::clipboard::open_login_windows().len(),
        "active": last_in_front(),
    })
}

/// The EVE client in front, or the last one that was (this page is in front while you look at it).
fn last_in_front() -> Option<String> {
    static LAST: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if let Some(front) = crate::clipboard::foreground_client() {
        *last = Some(front);
    }
    last.clone()
}

/// The official EVE launcher's exe: the saved path, else the usual install spots.
fn find_launcher(app: &AppHandle) -> Option<PathBuf> {
    if let Some(saved) = crate::settings::load(app).launcher_path {
        let p = PathBuf::from(saved);
        if p.is_file() {
            return Some(p);
        }
    }
    let local = std::env::var("LOCALAPPDATA").ok().map(PathBuf::from);
    let candidates = [
        local.as_ref().map(|d| d.join(r"eve-online\eve-online.exe")),
        local.as_ref().map(|d| d.join(r"Programs\eve-online\eve-online.exe")),
        Some(PathBuf::from(r"C:\Program Files\EVE\eve-online.exe")),
        Some(PathBuf::from(r"C:\Program Files (x86)\EVE\eve-online.exe")),
    ];
    candidates.into_iter().flatten().find(|p| p.is_file())
}

/// Option A: open the official EVE launcher (it signs in and launches). The group is for your
/// reference — click its clients in the launcher. Returns the exe used.
#[tauri::command]
pub fn open_launcher(app: AppHandle) -> Result<String, String> {
    let exe = find_launcher(&app).ok_or_else(|| {
        "Couldn't find the EVE launcher. Set its path in Settings (point to eve-online.exe).".to_string()
    })?;
    Command::new(&exe)
        .spawn()
        .map_err(|e| format!("couldn't start the launcher: {e}"))?;
    log::info!("opened the EVE launcher: {}", exe.display());
    Ok(exe.display().to_string())
}

/// Whether we can find the launcher (so the UI can nudge you to set the path).
#[tauri::command]
pub fn launcher_ready(app: AppHandle) -> bool {
    find_launcher(&app).is_some()
}

/// Patch 63b: the foot-pedal / hotkey cycling. Registers every group's cycle hotkeys as global
/// shortcuts; when one fires, brings the next open client in that group to the front.
#[cfg(desktop)]
mod hotkeys {
    use super::{all_groups, Group};
    use std::collections::HashSet;
    use std::str::FromStr;
    use std::sync::Mutex;
    use tauri::AppHandle;
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

    /// Each registered shortcut -> (binding, forward?). A binding is a group id, "logins:<group id>"
    /// (its login screens) or "client:<name>". 30 Nov: one key may drive several groups.
    static BOUND: Mutex<Vec<(Shortcut, String, bool)>> = Mutex::new(Vec::new());
    /// The binding a shared key went to last (it keeps going there while you're on its clients).
    static LAST: Mutex<Option<String>> = Mutex::new(None);

    /// 29 Dec (Tsa: "pedal feels a little squishy", RAM and CPU full): who is in which group and
    /// stack, in what order, worked out ahead. A press used to read and work through every group,
    /// stack, account and launcher file (some twice) before it switched; now that happens only
    /// after a client opened or closed or one of those files changed, and Peepshow does it before
    /// the next press (see `keep_ready`).
    struct Plan {
        clients: Vec<(String, isize)>,
        files: Vec<Option<(std::time::SystemTime, u64)>>,
        /// Every client's start-up line had been read (its profile decides its group).
        complete: bool,
        made: std::time::Instant,
        groups: Vec<Group>,
        stack_ids: Vec<String>,
    }

    static PLAN: Mutex<Option<std::sync::Arc<Plan>>> = Mutex::new(None);
    const PLAN_FOR: std::time::Duration = std::time::Duration::from_secs(60);

    impl Plan {
        fn fits(&self, clients: &[(String, isize)], files: &[Option<(std::time::SystemTime, u64)>], at_most: std::time::Duration) -> bool {
            let age = self.made.elapsed();
            self.clients == clients && self.files == files && age < at_most && (self.complete || age < std::time::Duration::from_secs(1))
        }
    }

    fn plan(app: &AppHandle, clients: &[(String, isize)], at_most: std::time::Duration) -> std::sync::Arc<Plan> {
        // Windows lists them front to back, so every switch changes the order: compared by name.
        let mut clients = clients.to_vec();
        clients.sort_unstable();
        let files = crate::shared::group_file_stamps(app);
        let ready = PLAN.lock().unwrap().clone();
        if let Some(ready) = ready.filter(|p| p.fits(&clients, &files, at_most)) {
            return ready;
        }
        // 6 Dec: the stacks (pedal keys) and the launch groups (login-screen keys).
        let mut groups = all_groups(app);
        let stack_ids: Vec<String> = super::load_stacks_with(app, &groups).into_iter().map(|d| d.id).collect();
        let stacks = super::stack_groups_from(app, &groups);
        groups.extend(stacks);
        // 7 Dec: every login screen, for the login keys.
        groups.push(Group { id: "all".into(), name: "Login screens".into(), members: vec![crate::cycle::LOGIN_SCREENS.to_string()], ..Default::default() });
        let complete = clients.iter().all(|(_, h)| crate::startline::known_profile_of_window(*h).is_some());
        let made = std::sync::Arc::new(Plan { clients, files, complete, made: std::time::Instant::now(), groups, stack_ids });
        *PLAN.lock().unwrap() = Some(made.clone());
        made
    }

    /// Worked out before the next press needs it (every 2 s; does nothing while it still fits).
    pub fn keep_ready(app: &AppHandle) {
        let clients = crate::clipboard::open_clients();
        if !clients.is_empty() && !BOUND.lock().unwrap().is_empty() {
            let _ = plan(app, &clients, PLAN_FOR / 2);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::time::Duration;

        #[test]
        fn the_plan_holds_until_a_client_or_a_file_changes() {
            let at = Some((std::time::SystemTime::UNIX_EPOCH, 5));
            let clients = vec![("A".to_string(), 1), ("B".to_string(), 2)];
            let plan = |complete, age| Plan { clients: clients.clone(), files: vec![at, None], complete, made: std::time::Instant::now().checked_sub(Duration::from_secs(age)).unwrap(), groups: vec![], stack_ids: vec![] };
            assert!(plan(true, 20).fits(&clients, &[at, None], PLAN_FOR));
            assert!(!plan(true, 20).fits(&clients[..1], &[at, None], PLAN_FOR));
            assert!(!plan(true, 20).fits(&clients, &[at, at], PLAN_FOR));
            assert!(!plan(true, 61).fits(&clients, &[at, None], PLAN_FOR));
            // A client whose profile isn't known yet: asked again soon.
            assert!(plan(false, 0).fits(&clients, &[at, None], PLAN_FOR) && !plan(false, 2).fits(&clients, &[at, None], PLAN_FOR));
        }
    }

    pub fn register(app: &AppHandle) {
        *PLAN.lock().unwrap() = None;
        let gs = app.global_shortcut();
        let _ = gs.unregister_all();
        let mut bound = BOUND.lock().unwrap();
        bound.clear();
        let mut registered: Vec<(String, Shortcut)> = Vec::new();
        let mut get = |hotkey: &str| -> Option<Shortcut> {
            let upper = hotkey.to_ascii_uppercase();
            if let Some((_, s)) = registered.iter().find(|(k, _)| *k == upper) {
                return Some(*s);
            }
            match Shortcut::from_str(hotkey) {
                Ok(shortcut) if gs.register(shortcut).is_ok() => {
                    registered.push((upper, shortcut));
                    Some(shortcut)
                }
                Ok(_) => {
                    log::warn!("couldn't register cycle hotkey {hotkey} (in use by another app?)");
                    None
                }
                Err(_) => {
                    log::warn!("cycle hotkey {hotkey} isn't a key we understand");
                    None
                }
            }
        };
        let mut group_keys: HashSet<String> = HashSet::new();
        // 6 Dec: pedal keys belong to the stacks; launch groups keep their login-screen keys.
        let groups = all_groups(app);
        let stacks = super::stack_groups_from(app, &groups);
        let pedal = stacks.iter().flat_map(|g| [(g.forward_hotkey.clone(), g.id.clone(), true), (g.backward_hotkey.clone(), g.id.clone(), false)]);
        // 7 Dec (Tsa): one pair of keys cycles every login screen.
        let keys = super::login_keys(app, &groups);
        let login = [(keys.forward, "logins:all".to_string(), true), (keys.backward, "logins:all".to_string(), false)].into_iter();
        for keys in [pedal.collect::<Vec<_>>(), login.collect::<Vec<_>>()] {
            let keys: Vec<(Option<&str>, String, bool)> = keys.iter().map(|(h, b, f)| (h.as_deref(), b.clone(), *f)).collect();
            for (hotkey, binding, forward) in keys {
                let Some(hotkey) = hotkey.filter(|h| !h.trim().is_empty()) else { continue };
                if let Some(shortcut) = get(hotkey) {
                    group_keys.insert(hotkey.to_ascii_uppercase());
                    bound.push((shortcut, binding, forward));
                }
            }
        }
        // 19 Dec: "Save replay" (replay.rs), held only while some client has an instant replay.
        let rp = crate::replay::prefs(app);
        if !rp.replay_clients.is_empty() && !rp.replay_key.trim().is_empty() {
            let upper = rp.replay_key.to_ascii_uppercase();
            if group_keys.contains(&upper) {
                log::warn!("the replay key {} is already a pedal / login key: not used for replays", rp.replay_key);
            } else if let Some(shortcut) = get(&rp.replay_key) {
                group_keys.insert(upper);
                bound.push((shortcut, "replay:save".to_string(), true));
            }
        }
        // 30 Nov: a key per client (Stream Deck / F13–F24): bound as "client:<name>"; a key a
        // group already uses stays the group's.
        let mut client_keys: HashSet<String> = HashSet::new();
        for ck in crate::clientkeys::load(app) {
            let upper = ck.key.to_ascii_uppercase();
            if group_keys.contains(&upper) || !client_keys.insert(upper) {
                log::warn!("client key {} is already used by a group or another client; {} skipped", ck.key, ck.client);
                continue;
            }
            if let Some(shortcut) = get(&ck.key) {
                bound.push((shortcut, format!("client:{}", ck.client), true));
            }
        }
        log::info!("cycle hotkeys registered: {} binding(s) on {} key(s)", bound.len(), registered.len());
    }

    /// A binding's cycle order: the group's members in use, its login screens only (a
    /// "logins:" binding), or its characters only when it has login keys of its own.
    fn order_of(group: &Group, logins_only: bool, logins: &[isize]) -> Vec<String> {
        let is_login = |m: &String| m == crate::cycle::LOGIN_SCREENS || super::login_number(m).is_some();
        let mut active: Vec<String> = group.members.iter().filter(|m| !group.skipped.contains(m) && !group.hidden.contains(m)).cloned().collect();
        let has_login_keys = [&group.login_forward_hotkey, &group.login_backward_hotkey].iter().any(|h| h.as_deref().is_some_and(|h| !h.trim().is_empty()));
        if logins_only {
            active.retain(is_login);
            if active.is_empty() {
                active.push(crate::cycle::LOGIN_SCREENS.to_string());
            }
        } else if has_login_keys && active.iter().any(|m| !is_login(m)) {
            active.retain(|m| !is_login(m));
        }
        crate::cycle::expand_login(&active, logins)
    }

    /// A registered cycle shortcut fired: advance that group and bring the next client forward.
    /// 30 Nov: with a key on several groups (or a group's login screens and another's pedal on
    /// one key), it goes to the one whose clients include the one in front: the one it went to
    /// last if that still does, else the first. Nothing of any of them in front: the last one.
    /// Returns the window it brought forward.
    pub fn fired(app: &AppHandle, shortcut: &Shortcut) -> Option<isize> {
        let hits: Vec<(String, bool)> = BOUND.lock().unwrap().iter().filter(|(s, _, _)| s == shortcut).map(|(_, id, fwd)| (id.clone(), *fwd)).collect();
        let (first, _) = hits.first()?;
        if first == "replay:save" {
            crate::replay::save_from_hotkey(app);
            return None;
        }
        if let Some(client) = first.strip_prefix("client:") {
            crate::clientkeys::bring(app, client);
            return None;
        }
        let started = std::time::Instant::now();
        // Every open client by name, login screens as "Login N" too (28 Nov).
        let clients = crate::clipboard::open_clients();
        let plan = plan(app, &clients, PLAN_FOR);
        let groups = &plan.groups;
        let number_of = |h: isize| clients.iter().find(|(_, c)| *c == h).and_then(|(n, _)| super::login_number(n)).unwrap_or(u32::MAX);
        let mut logins = crate::clipboard::open_login_windows();
        // 28 Nov: "Login screens" go Login 1, 2, 3… (they went by window age).
        logins.sort_by_key(|h| number_of(*h));
        let front = crate::clipboard::foreground_handle();
        let front_names: Vec<String> = [clients.iter().find(|(_, h)| *h == front).map(|(n, _)| n.clone()), logins.contains(&front).then(|| format!("login:{front}"))].into_iter().flatten().collect();
        let candidates: Vec<(String, bool, Group, Vec<String>)> = hits
            .iter()
            .filter_map(|(binding, forward)| {
                let (id, logins_only) = binding.strip_prefix("logins:").map_or((binding.as_str(), false), |g| (g, true));
                let group = groups.iter().find(|g| g.id == id)?.clone();
                let order = order_of(&group, logins_only, &logins);
                Some((binding.clone(), *forward, group, order))
            })
            .collect();
        let last = LAST.lock().unwrap().clone();
        // 7 Dec (Tsa: LOGI and HyDrA on F14, DPS F13 / F14 back: "as long as nobody is in LOGI or
        // HyDrA, F14 works for DPS, if someone joins them, F14 takes over"): a key shared by
        // several stacks goes to the highest one on the page with a client open (the login
        // screens' keys first, as they sit above the stacks); nothing open: the one used last.
        let open_in = |order: &[String]| order.iter().filter(|n| n.starts_with("login:") || clients.iter().any(|(c, _)| c == *n)).count();
        let stack_ids = &plan.stack_ids;
        let rank = |binding: &str| if binding.starts_with("logins:") { 0 } else { stack_ids.iter().position(|s| s == binding).map_or(usize::MAX, |i| i + 1) };
        let ranked: Vec<(usize, usize, bool)> = candidates.iter().map(|c| (rank(&c.0), open_in(&c.3), Some(&c.0) == last.as_ref())).collect();
        let chosen = super::shared_key_pick(&ranked).and_then(|i| candidates.get(i));
        let (group_id, forward, group, order) = chosen.cloned()?;
        log::info!("pedal: {} {} ({} open in it; front: {})", group.name, if forward { "next" } else { "back" }, open_in(&order), front_names.first().map_or("not a client", String::as_str));
        *LAST.lock().unwrap() = Some(group_id.clone());
        let mut open: HashSet<String> = clients.iter().map(|(name, _)| name.clone()).collect();
        open.extend(logins.iter().map(|h| format!("login:{h}")));
        // 28 Nov: a group of its own login screens lists them as "Login N": the one in front is
        // found by that name.
        let front_name = clients.iter().find(|(_, h)| *h == front).map(|(n, _)| n.clone()).filter(|n| order.contains(n));
        // 1 Dec (Tsa: "if anyone in a colored group isn't selected, it should always default back
        // to the top of the list"): another EVE client in front (Tsawind Gallente, not in this
        // stack) starts the stack over from the top; this app or a browser in front carries on.
        let other_client_in_front = front_name.is_none() && !logins.contains(&front) && clients.iter().any(|(n, h)| *h == front && !order.contains(n) && !n.starts_with("Login "));
        if other_client_in_front {
            crate::cycle::forget(&group_id);
        }
        let focused = if front_name.is_some() {
            front_name
        } else if other_client_in_front {
            None
        } else if logins.contains(&front) {
            Some(format!("login:{front}"))
        } else {
            clients.iter().find(|(_, h)| *h == front).map(|(n, _)| n.clone())
        };
        if let Some(next) = crate::cycle::advance(&group_id, &order, &open, focused.as_deref(), forward) {
            let handle_of = |name: &String| crate::cycle::login_handle(name).or_else(|| clients.iter().find(|(n, _)| n == name).map(|(_, h)| *h));
            // 28 Nov: wake the client before it comes forward (and keep the group awake while
            // you press through it), not on client power's next look.
            if let Some(target) = handle_of(&next) {
                let group: Vec<isize> = order.iter().filter_map(handle_of).collect();
                crate::clientpower::pedal(target, &group);
            }
            let target = handle_of(&next);
            if let Some(handle) = target {
                crate::capture::focus_handle(handle);
            }
            let took = started.elapsed().as_millis();
            crate::previews::push_active(app, Some(&next).filter(|n| !n.starts_with("login:")).map(String::as_str));
            log::info!("cycle {}: brought {next} forward in {took} ms{}", group.name, if took > 50 { " (slow switch)" } else { "" });
            return target;
        }
        None
    }

    /// 29 Dec: a key that goes through a stack or the login screens (not one client's own key,
    /// or Save replay): holding it can keep going.
    pub fn cycles(shortcut: &Shortcut) -> bool {
        BOUND.lock().unwrap().iter().any(|(s, id, _)| s == shortcut && id != "replay:save" && !id.starts_with("client:"))
    }
}

/// 7 Dec: which of the bindings on one key fires, from (rank on the page, clients open in it,
/// used last): the highest ranked with a client open; none open: the one used last, else the first.
#[cfg_attr(not(desktop), allow(dead_code))]
fn shared_key_pick(ranked: &[(usize, usize, bool)]) -> Option<usize> {
    let open = ranked.iter().enumerate().filter(|(_, r)| r.1 > 0).min_by_key(|(i, r)| (r.0, *i)).map(|(i, _)| i);
    open.or_else(|| ranked.iter().position(|r| r.2)).or_else(|| (!ranked.is_empty()).then_some(0))
}

#[cfg(desktop)]
pub fn register_cycle_hotkeys(app: &AppHandle) {
    // 22 Nov: Devil's Peepshow holds the keys when it runs (it reloads them when the app's group
    // files change); the app taking them too would steal the pedal from it.
    if crate::clienttools::peepshow_owns() {
        return;
    }
    hotkeys::register(app);
}

/// Let go of the cycle hotkeys while the editor records a new key (else the pedal never reaches it).
#[tauri::command]
pub fn pause_cycle_hotkeys(app: AppHandle) {
    if crate::clienttools::peepshow_owns() {
        crate::mailbox::send(crate::mailbox::To::Peepshow, serde_json::json!({ "do": "pause_hotkeys" }));
        return;
    }
    #[cfg(desktop)]
    {
        use tauri_plugin_global_shortcut::GlobalShortcutExt;
        let _ = app.global_shortcut().unregister_all();
    }
    #[cfg(not(desktop))]
    let _ = app;
}

/// Take the cycle hotkeys back after recording.
#[tauri::command]
pub fn resume_cycle_hotkeys(app: AppHandle) {
    if crate::clienttools::peepshow_owns() {
        crate::mailbox::send(crate::mailbox::To::Peepshow, serde_json::json!({ "do": "resume_hotkeys" }));
        return;
    }
    #[cfg(desktop)]
    register_cycle_hotkeys(&app);
    #[cfg(not(desktop))]
    let _ = app;
}

#[cfg(desktop)]
pub fn cycle_shortcut_fired(app: &AppHandle, shortcut: &tauri_plugin_global_shortcut::Shortcut) -> Option<isize> {
    hotkeys::fired(app, shortcut)
}

#[cfg(desktop)]
pub fn shortcut_cycles(shortcut: &tauri_plugin_global_shortcut::Shortcut) -> bool {
    hotkeys::cycles(shortcut)
}

/// The pedal's next press answered from memory (see `hotkeys::Plan`).
#[cfg(desktop)]
pub fn keep_pedal_ready(app: &AppHandle) {
    hotkeys::keep_ready(app);
}

pub fn hold_file(app: &AppHandle) -> Option<PathBuf> {
    config_file(app, "pedal-hold.json")
}

#[cfg(test)]
mod survey_tests {
    fn r(a: &str, c: &str, p: &str) -> super::LauncherRow {
        (a.into(), c.into(), p.into())
    }

    #[test]
    fn stack_membership_follows_the_running_profile() {
        use std::collections::HashMap;
        let running: HashMap<String, String> = [("Darkness Holder".to_string(), "PI2".to_string())].into_iter().collect();
        let own: HashMap<String, String> = [("Darkness Holder".to_string(), "2".to_string())].into_iter().collect();
        let pi2 = super::GroupPrefs { launcher_profile: Some("PI2".into()), ..Default::default() };
        let roll = super::GroupPrefs::default();
        assert!(super::profile_fits("Darkness Holder", &running, &pi2, &[], &own));
        assert!(!super::profile_fits("Darkness Holder", &running, &roll, &[], &own));
        assert!(super::profile_fits("Darkness Holder", &running, &roll, &[("Darkness Holder".into(), "PI2".into())], &own));
        assert!(super::profile_fits("Not Open", &running, &roll, &[], &own));
    }

    #[test]
    fn colour_groups_take_profiles_and_accounts() {
        let acct = |nick: &str, chars: &[&str]| super::SeatAccount { nickname: nick.into(), characters: chars.iter().map(|c| super::SeatCharacter { name: (*c).into(), ..Default::default() }).collect(), ..Default::default() };
        let accounts = vec![acct("Tsawind4", &["DeltaMechanic"]), acct("Tsawind2", &["WickedWrench", "Darkness Holder"]), acct("Tsawind", &["Tsawind Gallente"])];
        let g = super::Group { profiles: vec!["pi1".into(), "2".into()], accounts: vec!["tsawind4".into()], members: vec!["Listed".into()], ..Default::default() };
        let open = vec![("WickedWrench".to_string(), Some("PI1".to_string())), ("Tsawind Gallente".to_string(), Some("1".to_string())), ("Listed".to_string(), Some("2".to_string())), ("Nobody".to_string(), None)];
        assert_eq!(super::rule_members(&g, &accounts, &open), vec!["WickedWrench", "DeltaMechanic"]);
    }

    #[test]
    fn launcher_rows_compare_with_profiles() {
        let wanted = vec![r("tsawind3", "DeltaMechanicZz", "3"), r("tsawind5", "Feelyx", "5"), r("tsawind9", "", "DailyLogin")];
        let have = vec![r("Tsawind3", "deltamechaniczz", "3"), r("tsawind5", "Feelyx", "1"), r("tsawind2", "Darkness Holder", "2")];
        let out = super::compare_rows(&wanted, Some(&have));
        assert_eq!(out["missing"].as_array().unwrap().len(), 1);
        assert_eq!(out["missing"][0]["account"], "tsawind9");
        assert_eq!(out["extra"][0]["character"], "Darkness Holder");
        assert_eq!(out["profile"].as_array().unwrap().len(), 1);
        assert_eq!(out["profile"][0]["has"], "1");
        assert_eq!(out["profile"][0]["wants"], "5");
        assert_eq!(out["order"], false);
        let swapped = vec![r("tsawind5", "Feelyx", "5"), r("tsawind3", "DeltaMechanicZz", "3")];
        assert_eq!(super::compare_rows(&wanted, Some(&swapped))["order"], true);
        let mut logins = vec!["tsawind11".to_string(), "Tsawind2".into(), "tsawind9".into(), "tsawind".into()];
        logins.sort_by_key(|l| super::account_order(l));
        assert_eq!(logins, ["tsawind", "Tsawind2", "tsawind9", "tsawind11"]);
        let none = super::compare_rows(&wanted, None);
        assert_eq!(none["missing"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn accounts_not_in_your_accounts_are_never_sent() {
        let seat = super::SeatData {
            accounts: vec![
                super::SeatAccount { id: 1, nickname: "01".into(), launcher_user_id: Some(7001), ..Default::default() },
                super::SeatAccount { id: 2, nickname: "13".into(), profile: Some("13".into()), ..Default::default() },
            ],
            ..Default::default()
        };
        let row = |user: Option<u64>, number: Option<u32>| serde_json::json!({ "launcher_user_id": user, "number": number, "alpha": false, "plex": 5 });
        let kept = super::only_your_accounts(vec![row(Some(7001), None), row(Some(7999), Some(40)), row(None, Some(13)), row(None, None)], &seat);
        assert_eq!(kept, vec![row(Some(7001), None), row(None, Some(13))]);
    }

    #[test]
    fn omega_dates_and_plex_from_the_survey() {
        let survey = serde_json::json!({ "accounts": [
            { "account": "Tsawind2", "tabs": { "Clone State": { "tab": "Clone State Omega", "panel": ["50020:OMEGA STATUS EXPIRES ON:", "50020:2026-12-23"] }, "PLEX": { "tab": "PLEX 25", "panel": ["50020:YOUR PLEX BALANCE:", "50020:1,025"] } } },
            { "account": "tsawind12", "tabs": { "Clone State": { "tab": "Clone State Alpha", "panel": [] }, "PLEX": { "tab": "PLEX 0", "panel": ["50020:YOUR PLEX BALANCE:", "50020:0"] } } },
            { "account": "unknown", "tabs": {} }
        ]});
        let info = serde_json::json!({ "accounts": { "10979282": { "login": "Tsawind2" }, "11062964": { "login": "tsawind12" } } });
        let rows = super::launcher_status_rows(&survey, &info);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["launcher_user_id"], 10979282);
        assert_eq!(rows[0]["omega_until"], "2026-12-23");
        assert_eq!(rows[0]["plex"], 1025);
        assert_eq!(rows[1]["alpha"], true);
        assert!(rows[1]["omega_until"].is_null());
    }

    #[test]
    fn the_last_launcher_read_says_alpha_or_omega() {
        let survey = serde_json::json!({ "at": 50, "accounts": [
            { "account": "Tsawind2", "tabs": { "Clone State": { "tab": "Clone State Alpha" } } },
            { "account": "tsawind3", "tabs": { "Clone State": { "tab": "Clone State Omega" } } },
            { "account": "tsawind4", "tabs": {} }
        ]});
        assert_eq!(super::survey_tier(&survey, "tsawind2"), Some(("alpha", 50)));
        assert_eq!(super::survey_tier(&survey, "tsawind3"), Some(("omega", 50)));
        assert_eq!(super::survey_tier(&survey, "tsawind4"), None);
        assert_eq!(super::survey_tier(&survey, "nobody"), None);
    }

    #[test]
    fn launch_groups_from_the_survey() {
        let survey = serde_json::json!({
            "accounts": [{ "account": "tsawind13", "tabs": { "Account Settings": { "panel": ["50020:Choose Profile", "50003:[value=13]", "50004:Default[value=13]"] } } }],
            "manage_launch_groups": { "groups": [{ "name": "Daisy", "members": [
                { "account": "Tsawind2", "character": "Darkness Holder", "profile": "2" },
                { "account": "tsawind13", "character": "", "profile": "13" }
            ] }] }
        });
        let info = serde_json::json!({ "accounts": { "10979282": { "login": "Tsawind2" } } });
        let groups = super::launcher_group_rows(&survey, &info);
        assert_eq!(groups[0]["name"], "Daisy");
        assert_eq!(groups[0]["rows"][0]["launcher_user_id"], 10979282);
        assert_eq!(groups[0]["rows"][0]["character"], "Darkness Holder");
        assert!(groups[0]["rows"][1]["launcher_user_id"].is_null());
        assert_eq!(groups[0]["rows"][1]["number"], 13);
        assert!(groups[0]["rows"][1]["character"].is_null());
    }
}

#[cfg(test)]
mod order_tests {
    #[test]
    fn dragged_order_first_then_the_rest() {
        let members = vec!["A".to_string(), "B".to_string(), "C".to_string(), "D".to_string()];
        let order = vec!["C".to_string(), "X".to_string(), "A".to_string()];
        assert_eq!(super::in_order(members, &order), vec!["C", "A", "B", "D"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_groups_are_told_by_name() {
        for yes in ["PI", "pi2", "PI 3", "PI-alts", " pi1 "] {
            assert!(is_pi_group(yes), "{yes}");
        }
        for no in ["Pilots", "Pirates", "Daisy", "", "API"] {
            assert!(!is_pi_group(no), "{no}");
        }
    }

    #[test]
    fn the_warning_names_the_ship() {
        assert_eq!(where_text("J145735", Some("Archon")), "J145735 · in an Archon");
        assert_eq!(where_text("J145735", Some("Loki")), "J145735 · in a Loki");
        assert_eq!(where_text("J145735", None), "J145735");
        assert_eq!(where_text("", Some("Epithal")), "in an Epithal");
    }

    #[test]
    fn numbers_at_the_end_of_names() {
        assert_eq!(trailing_number("tsawind13"), Some(13));
        assert_eq!(trailing_number("07"), Some(7));
        assert_eq!(trailing_number("tsawind"), None);
        assert_eq!(trailing_number("Tsawind2"), Some(2));
    }

    #[test]
    fn launcher_log_groups_characters_by_account() {
        let log = "2026-11-14 16:29:13.100    app     info:    [esi] Fetching details for 3 character(s)    { characterIds: [ 94408493, 96155001, 2122190658 ] }\n\
2026-11-14 16:29:13.630    app     info:    [virtual-goods] Fetched Plex status    {\n  userId: 10979282,\n  balance: 0\n}\n\
2026-11-14 16:29:13.700    app     info:    [esi] Fetched 3 character details    { userId: 10979282 }\n\
2026-11-14 16:38:42.000    app     info:    [esi] Fetching details for 2 character(s)    { characterIds: [ 93976142, 96155001 ] }\n\
2026-11-14 16:38:42.300    app     info:    [esi] Fetched 2 character details    { userId: 7205846 }\n";
        let mut accounts = std::collections::BTreeMap::new();
        accounts_from_log(log, &mut accounts);
        // 96155001 moved to the second account in the later lines.
        assert_eq!(accounts[&10979282], vec![94408493, 2122190658]);
        assert_eq!(accounts[&7205846], vec![93976142, 96155001]);
    }

    #[test]
    fn groups_round_trip_through_json() {
        let groups = Groups {
            groups: vec![Group { id: "a".into(), name: "Roll fleet".into(), members: vec!["Tsawind".into(), "LuigiSquirrel".into()], skipped: vec![], forward_hotkey: Some("F13".into()), backward_hotkey: None, ..Default::default() }],
        };
        let text = serde_json::to_string(&groups).unwrap();
        let back: Groups = serde_json::from_str(&text).unwrap();
        assert_eq!(back.groups.len(), 1);
        assert_eq!(back.groups[0].members, vec!["Tsawind", "LuigiSquirrel"]);
    }

    #[test]
    fn a_missing_members_field_is_an_empty_group() {
        let back: Groups = serde_json::from_str(r#"{"groups":[{"id":"x","name":"Empty"}]}"#).unwrap();
        assert_eq!(back.groups[0].members.len(), 0);
    }

    #[test]
    fn a_stack_takes_its_groups_members_less_the_opted_out() {
        let groups = vec![
            Group { id: "seat-2".into(), name: "PI 2".into(), members: vec!["Darkness Holder".into(), "Alt A".into(), "Alt B".into(), "Alt D".into()], hidden: vec!["Alt B".into()], stack_pick: [("Alt D".to_string(), String::new())].into_iter().collect(), ..Default::default() },
            Group { id: "seat-3".into(), name: "PI 3".into(), members: vec!["Alt C".into()], ..Default::default() },
        ];
        let d = super::StackDef { id: "stack-x".into(), name: "Green".into(), groups: vec!["seat-2".into()], members: vec!["Tsawind".into(), "Alt A".into()], skipped: vec!["Alt A".into()], forward_hotkey: Some("F13".into()), ..Default::default() };
        let placed = super::place_in_stacks(std::slice::from_ref(&d), &groups, &[]);
        let g = super::stack_as_group(&d, 1, &groups, &placed, &Default::default());
        // Characters added straight to a stack no longer count (7 Dec): only its groups' members.
        assert_eq!(g.members, vec!["Darkness Holder", "Alt A"]);
        assert_eq!(g.skipped, vec!["Alt A"]);
        assert_eq!(g.forward_hotkey.as_deref(), Some("F13"));
        assert!(g.color.is_some());
    }

    #[test]
    fn the_pedal_follows_the_launch_group_that_is_running() {
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<String>>();
        let group = |id: &str, members: &[&str]| Group { id: id.into(), name: id.into(), members: list(members), ..Default::default() };
        let mut groups = vec![Group { dragged: true, ..group("pi", &["Lloyd", "Delta", "Mai", "William"]) }, group("daisy2", &["Darkness", "Delta", "Mai", "Lloyd", "Nancy"])];
        // An older version saved the whole list when a square was ticked.
        let d = super::StackDef { id: "dps".into(), groups: list(&["pi", "daisy2"]), order: list(&["Tsawind", "Mai", "Lloyd", "Delta"]), joined: vec!["Tsawind|1".into()], ..Default::default() };
        let mut placed = super::place_in_stacks(std::slice::from_ref(&d), &groups, &[]);
        placed.insert("Tsawind".into(), "dps".into());
        // Accounts 01, 02, 04, 05, 09, 12, 14.
        let account: std::collections::HashMap<String, usize> = list(&["Tsawind", "Darkness", "Delta", "William", "Mai", "Lloyd", "Nancy"]).into_iter().enumerate().map(|(i, n)| (n, i)).collect();
        let order = |open: &[&str]| super::stack_as_group(&d, 0, &groups, &placed, &super::PedalFacts { open: list(open).into_iter().collect(), account: account.clone() }).members;
        // Daisy2 running, with one pilot (05) only another group has.
        assert_eq!(order(&["Darkness", "Delta", "Mai", "Lloyd", "Nancy", "William"]), list(&["Tsawind", "Darkness", "Delta", "William", "Mai", "Lloyd", "Nancy"]));
        // Its own dragged order stays; the other group's pilot comes before the first later account.
        assert_eq!(order(&["Delta", "Mai", "Lloyd", "William"]), list(&["Tsawind", "Darkness", "Lloyd", "Delta", "Mai", "William", "Nancy"]));
        // Nothing open: the stack's first group first.
        assert_eq!(order(&[]), list(&["Tsawind", "Darkness", "Lloyd", "Delta", "Mai", "William", "Nancy"]));
        // Not dragged by anyone: by account, whatever order the group's list came in.
        groups[0].dragged = false;
        assert_eq!(super::stack_as_group(&d, 0, &groups, &placed, &super::PedalFacts { open: list(&["Delta", "Mai", "Lloyd", "William"]).into_iter().collect(), account: account.clone() }).members, list(&["Tsawind", "Darkness", "Delta", "William", "Mai", "Lloyd", "Nancy"]));
        // Squares ticked one after another don't turn it round.
        let ticked = super::StackDef { id: "logi".into(), order: list(&["Lloyd", "Mai", "Delta"]), joined: list(&["Delta|4", "Mai|9", "Lloyd|12"]), ..Default::default() };
        let placed = list(&["Delta", "Mai", "Lloyd"]).into_iter().map(|n| (n, "logi".to_string())).collect();
        assert_eq!(super::stack_as_group(&ticked, 0, &[], &placed, &super::PedalFacts { account, ..Default::default() }).members, list(&["Delta", "Mai", "Lloyd"]));
    }

    #[test]
    fn a_clicked_square_puts_a_character_in_that_stack() {
        let groups = vec![super::Group { id: "seat-1".into(), name: "PI 1".into(), members: vec!["MyThai".into()], ..Default::default() }];
        let dps = super::StackDef { id: "dps".into(), groups: vec!["seat-1".into()], joined: vec!["Marsella Scepter|PI1".into()], ..Default::default() };
        let logi = super::StackDef { id: "logi".into(), joined: vec!["MyThai|PI1".into()], ..Default::default() };
        let defs = [dps, logi];
        let members = |marsella: &str| {
            let mut placed = super::place_in_stacks(&defs, &groups, &[]);
            let running = [("Marsella Scepter".to_string(), marsella.to_string()), ("MyThai".to_string(), "PI1".to_string())].into_iter().collect();
            super::place_joined(&mut placed, &defs, &running);
            (super::stack_as_group(&defs[0], 0, &groups, &placed, &Default::default()).members, super::stack_as_group(&defs[1], 1, &groups, &placed, &Default::default()).members)
        };
        assert_eq!(members("PI1"), (vec!["Marsella Scepter".to_string()], vec!["MyThai".to_string()]));
        assert_eq!(members("27").0, Vec::<String>::new());
    }

    #[test]
    fn old_pedal_groups_become_stacks() {
        let seat = Group { id: "seat-2".into(), name: "PI 2".into(), members: vec!["A".into()], forward_hotkey: Some("F13".into()), skipped: vec!["A".into()], ..Default::default() };
        let d = super::stack_from_group(&seat);
        assert_eq!((d.id.as_str(), d.groups.clone(), d.members.len(), d.skipped.len()), ("stack-seat-2", vec!["seat-2".to_string()], 0, 1));
        let local = Group { id: "eveo-1".into(), name: "EVE-O cycle group 1".into(), members: vec!["A".into(), "B".into()], forward_hotkey: Some("F14".into()), ..Default::default() };
        let d = super::stack_from_group(&local);
        assert!(d.groups.is_empty());
        assert_eq!(d.members, vec!["A", "B"]);
    }

    #[test]
    fn the_higher_group_decides_a_characters_stack() {
        let main = Group { id: "seat-1".into(), name: "Main".into(), members: vec!["Tsawind".into(), "Logi Alt".into()], stack_pick: [("Logi Alt".to_string(), "stack-dps".to_string())].into_iter().collect(), ..Default::default() };
        let pi = Group { id: "seat-2".into(), name: "PI 1".into(), members: vec!["Tsawind".into(), "PI Alt".into()], ..Default::default() };
        let logi = super::StackDef { id: "stack-logi".into(), name: "LOGI".into(), groups: vec!["seat-1".into()], ..Default::default() };
        let dps = super::StackDef { id: "stack-dps".into(), name: "DPS".into(), groups: vec!["seat-1".into(), "seat-2".into()], ..Default::default() };
        let defs = vec![logi, dps];
        let groups = vec![main, pi];
        // Main higher: Tsawind goes to Main's first stack (LOGI); Logi Alt picked DPS.
        let placed = super::place_in_stacks(&defs, &groups, &["Main".to_string(), "PI 1".to_string()]);
        assert_eq!(placed["Tsawind"], "stack-logi");
        assert_eq!(placed["Logi Alt"], "stack-dps");
        assert_eq!(placed["PI Alt"], "stack-dps");
        // PI 1 higher: Tsawind goes to PI 1's only stack (DPS).
        let placed = super::place_in_stacks(&defs, &groups, &["PI 1".to_string(), "Main".to_string()]);
        assert_eq!(placed["Tsawind"], "stack-dps");
        let g = super::stack_as_group(&defs[0], 0, &groups, &placed, &Default::default());
        assert!(g.members.is_empty());
        // Main's Stacks pills dragged DPS first: its characters default to DPS.
        let mut groups = groups;
        groups[0].stack_order = vec!["stack-dps".into(), "stack-logi".into()];
        let placed = super::place_in_stacks(&defs, &groups, &["Main".to_string(), "PI 1".to_string()]);
        assert_eq!(placed["Tsawind"], "stack-dps");
    }

    #[test]
    fn iso_times_for_the_saved_assets_copy() {
        assert_eq!(super::iso_of(0), "1970-01-01T00:00:00Z");
        assert_eq!(super::iso_of(1_796_701_838), "2026-12-08T03:50:38Z");
        assert_eq!(super::iso_of(951_782_400), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn a_shared_key_goes_to_the_highest_stack_with_a_client_open() {
        // (rank on the page, clients open, used last): LOGI 1, HyDrA 2, DPS 3 on F14.
        assert_eq!(super::shared_key_pick(&[(1, 0, false), (2, 0, false), (3, 5, true)]), Some(2));
        assert_eq!(super::shared_key_pick(&[(1, 1, false), (2, 0, false), (3, 5, true)]), Some(0));
        assert_eq!(super::shared_key_pick(&[(3, 5, true), (2, 2, false)]), Some(1));
        assert_eq!(super::shared_key_pick(&[(1, 0, false), (3, 0, true)]), Some(1));
        assert_eq!(super::shared_key_pick(&[(1, 0, false), (3, 0, false)]), Some(0));
        assert_eq!(super::shared_key_pick(&[]), None);
    }
}
