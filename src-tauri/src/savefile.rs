//! 7 Dec (Tsa: "a save file or copy of our app that we could carry to another PC to load up all
//! our settings"): Save everything into one .zip in Documents\Devils Rage\Saves, and load one
//! on another PC.
//!
//! In it: both programs' settings (Roaming and the small files of Local: window spots, bars,
//! previews), Your accounts, and when ticked: the EVE settings profile folders (settings_*), the
//! spy / incognito list, and the EVE login names this PC saw. Never: anything from the
//! launcher's sign-in, the app's logs, recordings, or the big Assets copies (they come back from
//! SeAT). Zipped and unzipped by Windows' own PowerShell (nothing new to install).
//!
//! Loading backs up what's there first (Your accounts → Backups), and EVE's folders only while
//! no EVE client and no launcher is running (a running one writes its settings back when it
//! closes); an EVE folder already there is put aside, not overwritten.

use std::path::{Path, PathBuf};

/// What goes in, besides both programs' settings and Your accounts.
#[derive(Debug, Clone, Copy, Default, serde::Deserialize)]
pub struct Include {
    #[serde(default)]
    pub eve: bool,
    #[serde(default)]
    pub spies: bool,
    #[serde(default)]
    pub logins: bool,
}

/// Files never put in a save file: the spy list and login names unless asked for; logs,
/// recordings, backups and the Assets copies always.
pub fn leave_out(name: &str, include: Include) -> bool {
    let lower = name.to_lowercase();
    (!include.spies && lower == "incognito.json")
        || (!include.logins && (lower == "pc-account-info.json" || lower == "login-accounts.json" || lower == "last-logins.json"))
        || lower.starts_with("assets-snapshot")
        || lower == "seat-app-key.json"
        || lower.ends_with(".log")
        || lower.ends_with(".lock")
        || lower.ends_with(".saving")
        || lower.ends_with(".tmp")
        // safefile.rs' copies: never in a save file, whatever they're copies of.
        || lower.ends_with(".last")
        || lower.ends_with(".broken")
        || lower.contains(".json.new")
}

fn saves_dir() -> Result<PathBuf, String> {
    let dir = dirs::document_dir().ok_or("no Documents folder")?.join("Devils Rage").join("Saves");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// Copies the files (not folders) of `from` up to `max` bytes each into `to`. How many.
fn copy_files(from: &Path, to: &Path, include: Include, max: u64) -> usize {
    let Ok(entries) = std::fs::read_dir(from) else { return 0 };
    let _ = std::fs::create_dir_all(to);
    let mut n = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let ok = entry.metadata().is_ok_and(|m| m.is_file() && m.len() <= max);
        if ok && !leave_out(&name, include) && std::fs::copy(entry.path(), to.join(&name)).is_ok() {
            n += 1;
        }
    }
    n
}

/// An EVE settings folder's files that matter (no Browser cache).
fn copy_eve_folder(from: &Path, to: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(from) else { return 0 };
    let _ = std::fs::create_dir_all(to);
    let mut n = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let wanted = name.ends_with(".dat") || name.ends_with(".yaml") || name == "prefs.ini" || name == ".devilsrage-group";
        if wanted && entry.path().is_file() && std::fs::copy(entry.path(), to.join(&name)).is_ok() {
            n += 1;
        }
    }
    n
}

#[cfg(windows)]
fn powershell(command: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", command])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("PowerShell failed").to_string())
    }
}

#[cfg(not(windows))]
fn powershell(_command: &str) -> Result<(), String> {
    Err("only on Windows".into())
}

/// A path for PowerShell between single quotes.
fn ps_quote(p: &Path) -> String {
    format!("'{}'", p.display().to_string().replace('\'', "''"))
}

fn stamp() -> String {
    let secs = crate::youraccounts::now();
    format!("{secs}")
}

