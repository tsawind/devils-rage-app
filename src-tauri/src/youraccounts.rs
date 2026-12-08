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

use crate::launch::{SeatAccount, SeatData, SeatGroup, SeatLogin, SeatMember};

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
    store.synced_at = seat.synced_at;
    let local_accounts: Vec<SeatAccount> = store.accounts.drain(..).filter(|a| a.id >= LOCAL_BASE).collect();
    store.accounts = seat.accounts.clone();
    for a in local_accounts {
        if !store.accounts.iter().any(|x| x.nickname == a.nickname) {
            store.accounts.push(a);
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
