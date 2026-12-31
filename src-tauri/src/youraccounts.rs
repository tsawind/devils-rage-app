//! 7 Dec (Tsa: "Peepshow owning all that information makes sense, we want it to be able to run
//! standalone"): Your accounts (accounts, their characters, your launch groups) kept on this PC,
//! in Peepshow's own folder (`%APPDATA%\com.tsawind.peepshow\your-accounts.json`). This copy is
//! the master: both programs read and change it at once, with or without SeAT. SeAT gets your
//! changes in the background when the Devils app can reach it (`groupsetup::push_your_accounts`),
//! and its copy comes back the other way (`merge_from_seat`):
//!
//! - your own groups: a group changed here and not yet sent stays as it is here; the others take
//!   SeAT's version (so a change made on SeAT's website still arrives);
//! - corp groups and corp slots are SeAT's: read here, never changed here;
//! - accounts and characters: SeAT's list, plus any this PC added itself.
//!
//! Saving: the whole file is written to a side file and renamed into place, and only when nobody
//! else saved in between (its `version`); a change that loses that race is made again on the
//! newer copy. On the first start the Devils app's copy of SeAT (`seat-groups.json`) fills it,
//! after a backup of both programs' settings.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::launch::{SeatAccount, SeatCharacter, SeatData, SeatGroup, SeatLogin, SeatMember};

/// Ids from here up are this PC's own (SeAT's ids are far smaller).
pub const LOCAL_BASE: u64 = 4_000_000_000;
const FORMAT: u32 = 1;
const FILE: &str = "your-accounts.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LocalGroup {
    #[serde(flatten)]
    pub group: SeatGroup,
    /// SeAT's id for it once SeAT has it (the same as `group.id` for groups that came from SeAT).
    #[serde(default)]
    pub seat_id: Option<u64>,
    /// Its name as SeAT last had it (a rename here is sent as a rename).
    #[serde(default)]
    pub seat_name: Option<String>,
    /// Changed here and not yet in SeAT.
    #[serde(default)]
    pub dirty: bool,
    #[serde(default)]
    pub changed_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub format: u32,
    /// Goes up with every save (two programs saving at once can't overwrite each other).
    #[serde(default)]
    pub version: u64,
    /// When SeAT's copy last came in (unix seconds).
    #[serde(default)]
    pub synced_at: i64,
    #[serde(default)]
    pub accounts: Vec<SeatAccount>,
    /// Your own launch groups.
    #[serde(default)]
    pub groups: Vec<LocalGroup>,
    /// Corp groups and corp slots (SeAT's).
    #[serde(default)]
    pub corp: Vec<SeatGroup>,
    /// SeAT ids of your groups deleted here, until SeAT has them gone too.
    #[serde(default)]
    pub deleted: Vec<u64>,
    /// When this PC's copy was first made, and from what.
    #[serde(default)]
    pub made_at: i64,
    #[serde(default)]
    pub made_from: String,
    /// Characters this PC added to accounts (kept when SeAT's copy comes in without them).
    #[serde(default)]
    pub local_chars: Vec<(u64, SeatCharacter)>,
    /// What this PC's launcher and clients say about each EVE account (by its launcher account
    /// number): Omega, PLEX, its own profile, when seen. Never sent anywhere but SeAT's allowlist.
    #[serde(default)]
    pub pc: Vec<PcAccount>,
}

/// One EVE account as this PC sees it (phase 2: the launcher scan).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PcAccount {
    pub user_id: u64,
    #[serde(default)]
    pub omega: Option<bool>,
    /// "2027-02-13", as the launcher shows it.
    #[serde(default)]
    pub omega_until: Option<String>,
    #[serde(default)]
    pub plex: Option<u64>,
    /// Its own profile folder ("3" → settings_3).
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub characters: Vec<SeatCharacter>,
    #[serde(default)]
    pub seen_at: i64,
}

impl Store {
    /// Everything as the rest of the app knows it (SeAT's shape): your groups, then corp ones.
    pub fn view(&self) -> SeatData {
        let mut groups: Vec<SeatGroup> = self.groups.iter().map(|g| g.group.clone()).collect();
        groups.extend(self.corp.iter().cloned());
        SeatData { synced_at: self.synced_at, accounts: self.accounts.clone(), groups }
    }

    fn next_id(&self) -> u64 {
        self.groups.iter().map(|g| g.group.id).chain(self.corp.iter().map(|g| g.id)).chain(std::iter::once(LOCAL_BASE)).max().unwrap_or(LOCAL_BASE) + 1
    }

