//! 8 Dec (Tsa: "clean up my files and make that whole process much easier and cleaner"): the
//! Tidy page (Client setups → Tidy). Built from the nightbird audit (claude/tidy-page-spec.md).
//!
//! It lists, with size, files, last change and why it's there:
//! 1. profiles in use (from Your accounts and the launch groups' profiles), locked;
//! 2. profiles nothing points at;
//! 3. the app's own backups beside the profiles (and in the one backup place from now on);
//! 4. snapshots, per profile;
//! 5. other old copies in EVE's settings folder (never the live `cache`, `settings` or
//!    `planetscan`);
//! 6. recordings (Videos, Pictures, Scans in the app's folder, the chosen folder and Peepshow's).
//!
//! Ticked ones are zipped into one archive (checked before the originals go to the Recycle Bin)
//! or moved to the Recycle Bin. Nothing is deleted for good here. Only direct children of the
//! folders above are ever touched, never through a link, and "in use" is checked again at the
//! moment of acting. Profiles only with every EVE client and the launcher closed.

use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use tauri::AppHandle;

/// 8 Dec: the one place for the app's backups (before edit, replaced, removed, whole-PC), beside
/// the profiles but under a name the launcher ignores. Older ones stay where they were (Put back
/// still finds them).
pub const BACKUPS: &str = "Devils Rage backups";

/// The backup place in EVE's settings folder (made when needed).
pub fn backups_dir(root: &Path) -> Result<PathBuf, String> {
    let dir = root.join(BACKUPS);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// Folder names in EVE's settings folder that are the app's own backups.
const APP_BACKUP_PREFIXES: &[&str] = &["Devils Rage before edit", "Devils Rage before template copy", "Devils Rage replaced", "Devils Rage backup", "Devils Rage removed", "Devils Rage archive", "Devils Rage archived characters"];

/// Never listed: EVE's own live folders, and the app's places listed by their contents instead.
const LEAVE_OUT: &[&str] = &["cache", "settings", "planetscan", crate::snapshots::SNAPSHOTS, BACKUPS];

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Item {
    /// "inuse", "unused", "appbackups", "snapshots", "other", "recordings".
    pub group: &'static str,
    pub name: String,
    pub path: String,
    pub size: u64,
    pub files: u64,
    /// Last change (ms).
    pub modified: u64,
    pub why: String,
    pub locked: bool,
    /// Can be zipped (recordings only go to the Recycle Bin).
    pub zip: bool,
}

// ---- Which profiles are in use (plain, tested) ------------------------------------------------

/// Profiles in use and why: each account's own profile, every launch group's profile and each
/// member's own profile in a group, and always Default (the launcher's).
pub fn in_use(accounts: &[(String, Option<String>)], prefs: &serde_json::Value, group_names: &HashMap<String, String>) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut add = |profile: &str, why: String| {
        let p = profile.trim();
        if !p.is_empty() && crate::profiles::safe_name(p) {
            let list = out.entry(p.to_string()).or_default();
            if !list.contains(&why) {
                list.push(why);
            }
        }
    };
    add("Default", "the EVE launcher's default profile".into());
    for (nickname, profile) in accounts {
        if let Some(p) = profile {
            add(p, format!("account {nickname}'s own profile"));
        }
    }
    if let Some(groups) = prefs.get("groups").and_then(|g| g.as_object()) {
        for (id, g) in groups {
            let name = group_names.get(id).cloned().unwrap_or_else(|| format!("launch group {id}"));
            if let Some(p) = g.get("launcher_profile").and_then(|v| v.as_str()) {
                add(p, format!("{name}'s profile"));
            }
            if let Some(members) = g.get("member_profiles").and_then(|v| v.as_object()) {
                for (who, p) in members {
                    if let Some(p) = p.as_str() {
                        let who = who.strip_prefix("login:").map_or(who.clone(), |n| format!("{n}'s login screen"));
                        add(p, format!("{who} in {name}"));
                    }
                }
            }
        }
    }
    out
}

