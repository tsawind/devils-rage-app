//! 22 Nov (Devil's Peepshow split): files both programs use.
//!
//! The Devils app keeps its own folders (identifier `com.tsawind.devilsrage`). Devil's Peepshow
//! has its own (`com.tsawind.peepshow`) for its previews, bars and window spots, and reads what
//! the app knows (SeAT's launch groups and accounts, this PC's group keys, incognito characters,
//! profile labels) straight from the app's folder, so a change on the app's pages reaches it
//! without any messages. Paths here are the same whichever program asks.

use std::path::PathBuf;

use tauri::{AppHandle, Manager};

/// The Devils app's identifier (its settings folders are named after it).
pub const APP_ID: &str = "com.tsawind.devilsrage";
/// Devil's Peepshow's identifier.
pub const PEEPSHOW_ID: &str = "com.tsawind.peepshow";

/// A file in the Devils app's settings folder (%APPDATA%\com.tsawind.devilsrage on Windows).
pub fn app_config(app: &AppHandle, name: &str) -> Option<PathBuf> {
    app.path().config_dir().ok().map(|dir| dir.join(APP_ID).join(name))
}

/// A file in the Devils app's settings folder, for code with no AppHandle at hand (the same
/// folder as `app_config`).
pub fn app_config_plain(name: &str) -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join(APP_ID).join(name))
}

/// The Devils app's local data folder (%LOCALAPPDATA%\com.tsawind.devilsrage).
pub fn app_local(name: &str) -> Option<PathBuf> {
    dirs::data_local_dir().map(|dir| dir.join(APP_ID).join(name))
}

/// Devil's Peepshow's local data folder (%LOCALAPPDATA%\com.tsawind.peepshow).
pub fn peepshow_local(name: &str) -> Option<PathBuf> {
    dirs::data_local_dir().map(|dir| dir.join(PEEPSHOW_ID).join(name))
}

/// Peepshow's settings folder (%APPDATA%\com.tsawind.peepshow).
pub fn peepshow_config(name: &str) -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join(PEEPSHOW_ID).join(name))
}

/// Where each program notes its own exe, so the other can start it.
pub fn exe_note(peepshow: bool) -> Option<PathBuf> {
    if peepshow {
        peepshow_local("exe-path.txt")
    } else {
        app_local("exe-path.txt")
    }
}

/// Note this program's exe for the other one.
pub fn note_own_exe(peepshow: bool) {
    let (Some(file), Ok(me)) = (exe_note(peepshow), std::env::current_exe()) else { return };
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(file, me.display().to_string());
}

/// The other program's exe: where it last noted itself, else the usual install spots.
pub fn find_exe(peepshow: bool) -> Option<PathBuf> {
    let noted = exe_note(peepshow).and_then(|f| std::fs::read_to_string(f).ok()).map(|t| PathBuf::from(t.trim()));
    let me_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf()));
    let (exe, folder) = if peepshow { ("devils-peepshow.exe", "Devils Peepshow") } else { ("devils-rage-app.exe", "Devils Rage") };
    let mut tries: Vec<PathBuf> = noted.into_iter().collect();
    if let Some(dir) = &me_dir {
        tries.push(dir.join(exe));
        tries.push(dir.join("Peepshow").join(exe));
        if let Some(up) = dir.parent() {
            tries.push(up.join(exe));
        }
    }
    if let Some(local) = dirs::data_local_dir() {
        tries.push(local.join(folder).join(exe));
        tries.push(local.join("Programs").join(folder).join(exe));
    }
    tries.into_iter().find(|p| p.is_file())
}