    /// A first copy from SeAT's (every group keeps SeAT's id, so this PC's keys and order for
    /// it stay attached).
    pub fn from_seat(seat: &SeatData, made_from: &str) -> Store {
        let mut store = Store { format: FORMAT, made_at: now(), made_from: made_from.to_string(), ..Default::default() };
        merge_from_seat(&mut store, seat);
        store
    }

    /// Members and login screens from character ids and account ids, as SeAT stores them.
    fn members_of(&self, character_ids: &[u64], login_account_ids: &[u64]) -> (Vec<SeatMember>, Vec<SeatLogin>) {
        let members = character_ids
            .iter()
            .filter_map(|id| self.accounts.iter().find_map(|a| a.characters.iter().find(|c| c.id == *id).map(|c| SeatMember { name: c.name.clone(), account: a.nickname.clone(), character_id: c.id })))
            .collect();
        let logins = login_account_ids.iter().filter_map(|id| self.accounts.iter().find(|a| a.id == *id).map(|a| SeatLogin { account: a.nickname.clone(), account_id: a.id })).collect();
        (members, logins)
    }
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// SeAT's copy arrived: merged in (see the top of this file).
pub fn merge_from_seat(store: &mut Store, seat: &SeatData) {
    // A copy with no accounts at all while this PC has some (signed in as someone else, or SeAT
    // half-way through a restart): only its corp groups are taken; nothing of yours is removed.
    if seat.accounts.is_empty() && !store.accounts.is_empty() {
        log::warn!("Your accounts: SeAT's copy had no accounts; kept this PC's (only corp groups taken)");
        store.corp = seat.groups.iter().filter(|g| g.kind != "own").cloned().collect();
        return;
    }
    store.synced_at = seat.synced_at;
    let local_accounts: Vec<SeatAccount> = store.accounts.drain(..).filter(|a| a.id >= LOCAL_BASE).collect();
    store.accounts = seat.accounts.clone();
    for a in local_accounts {
        if !store.accounts.iter().any(|x| x.nickname == a.nickname) {
            store.accounts.push(a);
        }
    }
    // Characters this PC added: kept until SeAT has them too.
    store.local_chars.retain(|(acct, ch)| !seat.accounts.iter().any(|a| a.id == *acct && a.characters.iter().any(|c| c.id == ch.id)));
    for (acct, ch) in &store.local_chars {
        if let Some(a) = store.accounts.iter_mut().find(|a| a.id == *acct) {
            if !a.characters.iter().any(|c| c.id == ch.id) {
                a.characters.push(ch.clone());
            }
        }
    }
    store.corp = seat.groups.iter().filter(|g| g.kind != "own").cloned().collect();
    let seat_own: Vec<&SeatGroup> = seat.groups.iter().filter(|g| g.kind == "own").collect();
    store.deleted.retain(|id| seat_own.iter().any(|g| g.id == *id));
    for sg in &seat_own {
        if store.deleted.contains(&sg.id) {
            continue;
        }
        let at = store.groups.iter().position(|g| g.seat_id == Some(sg.id)).or_else(|| store.groups.iter().position(|g| g.seat_id.is_none() && g.group.name.eq_ignore_ascii_case(&sg.name)));
        match at {
            Some(i) => {
                let g = &mut store.groups[i];
                g.seat_id = Some(sg.id);
                if !g.dirty {
                    let id = g.group.id;
                    g.group = (*sg).clone();
                    g.group.id = id;
                    g.seat_name = Some(sg.name.clone());
                }
            }
            None => store.groups.push(LocalGroup { group: (*sg).clone(), seat_id: Some(sg.id), seat_name: Some(sg.name.clone()), dirty: false, changed_at: 0 }),
        }
    }
    // Gone from SeAT and not changed here since: gone here too.
    store.groups.retain(|g| g.dirty || g.seat_id.is_none_or(|id| seat_own.iter().any(|s| s.id == id)));
}

/// Set one of your groups' characters and login screens (made when there's none by that name).
/// Its id.
pub fn set_members_in(store: &mut Store, name: &str, character_ids: &[u64], login_account_ids: &[u64]) -> Result<u64, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the group a name.".into());
    }
    if store.corp.iter().any(|g| g.name.eq_ignore_ascii_case(name)) {
        return Err(format!("“{name}” is a corp group: it's changed in SeAT."));
    }
    let (members, logins) = store.members_of(character_ids, login_account_ids);
    let id = match store.groups.iter_mut().find(|g| g.group.name.eq_ignore_ascii_case(name)) {
        Some(g) => {
            g.group.members = members;
            g.group.logins = logins;
            g.dirty = true;
            g.changed_at = now();
            g.group.id
        }
        None => {
            let id = store.next_id();
            store.groups.push(LocalGroup {
                group: SeatGroup { id, name: name.to_string(), kind: "own".into(), members, logins },
                seat_id: None,
                seat_name: None,
                dirty: true,
                changed_at: now(),
            });
            id
        }
    };
    Ok(id)
}