/// Which group an entry in EVE's settings folder goes in (None: left out).
pub fn classify(name: &str, is_dir: bool, used: &BTreeMap<String, Vec<String>>) -> Option<&'static str> {
    if LEAVE_OUT.iter().any(|l| l.eq_ignore_ascii_case(name)) {
        return None;
    }
    if is_dir {
        if let Some(p) = crate::profiles::profile_of(name) {
            return Some(if used.contains_key(p) { "inuse" } else { "unused" });
        }
        if name.starts_with("settings_") {
            // An odd name the launcher may still list: never touched.
            return None;
        }
        if APP_BACKUP_PREFIXES.iter().any(|p| name.starts_with(p)) {
            return Some("appbackups");
        }
    }
    Some("other")
}

/// One folder name, nothing that climbs out.
fn plain(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\']) && name != "." && name != ".." && !name.contains("..")
}

// ---- Sizes (never through a link) ---------------------------------------------------------------

/// (bytes, files, newest change ms) of a file or a folder and everything in it. Links are skipped.
pub fn measure(path: &Path) -> (u64, u64, u64) {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return (0, 0, 0) };
    let changed = |m: &std::fs::Metadata| m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
    if meta.file_type().is_symlink() {
        return (0, 0, 0);
    }
    if meta.is_file() {
        return (meta.len(), 1, changed(&meta));
    }
    let (mut size, mut files, mut newest) = (0u64, 0u64, changed(&meta));
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let Ok(m) = std::fs::symlink_metadata(entry.path()) else { continue };
            if m.file_type().is_symlink() {
                continue;
            }
            if m.is_dir() {
                stack.push(entry.path());
            } else {
                size += m.len();
                files += 1;
                newest = newest.max(changed(&m));
            }
        }
    }
    (size, files, newest)
}

// ---- The scan ----------------------------------------------------------------------------------

/// Recordings folders: (path, why), the app's own and the chosen one, plus Peepshow's Videos.
fn recording_dirs(app: &AppHandle) -> Vec<(PathBuf, String)> {
    let mut roots: Vec<(PathBuf, &str)> = Vec::new();
    if let Ok((picked, _)) = crate::devrec::root(app) {
        roots.push((picked, "the recordings folder"));
    }
    if let Some(beside) = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)) {
        roots.push((beside, "the app's own folder"));
    }
    if let Some(pp) = crate::shared::find_exe(true).and_then(|e| e.parent().map(PathBuf::from)) {
        roots.push((pp, "Devil's Peepshow's folder"));
    }
    let mut out: Vec<(PathBuf, String)> = Vec::new();
    for (root, what) in roots {
        for kind in ["Videos", "Pictures", "Scans"] {
            let dir = root.join(kind);
            if dir.is_dir() && !out.iter().any(|(d, _)| same(d, &dir)) {
                out.push((dir, format!("{kind} in {what}")));
            }
        }
    }
    out
}

fn same(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().trim_end_matches(['\\', '/']).eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches(['\\', '/']))
}

fn used_now(app: &AppHandle) -> BTreeMap<String, Vec<String>> {
    let seat = crate::launch::load_seat(app);
    let accounts: Vec<(String, Option<String>)> = seat.accounts.iter().map(|a| (a.nickname.clone(), a.profile.clone())).collect();
    let names: HashMap<String, String> = seat.groups.iter().map(|g| (g.id.to_string(), g.name.clone())).collect();
    let prefs = crate::shared::app_config(app, "seat-group-prefs.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(serde_json::Value::Null);
    in_use(&accounts, &prefs, &names)
}

pub fn scan(app: &AppHandle) -> Result<Vec<Item>, String> {
    let root = crate::profiles::root()?;
    let used = used_now(app);
    let mut items = Vec::new();
    for entry in std::fs::read_dir(&root).map_err(|e| e.to_string())?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        let Some(group) = classify(&name, meta.is_dir(), &used) else { continue };
        let (size, files, modified) = measure(&entry.path());
        let why = match group {
            "inuse" => used.get(crate::profiles::profile_of(&name).unwrap_or("")).map(|w| w.join(", ")).unwrap_or_default(),
            "unused" => "No account or launch group here uses it. The launcher may still pick it for an account: check there before removing.".into(),
            "appbackups" => "A copy the app made before changing a profile (or an old archive).".into(),
            _ => "Not made by the app: an old copy, a template or a tool.".into(),
        };
        items.push(Item { group, name, path: entry.path().display().to_string(), size, files, modified, why, locked: group == "inuse", zip: true });
    }
    // The one backup place: its contents.
    for entry in std::fs::read_dir(root.join(BACKUPS)).into_iter().flatten().flatten() {
        let (size, files, modified) = measure(&entry.path());
        items.push(Item { group: "appbackups", name: format!("{BACKUPS}\\{}", entry.file_name().to_string_lossy()), path: entry.path().display().to_string(), size, files, modified, why: "A copy the app made before changing a profile.".into(), locked: false, zip: true });
    }
    // Snapshots, per profile.
    for entry in std::fs::read_dir(root.join(crate::snapshots::SNAPSHOTS)).into_iter().flatten().flatten() {
        if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let profile = entry.file_name().to_string_lossy().to_string();
        let count = std::fs::read_dir(entry.path()).into_iter().flatten().flatten().filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false)).count();
        let (size, files, modified) = measure(&entry.path());
        let why = format!("{count} snapshot{} of settings_{profile}{}", if count == 1 { "" } else { "s" }, if used.contains_key(&profile) { "" } else { " (a profile nothing uses now)" });
        items.push(Item { group: "snapshots", name: format!("{}\\{profile}", crate::snapshots::SNAPSHOTS), path: entry.path().display().to_string(), size, files, modified, why, locked: false, zip: true });
    }
    // Recordings.
    for (dir, why) in recording_dirs(app) {
        let (size, files, modified) = measure(&dir);
        items.push(Item { group: "recordings", name: dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), path: dir.display().to_string(), size, files, modified, why, locked: false, zip: false });
    }
    Ok(items)
}