/// Peepshow's first start: its previews, bars, window spots and frameless clients start as the
/// app had them (copied, never moved: an older app keeps working).
pub fn copy_app_settings_once(app: &AppHandle) {
    let Ok(own_config) = app.path().app_config_dir() else { return };
    let Ok(own_local) = app.path().app_local_data_dir() else { return };
    let marker = own_config.join("copied-from-app.txt");
    if marker.exists() {
        return;
    }
    let _ = std::fs::create_dir_all(&own_config);
    let _ = std::fs::create_dir_all(&own_local);
    let mut copied = Vec::new();
    for name in ["client-bars.json", "client-windows.json", "previews.json"] {
        let (Some(from), to) = (app_config(app, name), own_config.join(name)) else { continue };
        if from.is_file() && !to.exists() && std::fs::copy(&from, &to).is_ok() {
            copied.push(name);
        }
    }
    if let (Some(from), to) = (app_local("frameless-clients.json"), own_local.join("frameless-clients.json")) {
        if from.is_file() && !to.exists() && std::fs::copy(&from, &to).is_ok() {
            copied.push("frameless-clients.json");
        }
    }
    let _ = std::fs::write(&marker, format!("copied from the Devils app: {}\n", copied.join(", ")));
    log::info!("first start: copied the app's {} into Peepshow's own folders", if copied.is_empty() { "nothing (none found)".to_string() } else { copied.join(", ") });
}

/// The app's files Peepshow follows.
pub const FOLLOWED: [&str; 15] = ["seat-groups.json", "seat-group-prefs.json", "launch-groups.json", "stack-order.json", "stacks.json", "login-keys.json", "group-order.json", "home-launch.json", "square-order.json", "square-hide.json", "square-show.json", "incognito.json", "pc-accounts.json", "pc-account-info.json", "client-keys.json"];

/// 7 Dec (Tsa: Peepshow "freaked out" launching 15 clients): each followed file's content
/// fingerprint, so a file saved again with the same content isn't a change (it reloaded
/// everything six times in one launch, re-registering the pedal keys each time).
pub fn followed_fingerprints(app: &AppHandle) -> Vec<u64> {
    let print = |bytes: Vec<u8>| bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x0000_0100_0000_01b3));
    let mut out: Vec<u64> = FOLLOWED.iter().map(|name| print(app_config(app, name).and_then(|p| std::fs::read(p).ok()).unwrap_or_default())).collect();
    // 7 Dec: and Your accounts, kept in Peepshow's own folder.
    out.push(print(dirs::config_dir().and_then(|d| std::fs::read(d.join(PEEPSHOW_ID).join("your-accounts.json")).ok()).unwrap_or_default()));
    out
}

/// When each file that decides the pedal's groups last changed, and its size: cheap enough to ask
/// at every press.
pub fn group_file_stamps(app: &AppHandle) -> Vec<Option<(std::time::SystemTime, u64)>> {
    let stamp = |p: PathBuf| std::fs::metadata(p).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
    let mut out: Vec<_> = FOLLOWED.iter().chain(std::iter::once(&"launcher-survey.json")).map(|name| app_config(app, name).and_then(stamp)).collect();
    out.push(dirs::config_dir().and_then(|d| stamp(d.join(PEEPSHOW_ID).join("your-accounts.json"))));
    out
}

/// Which of the followed files differ between two fingerprint lists.
pub fn changed_files(before: &[u64], now: &[u64]) -> Vec<&'static str> {
    FOLLOWED.iter().chain(std::iter::once(&"your-accounts.json")).zip(before.iter().zip(now)).filter(|(_, (a, b))| a != b).map(|(name, _)| *name).collect()
}

#[cfg(test)]
mod follow_tests {
    #[test]
    fn only_files_whose_content_changed_count() {
        let before = vec![1u64; 15];
        let mut now = before.clone();
        now[13] = 2;
        assert_eq!(super::changed_files(&before, &now), vec!["pc-account-info.json"]);
        assert!(super::changed_files(&before, &before).is_empty());
    }
}

/// 27 Nov: a window label for a character name: letters and digits as they are, anything else as
/// `_<hex code>_`, so names that differ only in a dash or a space ("MyThai", "My-Thai")
/// get windows of their own (they shared one preview before).
pub fn window_slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else {
            out.push_str(&format!("_{:x}_", c as u32));
        }
    }
    out
}

#[cfg(test)]
mod slug_tests {
    #[test]
    fn names_that_differ_in_a_dash_get_their_own_window() {
        assert_eq!(super::window_slug("MyThai"), "MyThai");
        assert_eq!(super::window_slug("My-Thai"), "My_2d_Thai");
        assert_eq!(super::window_slug("Login 1"), "Login_20_1");
    }
}