pub fn rename_in(store: &mut Store, id: u64, to: &str) -> Result<(), String> {
    let to = to.trim();
    if to.is_empty() {
        return Err("Give it a name.".into());
    }
    if store.groups.iter().any(|g| g.group.id != id && g.group.name.eq_ignore_ascii_case(to)) || store.corp.iter().any(|g| g.name.eq_ignore_ascii_case(to)) {
        return Err(format!("There's already a group called “{to}”."));
    }
    let g = store.groups.iter_mut().find(|g| g.group.id == id).ok_or("Only your own groups can be renamed here (corp groups are changed in SeAT).")?;
    g.group.name = to.to_string();
    g.dirty = true;
    g.changed_at = now();
    Ok(())
}

pub fn delete_in(store: &mut Store, id: u64) -> Result<String, String> {
    let i = store.groups.iter().position(|g| g.group.id == id).ok_or("Only your own groups can be deleted here (corp groups are changed in SeAT).")?;
    let g = store.groups.remove(i);
    if let Some(seat_id) = g.seat_id {
        store.deleted.push(seat_id);
    }
    Ok(g.group.name)
}

// ---- Phase 2: what this PC's launcher and clients say ----

/// A change the launcher scan suggests (accepted on the Your accounts page; never by itself).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Suggestion {
    /// "account" (an EVE account here that Your accounts doesn't have) or "characters" (an
    /// account's characters it doesn't list).
    pub kind: String,
    pub user_id: u64,
    /// The account in Your accounts it belongs to ("characters").
    pub account_id: Option<u64>,
    pub nickname: Option<String>,
    pub characters: Vec<(u64, String)>,
    pub profile: Option<String>,
}

/// The Your accounts account an EVE account here is: by launcher account number, else by its own
/// profile number.
fn account_for<'a>(store: &'a Store, pc: &PcAccount) -> Option<&'a SeatAccount> {
    store
        .accounts
        .iter()
        .find(|a| a.launcher_user_id == Some(pc.user_id))
        .or_else(|| pc.profile.as_ref().and_then(|p| store.accounts.iter().find(|a| a.launcher_user_id.is_none() && a.profile.as_deref() == Some(p.as_str()))))
}

/// The EVE accounts of this PC that are in Your accounts: what SeAT may hear about. The rest of the
/// launcher's accounts (not added, or a spy's) stay on this PC, numbers and all.
pub fn shared_pc(store: &Store) -> Vec<&PcAccount> {
    store.pc.iter().filter(|pc| store.accounts.iter().any(|a| a.launcher_user_id == Some(pc.user_id))).collect()
}

/// What to suggest from what this PC saw. Characters marked as spies or hidden by hand on this PC
/// never: they stay off Your accounts (`allowed` says which may be suggested).
pub fn suggestions(store: &Store, allowed: &dyn Fn(u64, &str) -> bool) -> Vec<Suggestion> {
    let mut out = Vec::new();
    for pc in &store.pc {
        let chars: Vec<(u64, String)> = pc.characters.iter().filter(|c| c.id > 0 && allowed(c.id, &c.name)).map(|c| (c.id, c.name.clone())).collect();
        match account_for(store, pc) {
            Some(a) => {
                let missing: Vec<(u64, String)> = chars.into_iter().filter(|(id, _)| !a.characters.iter().any(|c| c.id == *id)).collect();
                if !missing.is_empty() {
                    out.push(Suggestion { kind: "characters".into(), user_id: pc.user_id, account_id: Some(a.id), nickname: Some(a.nickname.clone()), characters: missing, profile: pc.profile.clone() });
                }
            }
            None if !chars.is_empty() || pc.profile.is_some() => {
                out.push(Suggestion { kind: "account".into(), user_id: pc.user_id, account_id: None, nickname: None, characters: chars, profile: pc.profile.clone() });
            }
            None => {}
        }
    }
    out
}

/// The next free account number ("34" after "33").
fn next_nickname(store: &Store) -> String {
    let top = store.accounts.iter().filter_map(|a| a.nickname.trim().parse::<u64>().ok()).max().unwrap_or(0);
    format!("{:02}", top + 1)
}