#[tauri::command]
pub async fn tidy_scan(app: AppHandle) -> Result<serde_json::Value, String> {
    let root = crate::profiles::root()?;
    let items = scan(&app)?;
    let (clients, launcher) = crate::pcaccounts::eve_running();
    Ok(serde_json::json!({
        "root": root.display().to_string(),
        "items": items,
        "clientsOpen": clients,
        "launcherOpen": launcher,
    }))
}

// ---- Acting ------------------------------------------------------------------------------------

/// The items behind the paths the page sent, from a fresh scan: anything not listed, or locked
/// now, is refused.
fn pick(app: &AppHandle, paths: &[String]) -> Result<Vec<Item>, String> {
    if paths.is_empty() {
        return Err("Nothing ticked.".into());
    }
    let now = scan(app)?;
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for p in paths {
        let item = now.iter().find(|i| i.path == *p).ok_or_else(|| format!("{p} isn't on the list any more: look again."))?;
        if item.locked {
            return Err(format!("{} is in use ({}): it stays.", item.name, item.why));
        }
        let path = Path::new(&item.path);
        if !path.file_name().map(|n| plain(&n.to_string_lossy())).unwrap_or(false) {
            return Err(format!("{} isn't something Tidy can move.", item.name));
        }
        if std::fs::symlink_metadata(path).map(|m| m.file_type().is_symlink()).unwrap_or(true) {
            return Err(format!("{} is a link or gone: left alone.", item.name));
        }
        if seen.insert(item.path.clone()) {
            out.push(item.clone());
        }
    }
    if out.iter().any(|i| i.group == "unused" || i.group == "other") {
        crate::pcaccounts::require_eve_closed()?;
    }
    Ok(out)
}

fn total(items: &[Item]) -> (u64, u64) {
    items.iter().fold((0, 0), |(s, f), i| (s + i.size, f + i.files))
}

pub fn human(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} KB", b / 1e3)
    } else {
        format!("{bytes} bytes")
    }
}

/// Move the ticked ones to the Recycle Bin.
#[tauri::command]
pub async fn tidy_recycle(app: AppHandle, paths: Vec<String>) -> Result<String, String> {
    let items = pick(&app, &paths)?;
    let (size, files) = total(&items);
    imp::recycle(&items.iter().map(|i| PathBuf::from(&i.path)).collect::<Vec<_>>())?;
    log::info!("tidy: {} item(s) to the Recycle Bin ({}, {files} files): {}", items.len(), human(size), items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join(", "));
    Ok(format!("Moved {} to the Recycle Bin ({}, {files} files). Empty the Recycle Bin to get the space back, or put them back from there.", plural(items.len(), "item"), human(size)))
}

fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Zip the ticked ones into one archive in the backup place; once the archive is checked (every
/// file in it), the originals go to the Recycle Bin.
#[tauri::command]
pub async fn tidy_zip(app: AppHandle, paths: Vec<String>) -> Result<String, String> {
    let items = pick(&app, &paths)?;
    if let Some(r) = items.iter().find(|i| !i.zip) {
        return Err(format!("{} is recordings: those go to the Recycle Bin, not into an archive (video doesn't shrink).", r.name));
    }
    let root = crate::profiles::root()?;
    let secs = crate::youraccounts::now();
    let stamp = crate::profiles::backup_name(secs, 0).trim_start_matches(crate::profiles::BACKUP_PREFIX).to_string();
    let zip = free(&backups_dir(&root)?, &format!("Tidy {stamp} UTC"), "zip");
    let sources: Vec<PathBuf> = items.iter().map(|i| PathBuf::from(&i.path)).collect();
    let (size, files) = total(&items);
    let in_zip = imp::zip(&sources, &zip)?;
    if in_zip != files {
        let _ = std::fs::remove_file(&zip);
        return Err(format!("The archive held {in_zip} of {files} files, so nothing was moved (the archive was removed). Try again, or use the Recycle Bin."));
    }
    imp::recycle(&sources)?;
    let zipped = std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0);
    log::info!("tidy: zipped {} item(s) ({files} files, {}) into {} ({}); originals to the Recycle Bin", items.len(), human(size), zip.display(), human(zipped));
    Ok(format!(
        "Zipped {} ({files} files, {}) into “{}” ({}), checked, and moved the originals to the Recycle Bin.",
        plural(items.len(), "item"),
        human(size),
        zip.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        human(zipped)
    ))
}

fn free(dir: &Path, base: &str, ext: &str) -> PathBuf {
    let mut path = dir.join(format!("{base}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{base} ({n}).{ext}"));
        n += 1;
    }
    path
}

// ---- Snapshot retention ------------------------------------------------------------------------

/// One snapshot as retention sees it: (folder, when ms, removable). Removable: the app's own
/// (automatic or daily) with no note. Snapshots you took, or with a note, are never removed.
pub fn to_remove(mut snaps: Vec<(String, u64, bool)>, keep: usize) -> Vec<String> {
    snaps.sort_by(|a, b| b.1.cmp(&a.1).then(b.0.cmp(&a.0)));
    snaps.into_iter().filter(|s| s.2).skip(keep).map(|s| s.0).collect()
}

