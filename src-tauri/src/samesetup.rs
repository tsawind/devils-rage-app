//! 1 Jan 2027: Same setup. Make clients' in-game setups the same, part by part (parts.rs), from one
//! character's files or from a setup somebody shared; see which drifted since; and take it back.
//!
//! Before anything is written: no client may be using the profiles (a running client writes its own
//! copy back when it closes), each profile is snapshotted, and every file is read back and checked
//! before it takes the old one's place. Undo puts the snapshots back.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};
use tauri::AppHandle;

use crate::blueraw::{self, File};
use crate::parts::{self, In, Part, Taken, PARTS};

/// A client: a character in one profile folder.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Client {
    pub profile: String,
    pub character: u64,
}

/// Where a setup comes from.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase", tag = "kind")]
pub enum Source {
    Client(Client),
    /// A setup kept on this PC (made here, sent by a friend, or from the corp), by its file name.
    Setup { file: String },
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// A source opened: its files' parts, and the client size the layout is for.
struct Opened {
    account: Vec<(&'static Part, Taken)>,
    character: Vec<(&'static Part, Taken)>,
    size: Option<(i64, i64)>,
    /// The client itself, so it isn't written over by itself.
    own: Option<Client>,
}

fn dir_of(profile: &str) -> Result<PathBuf, String> {
    if !crate::profiles::safe_name(profile) {
        return Err(format!("{profile} isn't a profile name"));
    }
    let dir = crate::profiles::root()?.join(format!("settings_{profile}"));
    if dir.is_dir() { Ok(dir) } else { Err(format!("settings_{profile} doesn't exist")) }
}

fn read(path: &Path) -> Result<File, String> {
    blueraw::parse(&std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?).map_err(|e| format!("{}: {e}", path.display()))
}

/// Which account each character on this PC is on.
fn owners() -> BTreeMap<u64, u64> {
    let found = crate::pcaccounts::deduce(&crate::launch::launcher_accounts(), &crate::pcaccounts::folders());
    found.into_iter().flat_map(|(user, a)| a.characters.into_iter().map(move |(c, _)| (c, user))).collect()
}

/// The account file a character uses in a profile: its account's, else the only one there.
fn account_file(dir: &Path, character: u64, owners: &BTreeMap<u64, u64>) -> Option<PathBuf> {
    if let Some(user) = owners.get(&character) {
        let file = dir.join(format!("core_user_{user}.dat"));
        if file.is_file() {
            return Some(file);
        }
    }
    let users: Vec<_> = crate::profiles::entries_in(dir, crate::profiles::settings_file).into_iter().filter(|e| e.kind == crate::profiles::Kind::User).collect();
    match users.as_slice() {
        [one] if !owners.contains_key(&character) => Some(dir.join(&one.file)),
        _ => None,
    }
}

fn all_of(file: &File, of: In) -> Vec<(&'static Part, Taken)> {
    PARTS.iter().filter(|p| p.file == of).map(|p| (p, parts::take(file, p, None))).collect()
}

/// The size (in EVE's own units) a profile's clients open at.
fn client_size(dir: &Path) -> Option<(i64, i64)> {
    let yaml = std::fs::read_to_string(dir.join("core_public__.yaml")).ok()?;
    let c = crate::simulator::client_of(&yaml);
    Some((c["uiWidth"].as_i64()?, c["uiHeight"].as_i64()?)).filter(|(w, h)| *w > 200 && *h > 200)
}

fn open(from: &Source) -> Result<Opened, String> {
    match from {
        Source::Client(c) => {
            let dir = dir_of(&c.profile)?;
            let character = dir.join(format!("core_char_{}.dat", c.character));
            if !character.is_file() {
                return Err("That character has no settings in that profile yet: log it in once, set it up, and quit.".into());
            }
            let account = account_file(&dir, c.character, &owners());
            Ok(Opened {
                account: account.map(|p| read(&p)).transpose()?.map(|f| all_of(&f, In::Account)).unwrap_or_default(),
                character: all_of(&read(&character)?, In::Character),
                size: client_size(&dir),
                own: Some(c.clone()),
            })
        }
        Source::Setup { file } => {
            let setup = Setup::load(file)?;
            let of = |text: &str, of: In| -> Result<Vec<(&'static Part, Taken)>, String> {
                if text.is_empty() {
                    return Ok(Vec::new());
                }
                parts::unpack(&base64::engine::general_purpose::STANDARD.decode(text).map_err(|_| "the setup file is damaged")?, of)
            };
            Ok(Opened { account: of(&setup.account, In::Account)?, character: of(&setup.character, In::Character)?, size: setup.size, own: None })
        }
    }
}

impl Opened {
    fn of(&self, file: In) -> &[(&'static Part, Taken)] {
        match file {
            In::Account => &self.account,
            In::Character => &self.character,
        }
    }

    fn part(&self, id: &str) -> Option<&(&'static Part, Taken)> {
        self.account.iter().chain(&self.character).find(|(p, _)| p.id == id)
    }
}

/// The window layout for a client of another size.
fn fit(part: &Part, taken: &Taken, from: Option<(i64, i64)>, to: Option<(i64, i64)>) -> Result<Taken, String> {
    match (part.id, from, to) {
        ("windows", Some(a), Some(b)) if a != b => {
            let mut file = File::empty();
            parts::put(&mut file, part, taken)?;
            Ok(parts::take(&file, part, Some(b)))
        }
        _ => Ok(taken.clone()),
    }
}

// ------------------------------------------------------------------ looking

#[tauri::command]
pub async fn same_look(from: Source, clients: Vec<Client>, fitted: bool) -> Result<Json, String> {
    let source = open(&from)?;
    let owners = owners();
    let mut accounts: BTreeMap<PathBuf, Result<File, String>> = BTreeMap::new();
    let mut rows = Vec::new();
    for c in clients.iter().take(200) {
        let row = (|| -> Result<Json, String> {
            let dir = dir_of(&c.profile)?;
            let size = client_size(&dir);
            let character = dir.join(format!("core_char_{}.dat", c.character));
            let mine = if character.is_file() { Some(read(&character)?) } else { None };
            let account = account_file(&dir, c.character, &owners);
            if let Some(p) = &account {
                accounts.entry(p.clone()).or_insert_with(|| read(p));
            }
            let theirs = match account.as_ref().map(|p| &accounts[p]) {
                Some(Ok(f)) => Some(f),
                Some(Err(e)) => return Err(e.clone()),
                None => None,
            };
            let mut differ = serde_json::Map::new();
            for (part, want) in source.account.iter().chain(&source.character) {
                let file = if part.file == In::Account { theirs } else { mine.as_ref() };
                let want = if fitted { fit(part, want, source.size, size)? } else { want.clone() };
                differ.insert(part.id.into(), file.map_or(Json::Null, |f| json!(parts::differs(part, &want, &parts::take(f, part, None)))));
            }
            Ok(json!({ "size": size, "parts": differ, "account": account.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()), "itself": source.own.as_ref() == Some(c) }))
        })();
        let mut row = row.unwrap_or_else(|e| json!({ "error": e }));
        row["profile"] = json!(c.profile);
        row["character"] = json!(c.character);
        rows.push(row);
    }
    let has: serde_json::Map<String, Json> = source.account.iter().chain(&source.character).map(|(p, t)| (p.id.into(), json!(t.len()))).collect();
    Ok(json!({ "size": source.size, "has": has, "clients": rows, "clientsOpen": crate::profiles::clients_open() }))
}

/// Every part, for the pages.
#[tauri::command]
pub fn same_parts() -> Json {
    json!(PARTS.iter().map(|p| json!({ "id": p.id, "label": p.label, "hint": p.hint, "file": p.file, "usual": p.usual, "share": p.share })).collect::<Vec<_>>())
}

// ------------------------------------------------------------------ writing

/// Give a file these parts and write it, checked: what it got is what was asked for, its warp-to is
/// what it was, and EVE's reader reads it. The old file stays until the new one is whole.
pub fn write_parts(path: &Path, parts_now: &[(&'static Part, Taken)]) -> Result<(), String> {
    let mut file = read(path)?;
    let warp = parts::warp_to(&file);
    for (part, taken) in parts_now {
        parts::put(&mut file, part, taken)?;
    }
    let bytes = file.write();
    let back = blueraw::parse(&bytes)?;
    crate::blue::read(&bytes)?;
    if parts::warp_to(&back) != warp {
        return Err("the default warp-to distance would change: not written".into());
    }
    for (part, taken) in parts_now {
        if parts::plain(&parts::take(&back, part, None)) != parts::plain(taken) {
            return Err(format!("{} didn't read back the same: not written", part.label));
        }
    }
    let tmp = path.with_extension("dr-new");
    std::fs::write(&tmp, &bytes).and_then(|()| std::fs::rename(&tmp, path)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })
}

#[derive(Debug, Serialize, Deserialize)]
struct Undo {
    at: u64,
    what: String,
    /// (profile, its snapshot from before).
    profiles: Vec<(String, String)>,
}

fn undo_file() -> Option<PathBuf> {
    crate::shared::app_local("same-setup-undo.json")
}

#[tauri::command]
pub async fn same_write(from: Source, clients: Vec<Client>, parts_ids: Vec<String>, fitted: bool, what: String) -> Result<Json, String> {
    let source = open(&from)?;
    let wanted: Vec<&(&'static Part, Taken)> = parts_ids.iter().filter_map(|id| source.part(id)).collect();
    if wanted.is_empty() {
        return Err("Tick at least one part.".into());
    }
    let targets: BTreeSet<&Client> = clients.iter().filter(|c| source.own.as_ref() != Some(c)).collect();
    if targets.is_empty() {
        return Err("Pick at least one client to change.".into());
    }
    let owners = owners();
    let source_account = match &from {
        Source::Client(c) => account_file(&dir_of(&c.profile)?, c.character, &owners),
        Source::Setup { .. } => None,
    };
    // Every file, and what it gets.
    let mut jobs: Vec<(PathBuf, Vec<(&'static Part, Taken)>)> = Vec::new();
    let mut profiles: BTreeSet<String> = BTreeSet::new();
    let mut without: Vec<String> = Vec::new();
    for c in &targets {
        let dir = dir_of(&c.profile)?;
        let size = client_size(&dir);
        for of in [In::Account, In::Character] {
            let mine: Vec<(&'static Part, Taken)> = wanted.iter().filter(|(p, _)| p.file == of).map(|(p, t)| Ok((*p, if fitted { fit(p, t, source.size, size)? } else { t.clone() }))).collect::<Result<_, String>>()?;
            if mine.is_empty() {
                continue;
            }
            let path = match of {
                In::Account => account_file(&dir, c.character, &owners),
                In::Character => Some(dir.join(format!("core_char_{}.dat", c.character))).filter(|p| p.is_file()),
            };
            let Some(path) = path else {
                without.push(format!("{} in {}", c.character, c.profile));
                continue;
            };
            if Some(&path) == source_account.as_ref() || jobs.iter().any(|(p, _)| *p == path) {
                continue;
            }
            jobs.push((path, mine));
            profiles.insert(c.profile.clone());
        }
    }
    if jobs.is_empty() {
        return Err("Nothing to write: those clients have no settings of their own in that profile yet. Log each in once.".into());
    }
    for p in &profiles {
        crate::simulator::require_closed(p)?;
    }
    let mut undo = Undo { at: now_ms(), what: what.chars().take(120).collect(), profiles: Vec::new() };
    for p in &profiles {
        undo.profiles.push((p.clone(), crate::snapshots::auto_snapshot(p, "Before Same setup")?));
    }
    if let Some(f) = undo_file() {
        let _ = std::fs::write(f, serde_json::to_string(&undo).unwrap_or_default());
    }
    for (i, (path, mine)) in jobs.iter().enumerate() {
        if let Err(why) = write_parts(path, mine) {
            // All or nothing.
            for (done, _) in &jobs[..i] {
                put_back(done, &undo.profiles);
            }
            return Err(format!("Nothing changed. {why}"));
        }
    }
    log::info!("same setup: {} part(s) to {} file(s) in {} profile(s)", wanted.len(), jobs.len(), profiles.len());
    Ok(json!({ "files": jobs.len(), "profiles": profiles.len(), "without": without }))
}

/// One file as its profile's snapshot has it.
fn put_back(path: &Path, snapshots: &[(String, String)]) {
    let (Some(name), Some(dir)) = (path.file_name(), path.parent().and_then(|d| d.file_name()).map(|d| d.to_string_lossy().to_string())) else { return };
    let Some((profile, id)) = snapshots.iter().find(|(p, _)| dir == format!("settings_{p}")) else { return };
    if let Ok(root) = crate::profiles::root() {
        if let Err(e) = std::fs::copy(root.join(crate::snapshots::SNAPSHOTS).join(profile).join(id).join(name), path) {
            log::warn!("same setup: couldn't put {} back: {e}", path.display());
        }
    }
}

/// The last time something was written, if it can still be taken back.
#[tauri::command]
pub fn same_undo_look() -> Option<Json> {
    let undo: Undo = undo_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok())?;
    let root = crate::profiles::root().ok()?;
    let there = undo.profiles.iter().all(|(p, id)| root.join(crate::snapshots::SNAPSHOTS).join(p).join(id).is_dir());
    there.then(|| json!({ "at": undo.at, "what": undo.what, "profiles": undo.profiles.iter().map(|(p, _)| p).collect::<Vec<_>>() }))
}

#[tauri::command]
pub async fn same_undo() -> Result<String, String> {
    let undo: Undo = undo_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).ok_or("There's nothing to take back.")?;
    for (p, _) in &undo.profiles {
        crate::simulator::require_closed(p)?;
    }
    let root = crate::profiles::root()?;
    let mut files = 0;
    for (p, id) in &undo.profiles {
        let from = root.join(crate::snapshots::SNAPSHOTS).join(p).join(id);
        let to = dir_of(p)?;
        crate::snapshots::auto_snapshot(p, "Before taking Same setup back")?;
        // Only the settings files: what was written. Anything else in the profile stays.
        for entry in std::fs::read_dir(&from).map_err(|e| e.to_string())?.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if crate::profiles::settings_file(&name).is_some() {
                std::fs::copy(entry.path(), to.join(&name)).map_err(|e| format!("{name}: {e}"))?;
                files += 1;
            }
        }
    }
    if let Some(f) = undo_file() {
        let _ = std::fs::remove_file(f);
    }
    Ok(format!("Taken back: {files} files in {} profile{} are as they were.", undo.profiles.len(), if undo.profiles.len() == 1 { "" } else { "s" }))
}

// ------------------------------------------------------------------ setups to keep and share

const ENDING: &str = ".devilsetup";

/// A setup in a file: parts only, nothing that says whose it was except the name given to it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Setup {
    /// What kind of file this is, and its version.
    devils_setup: u32,
    name: String,
    note: String,
    made: u64,
    size: Option<(i64, i64)>,
    parts: Vec<String>,
    account: String,
    character: String,
}

fn setups_dir() -> Result<PathBuf, String> {
    let dir = crate::shared::app_local("setups").ok_or("no folder for setups")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn setup_path(file: &str) -> Result<PathBuf, String> {
    if file.contains(['/', '\\', ':']) || file.contains("..") || !file.ends_with(ENDING) {
        return Err("not a setup".into());
    }
    Ok(setups_dir()?.join(file))
}

/// "Tsa's stack #2" → a file name.
fn file_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { ' ' }).collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{}{ENDING}", if clean.is_empty() { "Setup".into() } else { clean.chars().take(60).collect::<String>() })
}

impl Setup {
    /// Read and checked: it says it's a setup, and every part in it is clean.
    fn from_bytes(bytes: &[u8]) -> Result<Setup, String> {
        if bytes.len() > 8_000_000 {
            return Err("too big to be a setup".into());
        }
        let setup: Setup = serde_json::from_slice(bytes).map_err(|_| "that isn't a setup file")?;
        if setup.devils_setup != 1 {
            return Err(if setup.devils_setup > 1 { "that setup was made by a newer version: update first" } else { "that isn't a setup file" }.into());
        }
        let b64 = base64::engine::general_purpose::STANDARD;
        for (text, of) in [(&setup.account, In::Account), (&setup.character, In::Character)] {
            if !text.is_empty() {
                parts::unpack(&b64.decode(text).map_err(|_| "the setup file is damaged")?, of)?;
            }
        }
        Ok(setup)
    }

    fn load(file: &str) -> Result<Setup, String> {
        Setup::from_bytes(&std::fs::read(setup_path(file)?).map_err(|_| "that setup is gone")?)
    }

    /// Kept on this PC under its name ("Name 2" when there's another by that name).
    fn keep(&self) -> Result<String, String> {
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        for n in 1..100 {
            let file = file_name(&if n == 1 { self.name.clone() } else { format!("{} {n}", self.name) });
            let path = setup_path(&file)?;
            if std::fs::read(&path).is_ok_and(|b| b == bytes) {
                return Ok(file);
            }
            if !path.exists() {
                std::fs::write(path, &bytes).map_err(|e| e.to_string())?;
                return Ok(file);
            }
        }
        Err("there are too many setups by that name".into())
    }
}

/// Make a setup from a client, to keep or share.
#[tauri::command]
pub async fn setup_make(from: Client, parts_ids: Vec<String>, name: String, note: String) -> Result<String, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("Give it a name.".into());
    }
    let source = open(&Source::Client(from))?;
    let b64 = base64::engine::general_purpose::STANDARD;
    let mut setup = Setup { devils_setup: 1, name: name.chars().take(60).collect(), note: note.trim().chars().take(300).collect(), made: now_ms(), size: source.size, ..Default::default() };
    for of in [In::Account, In::Character] {
        let some: Vec<(&'static Part, Taken)> = source.of(of).iter().filter(|(p, _)| parts_ids.iter().any(|id| id == p.id)).filter_map(|(p, t)| Some((*p, parts::for_others(p, t.clone())?))).filter(|(_, t)| !t.is_empty()).collect();
        if some.is_empty() {
            continue;
        }
        setup.parts.extend(some.iter().map(|(p, _)| p.id.to_string()));
        let text = b64.encode(parts::pack(&some)?);
        match of {
            In::Account => setup.account = text,
            In::Character => setup.character = text,
        }
    }
    if setup.parts.is_empty() {
        return Err("None of the ticked parts can go in a setup.".into());
    }
    // What goes out is what would be let in.
    Setup::from_bytes(&serde_json::to_vec(&setup).map_err(|e| e.to_string())?)?;
    setup.keep()
}

#[tauri::command]
pub async fn setups_kept() -> Result<Vec<Json>, String> {
    let mut out: Vec<(u64, Json)> = Vec::new();
    for entry in std::fs::read_dir(setups_dir()?).map_err(|e| e.to_string())?.flatten() {
        let file = entry.file_name().to_string_lossy().to_string();
        if !file.ends_with(ENDING) {
            continue;
        }
        match Setup::load(&file) {
            Ok(s) => out.push((s.made, json!({ "file": file, "name": s.name, "note": s.note, "made": s.made, "size": s.size, "parts": s.parts }))),
            Err(e) => out.push((0, json!({ "file": file, "name": file.trim_end_matches(ENDING), "error": e, "parts": [] }))),
        }
    }
    out.sort_by_key(|(made, _)| std::cmp::Reverse(*made));
    Ok(out.into_iter().map(|(_, j)| j).collect())
}

/// Forget a setup kept here (to the Recycle Bin).
#[tauri::command]
pub async fn setup_remove(file: String) -> Result<(), String> {
    crate::tidy::recycle(&[setup_path(&file)?])
}

/// A setup file from a friend.
#[tauri::command]
pub async fn setup_import(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let picked = tauri::async_runtime::spawn_blocking(move || app.dialog().file().add_filter("Devils setup", &["devilsetup"]).blocking_pick_file()).await.map_err(|e| e.to_string())?;
    let Some(picked) = picked else { return Ok(None) };
    let path = picked.into_path().map_err(|e| e.to_string())?;
    let setup = Setup::from_bytes(&std::fs::read(&path).map_err(|e| e.to_string())?)?;
    setup.keep().map(Some)
}

/// A setup saved where you like, to send to somebody.
#[tauri::command]
pub async fn setup_export(app: AppHandle, file: String) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let from = setup_path(&file)?;
    let picked = tauri::async_runtime::spawn_blocking(move || app.dialog().file().set_file_name(&file).add_filter("Devils setup", &["devilsetup"]).blocking_save_file()).await.map_err(|e| e.to_string())?;
    let Some(picked) = picked else { return Ok(None) };
    let to = picked.into_path().map_err(|e| e.to_string())?;
    std::fs::copy(&from, &to).map_err(|e| e.to_string())?;
    Ok(Some(to.display().to_string()))
}

// ------------------------------------------------------------------ with the corp, through SeAT

/// The corp's shared setups, and yours there. Only in the Devils app, signed in to SeAT.
#[tauri::command]
pub async fn setups_corp(app: AppHandle) -> Result<Json, String> {
    if crate::clienttools::on() {
        return Err("The corp's setups are in the Devils app.".into());
    }
    crate::seatapi::ensure_key(&app).await?;
    let all = crate::seatapi::get_json(&app, "files").await?;
    Ok(json!(all["files"].as_array().map(|f| f.iter().filter(|f| f["kind"] == "setup").cloned().collect::<Vec<_>>()).unwrap_or_default()))
}

#[tauri::command]
pub async fn setup_share(app: AppHandle, file: String) -> Result<String, String> {
    if crate::clienttools::on() {
        return Err("Sharing with the corp is in the Devils app.".into());
    }
    let setup = Setup::load(&file)?;
    crate::seatapi::ensure_key(&app).await?;
    let bytes = serde_json::to_vec(&setup).map_err(|e| e.to_string())?;
    let id = crate::seatapi::upload(&app, "setup", &file, &bytes).await?;
    let (status, body) = crate::seatapi::post_json(&app, &format!("files/{id}/share"), json!({ "shared": true })).await?;
    if status >= 300 {
        return Err(body["message"].as_str().unwrap_or("SeAT didn't share it").into());
    }
    Ok(format!("“{}” is shared with the corp.", setup.name))
}

/// Yours on SeAT: taken away there (what others already took stays theirs).
#[tauri::command]
pub async fn setup_unshare(app: AppHandle, id: u64) -> Result<(), String> {
    crate::seatapi::ensure_key(&app).await?;
    let (status, body) = crate::seatapi::post_json(&app, &format!("files/{id}/delete"), json!({})).await?;
    if status >= 300 { Err(body["message"].as_str().unwrap_or("SeAT didn't take it away").into()) } else { Ok(()) }
}

/// One of the corp's, kept on this PC (checked on the way in). Its file name here.
#[tauri::command]
pub async fn setup_fetch(app: AppHandle, id: u64) -> Result<String, String> {
    crate::seatapi::ensure_key(&app).await?;
    Setup::from_bytes(&crate::seatapi::download(&app, id).await?)?.keep()
}

// ------------------------------------------------------------------ a new launch group's profile

/// The account file that goes with a character in a profile folder.
pub fn account_beside(dir: &Path, character: u64) -> Option<PathBuf> {
    account_file(dir, character, &owners())
}

/// 1 Jan: in a profile folder being made (groupsetup.rs), each member keeps its own files and gets
/// these parts of the copy-from character's.
pub fn into_new_profile(building: &Path, base_char: &Path, base_user: Option<&Path>, ids: &[String], fitted: bool) -> Result<usize, String> {
    if ids.is_empty() {
        return Ok(0);
    }
    let wanted = |of: In| -> Vec<&'static Part> { PARTS.iter().filter(|p| p.file == of && ids.iter().any(|id| id == p.id)).collect() };
    let (from, to) = (base_char.parent().and_then(client_size), client_size(building));
    let mut done = 0;
    for (of, source) in [(In::Character, Some(base_char)), (In::Account, base_user)] {
        let (parts_now, Some(source)) = (wanted(of), source) else { continue };
        if parts_now.is_empty() {
            continue;
        }
        let source = read(source)?;
        let taken: Vec<(&'static Part, Taken)> = parts_now.iter().map(|p| { let t = parts::take(&source, p, None); Ok((*p, if fitted { fit(p, &t, from, to)? } else { t })) }).collect::<Result<_, String>>()?;
        let kind = if of == In::Character { crate::profiles::Kind::Char } else { crate::profiles::Kind::User };
        for e in crate::profiles::entries_in(building, crate::profiles::settings_file).into_iter().filter(|e| e.kind == kind) {
            write_parts(&building.join(&e.file), &taken)?;
            done += 1;
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_names_are_file_names() {
        assert_eq!(file_name("Tsa's stack #2"), "Tsa s stack 2.devilsetup");
        assert_eq!(file_name("../../x"), "x.devilsetup");
        assert_eq!(file_name("  "), "Setup.devilsetup");
        assert!(setup_path("..\\x.devilsetup").is_err());
        assert!(setup_path("x.exe").is_err());
    }

    #[test]
    fn only_setups_are_opened() {
        assert!(Setup::from_bytes(b"{}").is_err());
        assert!(Setup::from_bytes(br#"{"devils_setup":9}"#).unwrap_err().contains("newer"));
        assert!(Setup::from_bytes(br#"{"devils_setup":1,"name":"x","account":"bm9wZQ=="}"#).is_err());
        assert!(Setup::from_bytes(br#"{"devils_setup":1,"name":"x"}"#).is_ok());
    }
}