/// Accept a suggestion: a new account (with its characters), or characters onto an account.
pub fn accept_in(store: &mut Store, user_id: u64, characters: &[(u64, String)]) -> Result<String, String> {
    let pc = store.pc.iter().find(|p| p.user_id == user_id).cloned().ok_or("That EVE account isn't on this PC's list any more: scan again.")?;
    let chars: Vec<SeatCharacter> = characters.iter().map(|(id, name)| SeatCharacter { id: *id, name: name.clone(), ..Default::default() }).collect();
    if let Some(acct_id) = account_for(store, &pc).map(|a| a.id) {
        let a = store.accounts.iter_mut().find(|a| a.id == acct_id).ok_or("no such account")?;
        if a.launcher_user_id.is_none() {
            a.launcher_user_id = Some(user_id);
        }
        let mut added = 0;
        for ch in chars {
            if !a.characters.iter().any(|c| c.id == ch.id) {
                a.characters.push(ch.clone());
                store.local_chars.push((acct_id, ch));
                added += 1;
            }
        }
        let nick = store.accounts.iter().find(|a| a.id == acct_id).map(|a| a.nickname.clone()).unwrap_or_default();
        return Ok(format!("{added} character(s) added to account {nick}."));
    }
    let id = store.accounts.iter().map(|a| a.id).chain(std::iter::once(LOCAL_BASE)).max().unwrap_or(LOCAL_BASE) + 1;
    let nickname = next_nickname(store);
    let order = store.accounts.iter().map(|a| a.order).max().unwrap_or(0) + 1;
    store.accounts.push(SeatAccount { id, nickname: nickname.clone(), profile: pc.profile.clone(), order, launcher_user_id: Some(user_id), characters: chars });
    Ok(format!("Account {nickname} added (this PC; it goes to SeAT when SeAT takes accounts from the app)."))
}

/// An account's characters that may be suggested: not the ones only the launcher's read placed
/// there (26 Dec: those can be spies nobody has marked yet; they stay on this PC).
fn to_suggest(account: &serde_json::Value) -> impl Iterator<Item = &serde_json::Value> {
    account["characters"].as_array().into_iter().flatten().filter(|c| c["how"] != "survey")
}

/// Read this PC's launcher scan and clients (seatsync::pc_detail and the launcher survey) into
/// `store.pc`. What changed comes back as suggestions.
pub async fn scan(app: &tauri::AppHandle) -> Result<Vec<Suggestion>, String> {
    let detail = crate::seatsync::pc_detail(app).await;
    // The launcher's Account Settings / PLEX / Clone State pages, by login name.
    let survey: serde_json::Value = crate::shared::app_config(app, "launcher-survey.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let info = detail["info"].as_object().cloned().unwrap_or_default();
    let mut found: Vec<PcAccount> = Vec::new();
    for a in detail["accounts"].as_array().into_iter().flatten() {
        let Some(user_id) = a["user_id"].as_u64() else { continue };
        let i = info.get(&user_id.to_string()).cloned().unwrap_or_default();
        let login = i["login"].as_str().unwrap_or_default().to_lowercase();
        let panel: Vec<String> = survey["accounts"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|s| !login.is_empty() && s["account"].as_str().is_some_and(|n| n.to_lowercase() == login))
            .map(|s| s["tabs"].as_object().into_iter().flat_map(|t| t.values()).flat_map(|t| t["panel"].as_array().cloned().unwrap_or_default()).filter_map(|v| v.as_str().map(|x| x.split_once(':').map_or(x, |(_, t)| t).to_string())).collect())
            .unwrap_or_default();
        let plex = panel.iter().find_map(|t| t.strip_prefix("PLEX ").and_then(|n| n.trim().replace(',', "").parse::<u64>().ok()));
        let omega = panel.iter().find_map(|t| t.strip_prefix("Clone State ").map(|s| s.trim().eq_ignore_ascii_case("omega"))).or_else(|| i["tier"].as_str().map(|t| t.eq_ignore_ascii_case("omega")));
        let omega_until = panel.iter().position(|t| t.contains("OMEGA STATUS EXPIRES")).and_then(|k| panel.get(k + 1)).and_then(|d| crate::launcherintel::date_of(d));
        let characters: Vec<SeatCharacter> = to_suggest(a)
            .filter_map(|c| Some(SeatCharacter { id: c["id"].as_u64()?, name: c["name"].as_str().unwrap_or_default().to_string(), ..Default::default() }))
            .filter(|c| !c.name.is_empty())
            .collect();
        let profile = i["own"].as_str().map(str::to_string).or_else(|| i["profile"].as_str().map(str::to_string));
        found.push(PcAccount { user_id, omega, omega_until, plex, profile, characters, seen_at: now() });
    }
    let store = edit(|s| {
        for f in &found {
            match s.pc.iter_mut().find(|p| p.user_id == f.user_id) {
                Some(p) => *p = f.clone(),
                None => s.pc.push(f.clone()),
            }
        }
        Ok(s.clone())
    })?;
    Ok(suggestions(&store, &|_, name| !crate::incognito::held_back(name)))
}

#[tauri::command]
pub async fn your_accounts_scan(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    let list = scan(&app).await?;
    Ok(serde_json::json!({ "suggestions": list, "pc": load().pc }))
}

#[tauri::command]
pub fn your_accounts_accept(app: tauri::AppHandle, user_id: u64, characters: Vec<(u64, String)>) -> Result<String, String> {
    let said = edit(|s| accept_in(s, user_id, &characters))?;
    crate::launch::accounts_changed(&app);
    Ok(said)
}

// ---- The file ----

fn path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join(crate::shared::PEEPSHOW_ID).join(FILE))
}