/// Keep the newest `keep` of the app's own snapshots per profile; older ones to the Recycle Bin.
#[tauri::command]
pub async fn tidy_keep_snapshots(keep: usize) -> Result<String, String> {
    let keep = keep.clamp(1, 100);
    let base = crate::profiles::root()?.join(crate::snapshots::SNAPSHOTS);
    let mut gone: Vec<PathBuf> = Vec::new();
    for profile in std::fs::read_dir(&base).into_iter().flatten().flatten() {
        if !profile.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let mut snaps = Vec::new();
        for snap in std::fs::read_dir(profile.path()).into_iter().flatten().flatten() {
            if !snap.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let info: serde_json::Value = std::fs::read_to_string(snap.path().join("snapshot.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(serde_json::Value::Null);
            let note = info.get("note").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let auto = info.get("auto").and_then(|v| v.as_bool()).unwrap_or(false) || info.get("daily").and_then(|v| v.as_bool()).unwrap_or(false);
            let at = info.get("at").and_then(|v| v.as_u64()).unwrap_or(0);
            // A note the app writes itself ("before deleting the folder") still counts as the app's.
            let app_note = note.is_empty() || note.starts_with("before ");
            snaps.push((snap.file_name().to_string_lossy().to_string(), at, auto && app_note));
        }
        for name in to_remove(snaps, keep) {
            gone.push(profile.path().join(name));
        }
    }
    if gone.is_empty() {
        return Ok(format!("Nothing to remove: no profile has more than {keep} of the app's own snapshots."));
    }
    imp::recycle(&gone)?;
    log::info!("tidy: {} old automatic snapshot(s) to the Recycle Bin (kept the newest {keep} per profile)", gone.len());
    Ok(format!("Moved {} to the Recycle Bin. Each profile keeps its newest {keep} automatic ones, and every snapshot you took yourself.", plural(gone.len(), "old automatic snapshot")))
}

/// To the Recycle Bin, for other pages (Client settings' old character files).
pub fn recycle(paths: &[PathBuf]) -> Result<(), String> {
    imp::recycle(paths)
}

#[cfg(windows)]
mod imp {
    use std::path::{Path, PathBuf};

    /// To the Recycle Bin (Explorer's own delete, undoable), all at once.
    pub fn recycle(paths: &[PathBuf]) -> Result<(), String> {
        use windows_sys::Win32::UI::Shell::{SHFileOperationW, SHFILEOPSTRUCTW};
        if paths.is_empty() {
            return Ok(());
        }
        // A list of paths, each ending in a nul, the list ending in another.
        let mut from: Vec<u16> = Vec::new();
        for p in paths {
            from.extend(p.as_os_str().to_string_lossy().encode_utf16());
            from.push(0);
        }
        from.push(0);
        const FO_DELETE: u32 = 3;
        const FOF_SILENT: u32 = 0x0004;
        const FOF_NOCONFIRMATION: u32 = 0x0010;
        const FOF_ALLOWUNDO: u32 = 0x0040;
        const FOF_NOERRORUI: u32 = 0x0400;
        let mut op = SHFILEOPSTRUCTW {
            hwnd: std::ptr::null_mut(),
            wFunc: FO_DELETE as _,
            pFrom: from.as_ptr(),
            pTo: std::ptr::null(),
            fFlags: (FOF_SILENT | FOF_NOCONFIRMATION | FOF_ALLOWUNDO | FOF_NOERRORUI) as _,
            fAnyOperationsAborted: 0,
            hNameMappings: std::ptr::null_mut(),
            lpszProgressTitle: std::ptr::null(),
        };
        // SAFETY: a correctly filled struct; the path list lives until the call returns.
        let code = unsafe { SHFileOperationW(&mut op) };
        if code != 0 || op.fAnyOperationsAborted != 0 {
            return Err(format!("Windows couldn't move everything to the Recycle Bin (code {code}); what's left is still where it was."));
        }
        Ok(())
    }

    /// Zip `sources` (files or folders, each under its own name) into `zip` with .NET's zip, and
    /// count the files in it afterwards.
    pub fn zip(sources: &[PathBuf], zip: &Path) -> Result<u64, String> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let work = std::env::temp_dir().join(format!("devils-rage-tidy-{}", std::process::id()));
        std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        let list = work.join("sources.txt");
        let text: String = sources.iter().map(|s| format!("{}\n", s.display())).collect();
        std::fs::write(&list, text).map_err(|e| e.to_string())?;
        let script = work.join("zip.ps1");
        std::fs::write(&script, SCRIPT).map_err(|e| e.to_string())?;
        let out = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script)
            .arg("-List")
            .arg(&list)
            .arg("-Dest")
            .arg(zip)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| e.to_string());
        let _ = std::fs::remove_dir_all(&work);
        let out = out?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("Making the archive failed").to_string());
        }
        String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| l.trim().parse::<u64>().ok()).last().ok_or_else(|| "The archive couldn't be checked.".to_string())
    }

    /// Every file under each source (links skipped), named from the source's own name down; then
    /// the number of files in the finished archive.
    const SCRIPT: &str = r#"param([string]$List, [string]$Dest)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::Open($Dest, 'Create')
try {
  foreach ($src in (Get-Content -LiteralPath $List -Encoding UTF8)) {
    if (-not $src) { continue }
    $item = Get-Item -LiteralPath $src -Force
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { continue }
    $base = Split-Path -LiteralPath $src -Parent
    if (-not $item.PSIsContainer) {
      [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $item.FullName, $item.Name, 'Optimal')
      continue
    }
    $stack = New-Object System.Collections.Stack
    $stack.Push($item)
    while ($stack.Count -gt 0) {
      $dir = $stack.Pop()
      foreach ($child in (Get-ChildItem -LiteralPath $dir.FullName -Force)) {
        if ($child.Attributes -band [IO.FileAttributes]::ReparsePoint) { continue }
        if ($child.PSIsContainer) { $stack.Push($child); continue }
        $rel = $child.FullName.Substring($base.Length).TrimStart('\')
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $child.FullName, $rel, 'Optimal')
      }
    }
  }
} finally { $zip.Dispose() }
$check = [IO.Compression.ZipFile]::OpenRead($Dest)
try { ($check.Entries | Where-Object { $_.Name -ne '' }).Count } finally { $check.Dispose() }
"#;
}

