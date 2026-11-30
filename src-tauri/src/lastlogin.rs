//! 30 Nov (Tsa): at EVE's character select, Enter logs into the left-most character, the one
//! that logged in last on that account. Remember, for each EVE account, which character it
//! last logged in (seen when a client's window turns from the login screen into that
//! character), so a login screen's preview can say who Enter will pick.
//!
//! Only the account number (from the client's own start-up line, as startline.rs reads it) and
//! the character's name are kept, in this PC's settings folder.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

const FILE: &str = "last-logins.json";

/// EVE account number → (character, unix seconds when it was seen logged in).
static LAST: Mutex<Option<HashMap<u64, (String, u64)>>> = Mutex::new(None);
static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn with<R>(f: impl FnOnce(&mut HashMap<u64, (String, u64)>) -> R) -> R {
    let mut last = LAST.lock().unwrap();
    let map = last.get_or_insert_with(|| {
        crate::shared::app_config_plain(FILE)
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    });
    f(map)
}

/// Note a character seen logged in on this account. True when it changed.
fn note(account: u64, character: &str, now: u64) -> bool {
    with(|map| {
        if map.get(&account).is_some_and(|(c, _)| c == character) {
            return false;
        }
        map.insert(account, (character.to_string(), now));
        if let (Some(path), Ok(text)) = (crate::shared::app_config_plain(FILE), serde_json::to_string_pretty(map)) {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, text);
        }
        true
    })
}

/// Who Enter logs into on this account's character select (its last login), if known.
pub fn enter_pick(account: u64) -> Option<String> {
    with(|map| map.get(&account).map(|(c, _)| c.clone()))
}

/// Look at the open clients every few seconds (once per process).
pub fn start() {
    if STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(4));
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        for (name, handle) in crate::clipboard::open_clients() {
            // Login screens too: reading their account now makes the preview's line instant.
            let Some(account) = crate::startline::account_of_window(handle) else { continue };
            if crate::launch::login_number(&name).is_none() && note(account, &name, now) {
                log::info!("last login: {name} on account {account} (Enter picks it at character select next time)");
            }
        }
    });
}

/// For a login screen's preview: the character Enter logs into there, if known.
#[tauri::command]
pub fn enter_character(name: String) -> Option<String> {
    let handle = crate::clipboard::open_clients().into_iter().find(|(n, _)| *n == name).map(|(_, h)| h)?;
    enter_pick(crate::startline::known_account_of_window(handle)?)
}