/// The file as read last, and when it was changed then (re-read when it changes on disk).
static CACHE: Mutex<Option<(Option<SystemTime>, Store)>> = Mutex::new(None);

fn stamp(p: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(p).ok().and_then(|m| m.modified().ok())
}

fn read_disk() -> Option<Store> {
    let p = path()?;
    let text = std::fs::read_to_string(&p).ok()?;
    serde_json::from_str::<Store>(&text).map_err(|e| log::warn!("Your accounts on this PC: couldn't read {} ({e})", p.display())).ok()
}

/// Your accounts as this PC has them (made from SeAT's copy the first time).
pub fn load() -> Store {
    let Some(p) = path() else { return Store::default() };
    let on_disk = stamp(&p);
    {
        let guard = CACHE.lock().unwrap();
        if let Some((at, store)) = guard.as_ref() {
            if *at == on_disk && on_disk.is_some() {
                return store.clone();
            }
        }
    }
    let store = match read_disk() {
        Some(s) => s,
        None if !p.exists() => first_copy(),
        // Unreadable: keep what was read last rather than nothing (and never overwrite it here).
        None => return CACHE.lock().unwrap().as_ref().map(|(_, s)| s.clone()).unwrap_or_default(),
    };
    *CACHE.lock().unwrap() = Some((stamp(&p), store.clone()));
    store
}

/// The first start: back up both programs' settings, then copy SeAT's copy in (or start empty:
/// Peepshow on its own; the launcher scan fills it).
fn first_copy() -> Store {
    let seat: Option<SeatData> = crate::shared::app_config_plain("seat-groups.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok());
    let backup = backup_settings("before-local-accounts");
    let store = match &seat {
        Some(seat) => Store::from_seat(seat, "SeAT's copy in the Devils app (seat-groups.json)"),
        None => Store { format: FORMAT, made_at: now(), made_from: "nothing (a new PC)".into(), ..Default::default() },
    };
    match save_new(&store) {
        Ok(()) => log::info!(
            "Your accounts now kept on this PC: {} accounts, {} of your groups, {} corp groups, from {} (backup: {})",
            store.accounts.len(),
            store.groups.len(),
            store.corp.len(),
            store.made_from,
            backup.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|e| format!("couldn't make one: {e}"))
        ),
        Err(e) => log::warn!("Your accounts on this PC: couldn't save the first copy ({e})"),
    }
    store
}

fn save_new(store: &Store) -> Result<(), String> {
    let p = path().ok_or("no settings folder")?;
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    write_atomic(&p, store)
}

fn write_atomic(p: &std::path::Path, store: &Store) -> Result<(), String> {
    let tmp = p.with_extension("json.saving");
    std::fs::write(&tmp, serde_json::to_vec_pretty(store).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, p).map_err(|e| e.to_string())
}

/// Change Your accounts: `f` runs on the newest copy; saved only if nobody else saved in between
/// (else `f` runs again on theirs). Both programs use this.
pub fn edit<T>(mut f: impl FnMut(&mut Store) -> Result<T, String>) -> Result<T, String> {
    let p = path().ok_or("no settings folder")?;
    for _ in 0..8 {
        let mut store = load();
        let was = store.version;
        let out = f(&mut store)?;
        store.version = was + 1;
        store.format = FORMAT;
        let lock = p.with_extension("lock");
        let held = take_lock(&lock);
        if read_disk().map_or(0, |s| s.version) != was {
            drop_lock(&lock, held);
            *CACHE.lock().unwrap() = None;
            continue;
        }
        let saved = write_atomic(&p, &store);
        drop_lock(&lock, held);
        saved?;
        *CACHE.lock().unwrap() = Some((stamp(&p), store));
        return Ok(out);
    }
    Err("Your accounts kept changing while saving: try again.".into())
}