#[cfg(not(windows))]
mod imp {
    use std::path::{Path, PathBuf};
    pub fn recycle(_paths: &[PathBuf]) -> Result<(), String> {
        Err("Only on Windows.".into())
    }
    pub fn zip(_sources: &[PathBuf], _zip: &Path) -> Result<u64, String> {
        Err("Only on Windows.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accounts() -> Vec<(String, Option<String>)> {
        (1..=33).map(|n| (format!("{n:02}"), Some(n.to_string()))).collect()
    }

    fn prefs() -> serde_json::Value {
        serde_json::json!({ "groups": {
            "20": { "launcher_profile": "DailyLogin" },
            "21": { "launcher_profile": "PI1", "member_profiles": { "Tsawind Gallente": "1" } },
            "22": { "launcher_profile": "PI2", "member_profiles": { "Darkness Holder": "Scan", "login:02": "2" } },
            "23": { "launcher_profile": "PI3" },
            "24": { "order": ["a"] }
        }})
    }

    #[test]
    fn nightbirds_profiles_in_use_are_38_plus_default() {
        let names: HashMap<String, String> = [("22".to_string(), "PI 2".to_string())].into();
        let used = in_use(&accounts(), &prefs(), &names);
        assert_eq!(used.len(), 39, "{:?}", used.keys().collect::<Vec<_>>());
        for p in ["1", "33", "DailyLogin", "PI1", "PI2", "PI3", "Scan", "Default"] {
            assert!(used.contains_key(p), "{p} should be in use");
        }
        assert!(used["Scan"][0].contains("Darkness Holder in PI 2"));
        assert!(used["2"].iter().any(|w| w.contains("02's login screen in PI 2")));
        for p in ["Alphas", "RollFleet", "Standard", "Test01", "tsawind"] {
            assert!(!used.contains_key(p), "{p} is unused");
        }
    }

    #[test]
    fn folders_land_in_the_right_group() {
        let used = in_use(&accounts(), &prefs(), &HashMap::new());
        assert_eq!(classify("settings_1", true, &used), Some("inuse"));
        assert_eq!(classify("settings_Default", true, &used), Some("inuse"));
        assert_eq!(classify("settings_Alphas", true, &used), Some("unused"));
        assert_eq!(classify("Devils Rage before edit settings_PI1 1796146189", true, &used), Some("appbackups"));
        assert_eq!(classify("Devils Rage backup 2026-11-02 2352 UTC", true, &used), Some("appbackups"));
        assert_eq!(classify("Devils Rage archive", true, &used), Some("appbackups"));
        assert_eq!(classify("backup 4-9-2024", true, &used), Some("other"));
        assert_eq!(classify("Tsawind Template 4-9-2024 core_char_1793390976.dat", false, &used), Some("other"));
        // EVE's live folders and the app's places are never listed themselves.
        assert_eq!(classify("cache", true, &used), None);
        assert_eq!(classify("settings", true, &used), None);
        assert_eq!(classify("planetscan", true, &used), None);
        assert_eq!(classify("Devils Rage snapshots", true, &used), None);
        assert_eq!(classify("Devils Rage backups", true, &used), None);
        // A settings_ name the launcher may list but isn't a safe profile name: left alone.
        assert_eq!(classify("settings_odd name", true, &used), None);
    }

    #[test]
    fn retention_keeps_the_newest_and_every_noted_one() {
        let snaps = vec![
            ("a".to_string(), 1, true),
            ("b".to_string(), 2, true),
            ("mine".to_string(), 3, false),
            ("c".to_string(), 4, true),
            ("d".to_string(), 5, true),
        ];
        let gone = to_remove(snaps, 2);
        assert_eq!(gone, vec!["b".to_string(), "a".to_string()]);
        assert!(to_remove(vec![("x".into(), 1, false)], 0).is_empty());
    }

    #[test]
    fn names_never_climb_out() {
        assert!(plain("Devils Rage backup 2026-11-02 2352 UTC"));
        assert!(!plain(".."));
        assert!(!plain("a\\b"));
        assert!(!plain(""));
    }

    #[test]
    fn sizes_skip_nothing_real() {
        let dir = std::env::temp_dir().join(format!("tidy-measure-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.dat"), vec![0u8; 100]).unwrap();
        std::fs::write(dir.join("sub").join("b.dat"), vec![0u8; 50]).unwrap();
        let (size, files, _) = measure(&dir);
        assert_eq!((size, files), (150, 2));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(human(1_500_000), "1.5 MB");
    }
}