/// Save everything. The .zip's path.
pub fn save(include: Include, version: &str) -> Result<PathBuf, String> {
    let config = dirs::config_dir().ok_or("no settings folder")?;
    let local = dirs::data_local_dir().ok_or("no local folder")?;
    let work = std::env::temp_dir().join(format!("devils-rage-save-{}", stamp()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let mut counts = serde_json::Map::new();
    for (id, sub) in [(crate::shared::APP_ID, "devilsrage"), (crate::shared::PEEPSHOW_ID, "peepshow")] {
        let n = copy_files(&config.join(id), &work.join(sub), include, 4 << 20);
        let m = copy_files(&local.join(id), &work.join(format!("{sub}-local")), include, 1 << 20);
        counts.insert(sub.into(), serde_json::json!(n + m));
    }
    let mut eve = 0;
    if include.eve {
        if let Ok(root) = crate::profiles::root() {
            for entry in std::fs::read_dir(&root).into_iter().flatten().flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with("settings_") && entry.path().is_dir() {
                    eve += copy_eve_folder(&entry.path(), &work.join("eve").join(&name));
                }
            }
        }
    }
    counts.insert("eve".into(), serde_json::json!(eve));
    let manifest = serde_json::json!({
        "made_at": crate::youraccounts::now(),
        "version": version,
        "computer": std::env::var("COMPUTERNAME").unwrap_or_default(),
        "eve": include.eve, "spies": include.spies, "logins": include.logins,
        "files": counts,
    });
    std::fs::write(work.join("save.json"), serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let zip = saves_dir()?.join(format!("Devils Rage save {}.zip", local_day()));
    let _ = std::fs::remove_file(&zip);
    let made = powershell(&format!("Compress-Archive -Path {} -DestinationPath {} -Force", ps_quote(&work.join("*")), ps_quote(&zip)));
    let _ = std::fs::remove_dir_all(&work);
    made?;
    log::info!("save file: {}", zip.display());
    Ok(zip)
}

/// "2026-12-08 01-30" (this PC's time) for the file name.
fn local_day() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        let mut t: SYSTEMTIME = unsafe { std::mem::zeroed() };
        // SAFETY: fills a local struct.
        unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
        format!("{:04}-{:02}-{:02} {:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
    }
    #[cfg(not(windows))]
    {
        stamp()
    }
}

/// The save files there are (newest first): name, size, when.
pub fn list() -> Vec<serde_json::Value> {
    let Ok(dir) = saves_dir() else { return Vec::new() };
    let mut out: Vec<(std::time::SystemTime, serde_json::Value)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().to_lowercase().ends_with(".zip"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            let at = m.modified().ok()?;
            let secs = at.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            Some((at, serde_json::json!({ "name": e.file_name().to_string_lossy(), "mb": (m.len() as f64 / 1048576.0 * 10.0).round() / 10.0, "at": secs })))
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out.into_iter().map(|(_, v)| v).collect()
}

/// Load a save file (by name, from the Saves folder). What happened.
pub fn load(name: &str) -> Result<String, String> {
    if name.contains("..") || name.contains('/') || name.contains('\\') || !name.to_lowercase().ends_with(".zip") {
        return Err("not a save file".into());
    }
    let zip = saves_dir()?.join(name);
    if !zip.is_file() {
        return Err("no such save file".into());
    }
    let work = std::env::temp_dir().join(format!("devils-rage-load-{}", stamp()));
    let _ = std::fs::remove_dir_all(&work);
    powershell(&format!("Expand-Archive -Path {} -DestinationPath {} -Force", ps_quote(&zip), ps_quote(&work)))?;
    let manifest: serde_json::Value = std::fs::read_to_string(work.join("save.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("That zip isn't a Devils Rage save file.")?;
    let backup = crate::youraccounts::backup_settings("before-loading-a-save-file")?;
    let config = dirs::config_dir().ok_or("no settings folder")?;
    let local = dirs::data_local_dir().ok_or("no local folder")?;
    let all = Include { eve: true, spies: true, logins: true };
    let mut files = 0;
    for (id, sub) in [(crate::shared::APP_ID, "devilsrage"), (crate::shared::PEEPSHOW_ID, "peepshow")] {
        files += copy_files(&work.join(sub), &config.join(id), all, u64::MAX);
        files += copy_files(&work.join(format!("{sub}-local")), &local.join(id), all, u64::MAX);
    }
    let mut eve_note = String::new();
    if work.join("eve").is_dir() {
        if crate::profiles::clients_open() > 0 {
            eve_note = " EVE's settings folders weren't put in: close every EVE client (and the launcher), then load it again.".into();
        } else if let Ok(root) = crate::profiles::root() {
            let mut put = 0;
            for entry in std::fs::read_dir(work.join("eve")).into_iter().flatten().flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !name.starts_with("settings_") || !crate::profiles::safe_name(name.trim_start_matches("settings_")) {
                    continue;
                }
                let target = root.join(&name);
                if target.exists() {
                    let aside = root.join(format!("Devils Rage before loading {name} {}", stamp()));
                    if std::fs::rename(&target, &aside).is_err() {
                        continue;
                    }
                }
                if copy_eve_folder(&entry.path(), &target) > 0 {
                    put += 1;
                }
            }
            eve_note = format!(" {put} EVE settings folder(s) put in (any already there were put aside, not deleted).");
        }
    }
    let _ = std::fs::remove_dir_all(&work);
    log::info!("loaded save file {name}: {files} files");
    Ok(format!(
        "Loaded {name} (made {} on {}): {files} settings files.{eve_note} What you had before is in Backups (“{}”). Restart Peepshow and the Devils app.",
        manifest["made_at"].as_i64().map(|t| t.to_string()).unwrap_or_default(),
        manifest["computer"].as_str().unwrap_or("another PC"),
        backup.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
    ))
}

#[tauri::command]
pub async fn save_file_make(app: tauri::AppHandle, include: Include) -> Result<String, String> {
    let version = app.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || save(include, &version)).await.map_err(|e| e.to_string())?.map(|p| p.display().to_string())
}

#[tauri::command]
pub fn save_file_list() -> Vec<serde_json::Value> {
    list()
}

#[tauri::command]
pub async fn save_file_load(name: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || load(&name)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn save_file_folder() -> Result<String, String> {
    saves_dir().map(|d| d.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spies_and_login_names_stay_out_unless_ticked() {
        let none = Include::default();
        assert!(leave_out("incognito.json", none));
        for copy in ["incognito.json.last", "incognito.json.broken", "incognito.json.new42-0", "settings.json.last"] {
            assert!(leave_out(copy, none) && leave_out(copy, Include { eve: true, spies: true, logins: true }));
        }
        assert!(leave_out("pc-account-info.json", none));
        assert!(leave_out("assets-snapshot-home-4.json", none));
        assert!(!leave_out("your-accounts.json", none));
        assert!(!leave_out("stacks.json", none));
        let all = Include { eve: true, spies: true, logins: true };
        assert!(!leave_out("incognito.json", all));
        assert!(!leave_out("pc-account-info.json", all));
        assert!(leave_out("assets-snapshot.json", all));
        assert!(leave_out("peepshow.log", all));
        assert!(leave_out("seat-app-key.json", all));
    }

    #[test]
    fn quotes_paths_for_powershell() {
        assert_eq!(ps_quote(Path::new("C:\\Users\\O'Neil\\a.zip")), "'C:\\Users\\O''Neil\\a.zip'");
    }
}