/// A lock file (made new, or older than 5 s: left by a program that stopped mid-save).
fn take_lock(lock: &std::path::Path) -> bool {
    for _ in 0..50 {
        if std::fs::OpenOptions::new().write(true).create_new(true).open(lock).is_ok() {
            return true;
        }
        let stale = stamp(lock).and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() >= 5);
        if stale {
            let _ = std::fs::remove_file(lock);
            continue;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    false
}

fn drop_lock(lock: &std::path::Path, held: bool) {
    if held {
        let _ = std::fs::remove_file(lock);
    }
}

/// SeAT's copy arrived (the Devils app read it): merged in.
pub fn take_seat(seat: &SeatData) {
    if let Err(e) = edit(|s| {
        merge_from_seat(s, seat);
        Ok(())
    }) {
        log::warn!("Your accounts on this PC: SeAT's copy not merged ({e})");
    }
}

/// Whether anything changed here still has to go to SeAT.
pub fn pending() -> bool {
    let s = load();
    !s.deleted.is_empty() || s.groups.iter().any(|g| g.dirty)
}

// ---- Backups ----

/// Copies both programs' settings folders (files up to 2 MB; the big Assets copies are left out:
/// they come back from SeAT) into Peepshow's `backups\<what> <time>` folder.
pub fn backup_settings(what: &str) -> Result<PathBuf, String> {
    let config = dirs::config_dir().ok_or("no settings folder")?;
    let to = config.join(crate::shared::PEEPSHOW_ID).join("backups").join(format!("{what} {}", now()));
    for (id, sub) in [(crate::shared::APP_ID, "devilsrage"), (crate::shared::PEEPSHOW_ID, "peepshow")] {
        let from = config.join(id);
        let Ok(entries) = std::fs::read_dir(&from) else { continue };
        let dest = to.join(sub);
        std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
        for entry in entries.flatten() {
            let p = entry.path();
            let small = entry.metadata().is_ok_and(|m| m.is_file() && m.len() <= 2 << 20);
            if small {
                let _ = std::fs::copy(&p, dest.join(entry.file_name()));
            }
        }
    }
    Ok(to)
}

/// The backups there are (newest first): folder name and when.
pub fn backups() -> Vec<(String, i64)> {
    let Some(dir) = dirs::config_dir().map(|d| d.join(crate::shared::PEEPSHOW_ID).join("backups")) else { return Vec::new() };
    let mut out: Vec<(String, i64)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let at = name.rsplit(' ').next().and_then(|n| n.parse().ok()).unwrap_or(0);
            (name, at)
        })
        .collect();
    out.sort_by(|a, b| b.1.cmp(&a.1));
    out
}

/// Put a backup back: both programs' settings as they were then (the current ones are backed up
/// first). Restart both programs after.
pub fn restore_backup(name: &str) -> Result<String, String> {
    if name.contains("..") || name.contains('/') || name.contains('\\') {
        return Err("not a backup".into());
    }
    let config = dirs::config_dir().ok_or("no settings folder")?;
    let from = config.join(crate::shared::PEEPSHOW_ID).join("backups").join(name);
    if !from.is_dir() {
        return Err("no such backup".into());
    }
    let now_copy = backup_settings("before-restore")?;
    let mut restored = 0;
    for (id, sub) in [(crate::shared::APP_ID, "devilsrage"), (crate::shared::PEEPSHOW_ID, "peepshow")] {
        let Ok(entries) = std::fs::read_dir(from.join(sub)) else { continue };
        for entry in entries.flatten() {
            if entry.path().is_file() && std::fs::copy(entry.path(), config.join(id).join(entry.file_name())).is_ok() {
                restored += 1;
            }
        }
    }
    // A backup from before Your accounts was kept here has no copy of it: the next start makes
    // one from SeAT's copy again.
    if !from.join("peepshow").join(FILE).is_file() {
        if let Some(p) = path() {
            let _ = std::fs::remove_file(p);
        }
    }
    *CACHE.lock().unwrap() = None;
    Ok(format!("Put back {restored} files from “{name}” (what you had a moment ago is in “{}”). Restart Peepshow and the Devils app.", now_copy.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()))
}

// ---- Commands ----

/// The Your accounts page's view: accounts, groups (with which are still to go to SeAT) and
/// where this copy came from.
#[tauri::command]
pub fn your_accounts() -> serde_json::Value {
    let s = load();
    serde_json::json!({
        "accounts": s.accounts,
        "groups": s.groups,
        "corp": s.corp,
        "deleted": s.deleted.len(),
        "syncedAt": s.synced_at,
        "madeAt": s.made_at,
        "madeFrom": s.made_from,
        "pending": !s.deleted.is_empty() || s.groups.iter().any(|g| g.dirty),
        "pc": s.pc,
        "backups": backups().into_iter().map(|(name, at)| serde_json::json!({ "name": name, "at": at })).collect::<Vec<_>>(),
    })
}

#[tauri::command]
pub fn your_accounts_restore(name: String) -> Result<String, String> {
    restore_backup(&name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::SeatCharacter;

    fn seat() -> SeatData {
        let acct = |id: u64, nick: &str, chars: &[(u64, &str)]| SeatAccount {
            id,
            nickname: nick.into(),
            characters: chars.iter().map(|(cid, n)| SeatCharacter { id: *cid, name: n.to_string(), ..Default::default() }).collect(),
            ..Default::default()
        };
        let group = |id: u64, name: &str, kind: &str, members: &[(u64, &str, &str)]| SeatGroup {
            id,
            name: name.into(),
            kind: kind.into(),
            members: members.iter().map(|(cid, n, a)| SeatMember { name: n.to_string(), account: a.to_string(), character_id: *cid }).collect(),
            logins: vec![],
        };
        SeatData {
            synced_at: 100,
            accounts: vec![acct(1, "01", &[(11, "Tsawind")]), acct(2, "02", &[(21, "WickedWrench"), (22, "Darkness Holder")])],
            groups: vec![group(31, "PI 1", "own", &[(21, "WickedWrench", "02")]), group(5, "HD", "corp", &[(11, "Tsawind", "01")])],
        }
    }

    #[test]
    fn the_first_copy_keeps_seats_ids() {
        let s = Store::from_seat(&seat(), "test");
        assert_eq!(s.groups.len(), 1);
        assert_eq!(s.groups[0].group.id, 31);
        assert_eq!(s.groups[0].seat_id, Some(31));
        assert_eq!(s.corp.len(), 1);
        assert_eq!(s.view().groups.len(), 2);
    }

    #[test]
    fn a_change_here_wins_until_it_is_sent() {
        let mut s = Store::from_seat(&seat(), "test");
        set_members_in(&mut s, "pi 1", &[22], &[1]).unwrap();
        assert!(s.groups[0].dirty);
        assert_eq!(s.groups[0].group.members[0].name, "Darkness Holder");
        assert_eq!(s.groups[0].group.logins[0].account, "01");
        // SeAT still has the old one: ours stays.
        merge_from_seat(&mut s, &seat());
        assert_eq!(s.groups[0].group.members[0].name, "Darkness Holder");
        // Sent (not dirty): SeAT's version comes through again.
        s.groups[0].dirty = false;
        merge_from_seat(&mut s, &seat());
        assert_eq!(s.groups[0].group.members[0].name, "WickedWrench");
    }

    #[test]
    fn new_groups_get_their_own_ids_and_pair_up_with_seat_by_name() {
        let mut s = Store::from_seat(&seat(), "test");
        let id = set_members_in(&mut s, "Daisy", &[11], &[]).unwrap();
        assert!(id > LOCAL_BASE);
        assert!(s.groups.iter().any(|g| g.group.id == id && g.seat_id.is_none()));
        // SeAT made it (id 40): the same group here, keeping our id.
        let mut from = seat();
        from.groups.push(SeatGroup { id: 40, name: "Daisy".into(), kind: "own".into(), members: vec![], logins: vec![] });
        s.groups.iter_mut().for_each(|g| g.dirty = false);
        merge_from_seat(&mut s, &from);
        let g = s.groups.iter().find(|g| g.group.name == "Daisy").unwrap();
        assert_eq!((g.group.id, g.seat_id), (id, Some(40)));
        assert_eq!(s.groups.len(), 2);
    }

    #[test]
    fn deleted_here_stays_deleted_until_seat_drops_it() {
        let mut s = Store::from_seat(&seat(), "test");
        assert_eq!(delete_in(&mut s, 31).unwrap(), "PI 1");
        merge_from_seat(&mut s, &seat());
        assert!(s.groups.is_empty());
        assert_eq!(s.deleted, vec![31]);
        let mut gone = seat();
        gone.groups.retain(|g| g.id != 31);
        merge_from_seat(&mut s, &gone);
        assert!(s.deleted.is_empty());
    }

    #[test]
    fn corp_groups_are_not_changed_here_and_names_stay_unique() {
        let mut s = Store::from_seat(&seat(), "test");
        assert!(set_members_in(&mut s, "HD", &[11], &[]).is_err());
        assert!(rename_in(&mut s, 5, "X").is_err());
        assert!(delete_in(&mut s, 5).is_err());
        set_members_in(&mut s, "Daisy", &[11], &[]).unwrap();
        assert!(rename_in(&mut s, 31, "daisy").is_err());
        rename_in(&mut s, 31, "PI One").unwrap();
        assert_eq!(s.groups[0].group.name, "PI One");
        assert!(s.groups[0].dirty);
    }

    #[test]
    fn the_launcher_scan_suggests_new_accounts_and_characters_but_never_spies() {
        let mut s = Store::from_seat(&seat(), "test");
        s.accounts[1].launcher_user_id = Some(7002);
        let ch = |id: u64, n: &str| SeatCharacter { id, name: n.into(), ..Default::default() };
        s.pc = vec![
            PcAccount { user_id: 7002, characters: vec![ch(21, "WickedWrench"), ch(23, "BryceAroni"), ch(99, "Spy Guy")], ..Default::default() },
            PcAccount { user_id: 7034, profile: Some("34".into()), characters: vec![ch(341, "New Alt")], ..Default::default() },
        ];
        let list = suggestions(&s, &|id, _| id != 99);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].kind, "characters");
        assert_eq!(list[0].characters, vec![(23, "BryceAroni".to_string())]);
        assert_eq!(list[1].kind, "account");
        accept_in(&mut s, 7002, &[(23, "BryceAroni".into())]).unwrap();
        accept_in(&mut s, 7034, &[(341, "New Alt".into())]).unwrap();
        assert!(s.accounts.iter().any(|a| a.nickname == "03" && a.launcher_user_id == Some(7034) && a.id > LOCAL_BASE));
        assert!(suggestions(&s, &|id, _| id != 99).is_empty());
        // SeAT's copy without BryceAroni: kept (this PC added it).
        merge_from_seat(&mut s, &seat());
        assert!(s.accounts.iter().any(|a| a.characters.iter().any(|c| c.id == 23)));
        assert!(s.accounts.iter().any(|a| a.nickname == "03"));
    }

    #[test]
    fn only_accounts_in_your_accounts_are_told_to_seat() {
        let mut s = Store::from_seat(&seat(), "test");
        s.accounts[1].launcher_user_id = Some(7002);
        s.pc = vec![PcAccount { user_id: 7002, plex: Some(500), ..Default::default() }, PcAccount { user_id: 7034, plex: Some(9), profile: Some("34".into()), ..Default::default() }];
        assert_eq!(shared_pc(&s).iter().map(|p| p.user_id).collect::<Vec<_>>(), vec![7002]);
    }

    #[test]
    fn characters_only_the_launcher_read_placed_are_never_suggested() {
        let account = serde_json::json!({ "user_id": 1, "characters": [{ "id": 5, "how": "client" }, { "id": 6, "how": "survey" }] });
        assert_eq!(to_suggest(&account).filter_map(|c| c["id"].as_u64()).collect::<Vec<_>>(), vec![5]);
    }

    #[test]
    fn an_empty_copy_from_seat_removes_nothing() {
        let mut s = Store::from_seat(&seat(), "test");
        let empty = SeatData { synced_at: 200, accounts: vec![], groups: vec![] };
        merge_from_seat(&mut s, &empty);
        assert_eq!(s.groups.len(), 1);
        assert_eq!(s.accounts.len(), 2);
        assert_eq!(s.synced_at, 100);
    }

    #[test]
    fn removed_on_seat_goes_here_too_unless_changed_here() {
        let mut s = Store::from_seat(&seat(), "test");
        let mut gone = seat();
        gone.groups.retain(|g| g.id != 31);
        let mut changed = s.clone();
        merge_from_seat(&mut s, &gone);
        assert!(s.groups.is_empty());
        set_members_in(&mut changed, "PI 1", &[21, 22], &[]).unwrap();
        merge_from_seat(&mut changed, &gone);
        assert_eq!(changed.groups.len(), 1);
    }
}

// ---- Sending to SeAT (the Devils app) ----

/// Something changed here: the Devils app sends it to SeAT (and reads SeAT's copy back). From
/// Peepshow it's asked by the mailbox; when the app isn't running it sends at its next start.
pub fn changed(app: &tauri::AppHandle) {
    if crate::clienttools::on() {
        if crate::clienttools::held(crate::clienttools::APP_LOCK) {
            crate::mailbox::send(crate::mailbox::To::App, serde_json::json!({ "do": "seat-refresh" }));
        }
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        match crate::launch::seat_refresh(app).await {
            Ok(said) => log::info!("Your accounts: {said}"),
            Err(e) => log::info!("Your accounts: SeAT not updated yet ({e}); tried again later"),
        }
    });
}

/// The Devils app: every 2 minutes, anything still waiting goes to SeAT.
pub fn start_sending(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(120)).await;
            if pending() {
                if let Err(e) = crate::launch::seat_refresh(app.clone()).await {
                    log::info!("Your accounts: SeAT not updated yet ({e})");
                }
            }
        }
    });
}
