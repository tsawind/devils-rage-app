//! The clipboard, which a browser can only touch from the focused window:
//!
//! - Writing: the mapper asks (https://dr-app.invalid/clipboard?text=...) and the app writes,
//!   even while EVE has focus. That's how the way back lands on the clipboard right after a jump.
//! - Watching: a probe scan copied in EVE (Ctrl+A, Ctrl+C in the probe scanner) is handed to a
//!   mapper page in the app with the character whose EVE window it came from ("EVE - <name>"),
//!   and the mapper pastes it into that character's system.
//!
//! CCP rules: we only read the clipboard and the title of the window in front. Nothing is ever
//! sent to the EVE client.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use crate::settings;

/// What the app wrote last, so the watcher doesn't take its own writes for a copy in EVE.
static LAST_WRITTEN: Mutex<Option<String>> = Mutex::new(None);
/// What Settings shows: the last scan handed over ("Tsawind, 12 signatures").
static LAST_SCAN: Mutex<Option<String>> = Mutex::new(None);

/// 29 Dec: a D-scan that shows the same as before, copied again, is news too (they're still
/// there), but one copy can count more than once in Windows' eyes for a moment.
const SAME_COPY: Duration = Duration::from_secs(2);

/// Windows' count of clipboard changes: it moves on when the same text is copied again.
#[cfg(windows)]
fn copy_number() -> u32 {
    #[link(name = "user32")]
    extern "system" {
        fn GetClipboardSequenceNumber() -> u32;
    }
    // SAFETY: a plain query without arguments.
    unsafe { GetClipboardSequenceNumber() }
}

#[cfg(not(windows))]
fn copy_number() -> u32 {
    0
}

pub fn last_scan() -> Option<String> {
    LAST_SCAN.lock().unwrap().clone()
}

/// Puts text on the clipboard.
/// Kept open: on Linux the text stays on the clipboard only while its owner is alive.
static WRITER: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

pub fn write(text: &str) -> Result<(), String> {
    *LAST_WRITTEN.lock().unwrap() = Some(text.to_string());
    let mut writer = WRITER.lock().unwrap();
    if writer.is_none() {
        *writer = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
    }
    let clipboard = writer.as_mut().ok_or("no clipboard")?;
    clipboard.set_text(text.to_string()).map_err(|e| e.to_string())
}

pub fn start(app: AppHandle) {
    std::thread::spawn(move || {
        let mut clipboard: Option<arboard::Clipboard> = None;
        let mut last_seen: Option<String> = None;
        let mut last_copy = (copy_number(), Instant::now());
        loop {
            std::thread::sleep(Duration::from_millis(400));
            let wanted = settings::load(&app).clipboard_scans()
                && crate::appconfig::feature_on("clipboard_scans");
            if !wanted {
                clipboard = None;
                last_seen = None;
                continue;
            }
            if clipboard.is_none() {
                match arboard::Clipboard::new() {
                    Ok(c) => clipboard = Some(c),
                    Err(err) => {
                        log::warn!("can't watch the clipboard: {err}");
                        std::thread::sleep(Duration::from_secs(30));
                        continue;
                    }
                }
            }
            let Some(c) = clipboard.as_mut() else { continue };
            // Not text (an image, nothing): not a scan.
            let Ok(text) = c.get_text() else { continue };

            // The first look only learns what's there already (no paste of an old copy at start).
            let first = last_seen.is_none();
            let copy = copy_number();
            let copied_again = copy != last_copy.0 && last_copy.1.elapsed() >= SAME_COPY;
            if last_seen.as_deref() == Some(text.as_str()) && !(copied_again && dscan_lines(&text) > 0) {
                continue;
            }
            last_copy = (copy, Instant::now());
            last_seen = Some(text.clone());
            if first || LAST_WRITTEN.lock().unwrap().as_deref() == Some(text.as_str()) {
                continue;
            }

            // 19 Dec: a copy made in a watching client goes into its watch session (sessions.rs).
            if let Some(name) = foreground_eve_character() {
                crate::sessions::note_copy(&name, &text);
            }
            let count = probe_scan_lines(&text);
            if count == 0 {
                // Patch 57: a D-scan or overview rows with structures go into the pilot's system intel.
                // 28 Dec: any D-scan goes too, structures in it or not, so the map has what the watchers see.
                let structures = structure_lines(&text);
                let dscan = dscan_lines(&text);
                if structures == 0 && dscan == 0 {
                    // Patch 58: a short copy from EVE (a structure's name from Show Info or a chat
                    // link) goes to the mapper too; only an open intel window uses it (asks the type).
                    // 28 Dec: and a structure's chat link, which is longer (it carries the structure's number).
                    // 31 Dec: a Local member list (the copying pilot is always on it), without the
                    // characters hidden on this PC.
                    if let Some(name) = foreground_eve_character().filter(|name| is_local_list(&text, name)) {
                        log::info!("a Local list of {} copied by {name}, handed to the mapper", local_names(&text).map_or(0, |n| n.len()));
                        let id = crate::location::character_id(&name);
                        deliver_event(&app, "devils-rage-app:local", id, &name, &without_hidden(&app, &text));
                        continue;
                    }
                    if is_short_copy(&text) || is_linked_structure(&text) {
                        if let Some(name) = foreground_eve_character() {
                            let id = crate::location::character_id(&name);
                            deliver_event(&app, "devils-rage-app:copy", id, &name, &text);
                        }
                    }
                    continue;
                }
                let Some(name) = foreground_eve_character() else {
                    log::info!("structures copied, but not from an EVE window in front: left for Ctrl+V");
                    continue;
                };
                let id = crate::location::character_id(&name);
                log::info!("{} copied by {name}, handed to the mapper's intel", if dscan > 0 { format!("a D-scan of {dscan}") } else { format!("{structures} structure line(s)") });
                deliver_event(&app, "devils-rage-app:intel", id, &name, &text);
                continue;
            }
            // Whose scan: the EVE window in front when it was copied.
            let Some(name) = foreground_eve_character() else {
                log::info!("probe scan copied, but not from an EVE window in front: left for Ctrl+V");
                continue;
            };
            // Patch 52: chat logs off (no id) is fine: the mapper page matches the name.
            let id = crate::location::character_id(&name);
            log::info!(
                "probe scan copied by {name}: {count} signatures, handed to the mapper{}",
                if id.is_none() { " (by name: no chat log)" } else { "" }
            );
            *LAST_SCAN.lock().unwrap() = Some(format!(
                "{name}, {count} signature{}",
                if count == 1 { "" } else { "s" }
            ));
            deliver(&app, id, &name, &text);
        }
    });
}

fn deliver(app: &AppHandle, character_id: Option<i64>, name: &str, text: &str) {
    deliver_event(app, "devils-rage-app:scan", character_id, name, text);
}

fn deliver_event(app: &AppHandle, event: &str, character_id: Option<i64>, name: &str, text: &str) {
    // Patch 74: an incognito character's copies stay on this PC (Ctrl+V still works).
    if !crate::incognito::is_public_name(name) {
        log::info!("copy from an incognito client: not handed to the mapper (Ctrl+V still works)");
        return;
    }
    let detail = serde_json::json!({
        "character_id": character_id,
        "character_name": name,
        "text": text,
    });
    crate::location::send_to_mapper(
        app,
        &format!("window.dispatchEvent(new CustomEvent('{event}', {{ detail: {detail} }}));"),
    );
}

/// How many lines of `text` are probe scanner rows ("ABC-123<tab>Cosmic Signature<tab>..."),
/// or 0 when it isn't a probe scan (most lines must be rows, so a chat line that happens to
/// look like one isn't taken for a scan).
pub fn probe_scan_lines(text: &str) -> usize {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() || lines.len() > 500 {
        return 0;
    }
    let rows = lines.iter().filter(|line| is_scan_row(line)).count();
    if rows * 10 >= lines.len() * 8 {
        rows
    } else {
        0
    }
}

fn is_scan_row(line: &str) -> bool {
    let mut fields = line.split('\t');
    let Some(id) = fields.next() else { return false };
    let b = id.as_bytes();
    let id_ok = b.len() == 7
        && b[..3].iter().all(u8::is_ascii_uppercase)
        && b[3] == b'-'
        && b[4..].iter().all(u8::is_ascii_digit);
    // Rows have the group ("Cosmic Signature", "Cosmic Anomaly", ...) and more columns.
    id_ok && fields.count() >= 3
}

/// Patch 57: structure type names (lower case) the mapper's intel keeps; POS towers are any
/// "... Control Tower ...". Kept in step with the mapper's StructureScan.
const STRUCTURE_TYPES: [&str; 14] = [
    "astrahus",
    "fortizar",
    "'moreau' fortizar",
    "'draccous' fortizar",
    "'horizon' fortizar",
    "'marginis' fortizar",
    "'prometheus' fortizar",
    "keepstar",
    "upwell palatine keepstar",
    "raitaru",
    "azbel",
    "sotiyo",
    "athanor",
    "tatara",
];

fn is_structure_type(column: &str) -> bool {
    let lower = column.trim().to_lowercase();
    STRUCTURE_TYPES.contains(&lower.as_str()) || lower.contains("control tower")
}

/// Patch 57: how many lines of a D-scan or overview copy are structures we track, or 0 when it
/// isn't one (most lines must be tab-separated rows, so a chat line naming a Fortizar isn't).
pub fn structure_lines(text: &str) -> usize {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() || lines.len() > 2000 {
        return 0;
    }
    let rows: Vec<Vec<&str>> = lines
        .iter()
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .filter(|columns| columns.len() >= 3)
        .collect();
    if rows.len() * 10 < lines.len() * 8 {
        return 0;
    }
    rows.iter().filter(|columns| columns.iter().any(|c| is_structure_type(c))).count()
}

/// 28 Dec: how many rows of a D-scan copy ("type number<tab>name<tab>type<tab>distance"), or 0 when it
/// isn't one: as in the mapper's `readCopiedText`, every row must have that shape.
pub fn dscan_lines(text: &str) -> usize {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.is_empty() || lines.len() > 2000 {
        return 0;
    }
    let is_row = |line: &&str| {
        let mut columns = line.split('\t');
        columns.next().is_some_and(|id| !id.trim().is_empty() && id.trim().bytes().all(|b| b.is_ascii_digit())) && columns.count() >= 3
    };
    if lines.iter().all(is_row) { lines.len() } else { 0 }
}

/// 28 Dec: text with a link to something with its own number ("showinfo:35833//1021628175407"),
/// small enough to be a chat line; the mapper knows which types are structures.
pub fn is_linked_structure(text: &str) -> bool {
    if text.len() > 4000 {
        return false;
    }
    text.split("showinfo:").skip(1).any(|rest| {
        rest.split_once("//").is_some_and(|(kind, id)| {
            kind.bytes().all(|b| b.is_ascii_digit()) && !kind.is_empty() && id.bytes().take_while(u8::is_ascii_digit).count() >= 13
        })
    })
}

/// Patch 58: a name-sized copy (one or two short lines, no table rows).
pub fn is_short_copy(text: &str) -> bool {
    let trimmed = text.trim();
    let lines = trimmed.lines().filter(|l| !l.trim().is_empty()).count();
    !trimmed.is_empty() && trimmed.chars().count() <= 200 && lines <= 2 && !trimmed.contains('\t')
}

/// 31 Dec: the names in a Local member list (one a line), or None when a line isn't one.
pub fn local_names(text: &str) -> Option<Vec<&str>> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let is_name = |line: &&str| {
        let length = line.chars().count();
        (3..=37).contains(&length) && line.starts_with(char::is_alphanumeric) && line.chars().all(|c| c.is_alphanumeric() || " '-.".contains(c))
    };
    (!lines.is_empty() && lines.len() <= 500 && lines.iter().all(is_name)).then_some(lines)
}

/// Copied from Local: two names or more, and the pilot whose window it was among them (Local
/// always lists yourself; a skill list or a shopping list doesn't).
pub fn is_local_list(text: &str, pilot: &str) -> bool {
    local_names(text).is_some_and(|names| names.len() >= 2 && names.iter().any(|n| n.eq_ignore_ascii_case(pilot)))
}

/// The list without this PC's characters that the mapper and SeAT don't know: spies in the same
/// Local must not go up with everyone else.
pub fn without_hidden(app: &AppHandle, text: &str) -> String {
    let mut here: Vec<String> = crate::location::characters_with_logs();
    here.extend(crate::launcherintel::characters_by_login(app).into_iter().map(|(_, name, _)| name));
    #[cfg(windows)]
    here.extend(visible_titled_windows().into_iter().filter_map(|(title, _)| eve_character_from_title(&title)));
    strip_hidden(text, &here, crate::incognito::is_public_name, crate::incognito::held_back)
}

/// `here`: names seen on this PC (the launcher runs two together sometimes, so a part counts too).
fn strip_hidden(text: &str, here: &[String], public: impl Fn(&str) -> bool, held_back: impl Fn(&str) -> bool) -> String {
    let here: Vec<String> = here.iter().map(|n| n.trim().to_lowercase()).collect();
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| {
            let name = line.to_lowercase();
            !held_back(line) && (public(line) || !here.iter().any(|h| h == &name || h.contains(&name)))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 31 Dec: a list pasted into the mapper (Ctrl+V): handed back without the hidden characters.
pub fn clean_local_list(app: &AppHandle, me: &str, text: &str) {
    let detail = serde_json::json!({ "character_id": null, "character_name": "", "pasted": true, "text": without_hidden(app, text) });
    if let Some(view) = app.get_webview(me) {
        let _ = view.eval(format!("window.dispatchEvent(new CustomEvent('devils-rage-app:local', {{ detail: {detail} }}));"));
    }
}

/// The character name from an EVE client window title ("EVE - Tsawind").
pub fn eve_character_from_title(title: &str) -> Option<String> {
    let name = title.trim().strip_prefix("EVE - ")?.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// The character whose EVE window is in front, from its title.
#[cfg(windows)]
pub fn foreground_eve_character() -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW};
    let mut buf = [0u16; 256];
    // SAFETY: plain Win32 calls on a stack buffer of the length we pass.
    let len = unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32)
    };
    if len <= 0 {
        return None;
    }
    eve_character_from_title(&String::from_utf16_lossy(&buf[..len as usize]))
}

/// Other systems: not yet (EVE runs on Windows for most of us).
#[cfg(not(windows))]
pub fn foreground_eve_character() -> Option<String> {
    None
}

/// Patch 54: the characters of every EVE client open on this PC (the "EVE - <name>" windows).
#[cfg(windows)]
pub fn open_eve_characters() -> Vec<String> {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, IsWindowVisible};

    unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the &mut Vec<String> passed to EnumWindows below, alive for the call.
        let names = unsafe { &mut *(found as *mut Vec<String>) };
        let mut buf = [0u16; 256];
        // SAFETY: plain Win32 calls on a window handle EnumWindows gave us and a stack buffer.
        let len = unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32)
        };
        if len > 0 {
            if let Some(name) = eve_character_from_title(&String::from_utf16_lossy(&buf[..len as usize])) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        1
    }

    let mut names: Vec<String> = Vec::new();
    // SAFETY: the callback only touches `names` through the pointer, during this call.
    unsafe {
        EnumWindows(Some(each), &mut names as *mut Vec<String> as LPARAM);
    }
    names
}

#[cfg(not(windows))]
pub fn open_eve_characters() -> Vec<String> {
    Vec::new()
}

/// Every visible top-level window with a title: (title, handle).
#[cfg(windows)]
fn visible_titled_windows() -> Vec<(String, isize)> {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, InternalGetWindowText, IsWindowVisible};

    unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the &mut Vec passed to EnumWindows below, alive for the call.
        let windows = unsafe { &mut *(found as *mut Vec<(String, isize)>) };
        let mut buf = [0u16; 256];
        // SAFETY: plain Win32 calls on a window handle EnumWindows gave us and a stack buffer.
        let len = unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            // Not GetWindowTextW: that one asks our own windows' threads and waits for them.
            InternalGetWindowText(hwnd, buf.as_mut_ptr(), buf.len() as i32)
        };
        if len > 0 {
            windows.push((String::from_utf16_lossy(&buf[..len as usize]), hwnd as isize));
        }
        1
    }

    // 29 Dec: the bars, previews, spots and client power each ask many times a second, often
    // several times in one look: one answer serves them all for a moment.
    // Never held while asking: with GetWindowTextW, dev.447 waited here for our main thread while
    // that thread waited for this lock, and Peepshow froze within minutes.
    if let Some((at, windows)) = WINDOWS.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if at.elapsed() < WINDOWS_FOR {
            return windows.clone();
        }
    }
    let mut windows: Vec<(String, isize)> = Vec::new();
    // SAFETY: the callback only touches `windows` through the pointer, during this call.
    unsafe {
        EnumWindows(Some(each), &mut windows as *mut Vec<(String, isize)> as LPARAM);
    }
    *WINDOWS.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), windows.clone()));
    windows
}

#[cfg(windows)]
static WINDOWS: Mutex<Option<(std::time::Instant, Vec<(String, isize)>)>> = Mutex::new(None);
#[cfg(windows)]
const WINDOWS_FOR: std::time::Duration = std::time::Duration::from_millis(60);

/// 28 Nov: a client's own window, not a message box it shows (EVE's "connection lost" box is
/// titled "EVE" too: 29 of them were taken for new login screens, Login 34–62).
#[cfg(windows)]
fn is_client_window(handle: isize) -> bool {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindow, GetWindowRect, GW_OWNER};
    let mut class = [0u16; 64];
    let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: plain queries on a window handle EnumWindows gave us, into stack buffers.
    let (owner, n, sized) = unsafe { (GetWindow(handle as _, GW_OWNER), GetClassNameW(handle as _, class.as_mut_ptr(), class.len() as i32), GetWindowRect(handle as _, &mut rect)) };
    let class = String::from_utf16_lossy(&class[..n.max(0) as usize]);
    // 28 Nov (dev.306): and not the small window each client shows for a moment while it starts
    // (it got a preview that said "couldn't read the window").
    let big_enough = sized != 0 && rect.right - rect.left >= 300 && rect.bottom - rect.top >= 200;
    // dev.318: a minimized client's window is tiny too ("Minimize clients once they've loaded"
    // made every loaded login screen vanish from Peepshow: previews, bars and all).
    // SAFETY: a plain query on the same window.
    let big_enough = big_enough || unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(handle as _) } != 0;
    owner.is_null() && class != "#32770" && class != "Ghost" && big_enough && is_eve_program(handle)
}

/// Whether each process is EVE's own program (exefile.exe), by process id.
#[cfg(windows)]
static EVE_PROGRAMS: Mutex<Option<std::collections::HashMap<u32, bool>>> = Mutex::new(None);

/// 28 Nov (dev.310): whether a window belongs to EVE's own program (exefile.exe). When a client
/// stops answering for 5 s, Windows covers it with a "ghost" copy of its window, same title,
/// owned by Windows' desktop window manager: 17 of them were taken for login screens
/// (Login 34–50) during a launch, and one was even given a loading slot.
#[cfg(windows)]
fn is_eve_program(handle: isize) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut pid = 0u32;
    // SAFETY: reads which process owns a window.
    unsafe { GetWindowThreadProcessId(handle as _, &mut pid) };
    if pid == 0 {
        return false;
    }
    if let Some(known) = EVE_PROGRAMS.lock().unwrap().as_ref().and_then(|m| m.get(&pid).copied()) {
        return known;
    }
    // SAFETY: opens the process for limited queries only, and closes it below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        // Not ours to read (Windows' own processes): not an EVE client. Not cached, in case it
        // was only a moment's refusal.
        return false;
    }
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` characters; Windows writes the path and its length.
    let ok = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) } != 0;
    // SAFETY: the handle opened above.
    unsafe { CloseHandle(process) };
    if !ok {
        return false;
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    let eve = is_eve_program_path(&path);
    let mut guard = EVE_PROGRAMS.lock().unwrap();
    let map = guard.get_or_insert_with(std::collections::HashMap::new);
    if map.len() > 500 {
        map.clear();
    }
    map.insert(pid, eve);
    eve
}

/// 28 Dec: whether a window is an EVE client's (Windows' own desktop is a borderless window over
/// every screen, so its shape alone made it look like a client in Fullscreen).
pub fn is_eve_window(handle: isize) -> bool {
    #[cfg(windows)]
    return is_eve_program(handle);
    #[cfg(not(windows))]
    {
        let _ = handle;
        false
    }
}

/// Whether a program path is EVE's client program.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_eve_program_path(path: &str) -> bool {
    path.rsplit(['\\', '/']).next().is_some_and(|name| name.eq_ignore_ascii_case("exefile.exe"))
}

/// Cameras: each EVE client's window handle with its character, so the share page can tell
/// which client a shared window is (the browser names a shared window "window:<handle>:0").
#[cfg(windows)]
pub fn open_eve_windows() -> Vec<(String, isize)> {
    visible_titled_windows()
        .into_iter()
        .filter_map(|(title, handle)| Some((eve_character_from_title(&title)?, handle)))
        .filter(|(_, handle)| is_eve_program(*handle))
        .collect()
}

/// EVE clients sitting at the character-select / login screen (their window is titled just "EVE").
#[cfg(windows)]
pub fn open_login_windows() -> Vec<isize> {
    let mut handles: Vec<isize> = visible_titled_windows()
        .into_iter()
        .filter(|(title, handle)| title.trim() == "EVE" && is_client_window(*handle))
        .map(|(_, handle)| handle)
        .collect();
    handles.sort_unstable();
    handles
}

#[cfg(not(windows))]
pub fn open_login_windows() -> Vec<isize> {
    Vec::new()
}

/// The name a login-screen client goes by in previews ("Login 1", "Login 2", …).
pub fn login_label(index: usize) -> String {
    format!("Login {}", index + 1)
}

/// Every EVE client window: logged-in ones by character, ones still at the login /
/// character-select screen as "Login 1", "Login 2", … (in a steady order while they stay open).
pub fn open_clients() -> Vec<(String, isize)> {
    let mut all = open_eve_windows();
    // 7 Dec: which character each client window last had (a login screen after logging out).
    {
        let mut was = WAS_CHARACTER.lock().unwrap();
        for (name, handle) in &all {
            match was.iter_mut().find(|(h, _)| h == handle) {
                Some(entry) => entry.1 = name.clone(),
                None => was.push((*handle, name.clone())),
            }
        }
        if was.len() > 200 {
            let excess = was.len() - 200;
            was.drain(..excess);
        }
    }
    let logins = open_login_windows();
    let numbers = login_numbers(&logins);
    all.extend(logins.into_iter().zip(numbers).filter_map(|(handle, n)| Some((login_label(n?), handle))));
    all
}

/// Client windows and the character each last showed.
static WAS_CHARACTER: Mutex<Vec<(isize, String)>> = Mutex::new(Vec::new());

/// 7 Dec (Tsa: after logging out, the login screen's preview should stay where the character's
/// was): the character this login-screen window had, if it was logged in before.
pub fn character_before(handle: isize) -> Option<String> {
    WAS_CHARACTER.lock().unwrap().iter().find(|(h, _)| *h == handle).map(|(_, n)| n.clone())
}

/// Each login-screen window keeps its number while it's open (others logging in or closing
/// don't renumber it).
static LOGIN_NUMBERS: Mutex<Vec<(isize, usize)>> = Mutex::new(Vec::new());
/// Windows titled "EVE" that aren't launcher-started clients (no account in their start-up line).
static NOT_CLIENTS: Mutex<Vec<isize>> = Mutex::new(Vec::new());

/// Patch 74: login screens are tied to accounts. Account N in Your accounts order (by nickname)
/// owns "Login N"; this holds each account's settings profile and EVE account number in that order.
static ACCOUNT_LOGINS: Mutex<Vec<(Option<String>, Option<u64>)>> = Mutex::new(Vec::new());

/// When each login window was first seen while its profile was still being read.
static WAITING_SINCE: Mutex<Vec<(isize, std::time::Instant)>> = Mutex::new(Vec::new());

/// How long a new login screen may stay out of the list while we find out its account.
const PROFILE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// The SeAT account id of each entry in `ACCOUNT_LOGINS` (same order).
static ACCOUNT_IDS: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// Set the accounts' profiles in Your accounts order (on start-up and after every SeAT sync).
pub fn set_account_logins(accounts: Vec<(Option<String>, Option<u64>)>, ids: Vec<u64>) {
    *ACCOUNT_LOGINS.lock().unwrap() = accounts;
    *ACCOUNT_IDS.lock().unwrap() = ids;
}

/// 25 Nov: EVE accounts this PC tied to one of Your accounts by itself (EVE account number →
/// SeAT account id), for accounts SeAT has no EVE account number for. Tsa's Alphas all start with
/// settings_Alphas, so their profile can't tell them apart: the first time one shows up it takes
/// a free account's number and keeps it; a character logging in from it later corrects that.
pub const LEARNED_FILE: &str = "login-accounts.json";

pub fn learned_logins() -> std::collections::BTreeMap<u64, u64> {
    crate::shared::app_config_plain(LEARNED_FILE).and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn learn_login(user: u64, account: u64) {
    let mut all = learned_logins();
    all.retain(|u, a| *u != user && *a != account);
    all.insert(user, account);
    if let Some(path) = crate::shared::app_config_plain(LEARNED_FILE) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, serde_json::to_string_pretty(&all).unwrap_or_default());
    }
}

/// The login number (0-based) for a login screen signed in to EVE account `user` and started with
/// `profile`: the account it really is (from its sign-in token) first, else the account that
/// profile belongs to, when that number is free; else the lowest free number after every account's.
fn pick_login_number(user: Option<u64>, profile: Option<&str>, accounts: &[(Option<String>, Option<u64>)], used: &[usize]) -> usize {
    let by_user = user.and_then(|u| accounts.iter().position(|(_, id)| *id == Some(u)));
    // The profile only counts when the token didn't name an account we know, and never for an
    // account known to be another EVE account than the one in the token.
    let by_profile = if by_user.is_none() {
        profile.and_then(|p| accounts.iter().position(|(q, id)| q.as_deref() == Some(p) && !(user.is_some() && id.is_some() && *id != user)))
    } else {
        None
    };
    if let Some(n) = by_user.or(by_profile) {
        if !used.contains(&n) {
            return n;
        }
    }
    // A real EVE account none of ours is tied to yet: the first free account that isn't tied to
    // an EVE account either (it's then tied to it: see `login_numbers`).
    if user.is_some() && by_user.is_none() {
        if let Some(n) = (0..accounts.len()).find(|n| accounts[*n].1.is_none() && !used.contains(n)) {
            return n;
        }
    }
    (accounts.len()..).find(|n| !used.contains(n)).unwrap_or(accounts.len())
}

/// Numbers for these login windows; `None` for one whose account we're still finding out (left
/// out of the list for up to five seconds, so it doesn't change name a moment later). One still
/// unknown after that gets a stand-in number above the accounts' for now, kept only until its
/// account is known (25 Nov: those stand-in numbers used to stick, so a dozen clients started at
/// once came up as Login 34 to 42 on a PC with 33 accounts).
fn login_numbers(handles: &[isize]) -> Vec<Option<usize>> {
    let mut accounts = ACCOUNT_LOGINS.lock().unwrap().clone();
    let mut known = LOGIN_NUMBERS.lock().unwrap();
    // Kept while the window exists, even when it drops out of the list for a moment (25 Nov:
    // a client starting up hid its window briefly, lost its number and got a new one each time).
    known.retain(|(handle, _)| handles.contains(handle) || window_exists(*handle));
    let mut waiting = WAITING_SINCE.lock().unwrap();
    waiting.retain(|(handle, _)| handles.contains(handle));
    // Settled ones first, so a stand-in number never takes an account's own.
    let mut out: Vec<Option<usize>> = vec![None; handles.len()];
    let mut unsettled = Vec::new();
    for (i, handle) in handles.iter().enumerate() {
        if let Some((_, n)) = known.iter().find(|(h, _)| h == handle) {
            out[i] = Some(*n);
            continue;
        }
        match crate::startline::known_profile_of_window(*handle) {
            Some(profile) => {
                let used: Vec<usize> = known.iter().map(|(_, n)| *n).collect();
                let user = crate::startline::known_account_of_window(*handle);
                // 28 Nov (dev.308): a window titled "EVE" whose program has no EVE account in
                // its start-up line isn't a client the launcher started (every one of those
                // carries its account): 20+ of them came and went during a launch, each with a
                // preview that died. Left out, once Your accounts are known.
                if user.is_none() && !accounts.is_empty() && crate::startline::line_was_read(*handle) {
                    let mut skipped = NOT_CLIENTS.lock().unwrap();
                    if !skipped.contains(handle) {
                        skipped.push(*handle);
                        if skipped.len() > 500 {
                            skipped.drain(..250);
                        }
                        log::info!("a window titled EVE with no account in its start-up line: not counted as a login screen");
                    }
                    continue;
                }
                let n = pick_login_number(user, profile.as_deref(), &accounts, &used);
                if let Some(u) = user {
                    if n < accounts.len() && accounts[n].1.is_none() {
                        accounts[n].1 = Some(u);
                        if let Some(entry) = ACCOUNT_LOGINS.lock().unwrap().get_mut(n) {
                            entry.1 = Some(u);
                        }
                        if let Some(id) = ACCOUNT_IDS.lock().unwrap().get(n).copied() {
                            learn_login(u, id);
                        }
                        log::info!("Login {}: an EVE account not tied to one of Your accounts yet; it now has this number (a character logging in from it corrects that)", n + 1);
                    }
                }
                if n >= accounts.len() {
                    log::info!("login screen {}: no account of ours ({})", n + 1, if user.is_some() { "its EVE account isn't in Your accounts" } else { "no account in its start-up line" });
                }
                known.push((*handle, n));
                out[i] = Some(n);
            }
            None => unsettled.push(i),
        }
    }
    let mut used: Vec<usize> = known.iter().map(|(_, n)| *n).collect();
    for i in unsettled {
        let handle = handles[i];
        let since = match waiting.iter().find(|(h, _)| *h == handle) {
            Some((_, t)) => *t,
            None => {
                waiting.push((handle, std::time::Instant::now()));
                continue;
            }
        };
        if since.elapsed() < PROFILE_WAIT {
            continue;
        }
        let n = (accounts.len()..).find(|n| !used.contains(n)).unwrap_or(accounts.len());
        used.push(n);
        out[i] = Some(n);
    }
    out
}

#[cfg(windows)]
fn window_exists(handle: isize) -> bool {
    // SAFETY: only asks whether the handle still names a window.
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(handle as windows_sys::Win32::Foundation::HWND) != 0 }
}

#[cfg(not(windows))]
fn window_exists(_handle: isize) -> bool {
    false
}

/// Whether this is an account's own login screen ("Login 1" … up to the number of accounts):
/// those keep the same name every time, so they can have a spot of their own.
pub fn is_account_login(name: &str) -> bool {
    let count = ACCOUNT_LOGINS.lock().unwrap().len();
    name.strip_prefix("Login ").and_then(|n| n.parse::<usize>().ok()).is_some_and(|n| n >= 1 && n <= count)
}

/// The login-screen names that belong to accounts, in Your accounts order: "Login 1" is the
/// first account's, and so on.
pub fn account_login_names() -> Vec<String> {
    (0..ACCOUNT_LOGINS.lock().unwrap().len()).map(login_label).collect()
}

/// Whether a client name is a login screen ("Login 3").
pub fn is_login_label(name: &str) -> bool {
    name.strip_prefix("Login ").is_some_and(|n| n.parse::<usize>().is_ok())
}

/// The EVE client in front right now (a character, or "Login N"), if an EVE window is in front.
#[cfg(windows)]
pub fn foreground_client() -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: a plain Win32 call with no arguments.
    let front = unsafe { GetForegroundWindow() } as isize;
    if front == 0 {
        return None;
    }
    open_clients().into_iter().find(|(_, handle)| *handle == front).map(|(name, _)| name)
}

#[cfg(not(windows))]
pub fn foreground_client() -> Option<String> {
    None
}

/// The window in front (a handle), cheap enough to ask many times a second.
#[cfg(windows)]
pub fn foreground_handle() -> isize {
    // SAFETY: a plain Win32 call with no arguments.
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() as isize }
}

#[cfg(not(windows))]
pub fn foreground_handle() -> isize {
    0
}

#[cfg(not(windows))]
pub fn open_eve_windows() -> Vec<(String, isize)> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One thread owns a window and asks for the list in between its messages (Peepshow's main
    /// thread), another asks all the time (the pedal's plan, client power): neither may stop.
    #[cfg(windows)]
    #[test]
    fn asking_for_the_windows_never_locks_up() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::Arc;
        use std::time::{Duration, Instant};
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DispatchMessageW, PeekMessageW, MSG, PM_REMOVE, WS_OVERLAPPEDWINDOW, WS_VISIBLE};
        let counts = Arc::new((AtomicU32::new(0), AtomicU32::new(0)));
        let until = Instant::now() + Duration::from_secs(4);
        let owner = counts.clone();
        std::thread::spawn(move || {
            let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
            // SAFETY: a plain window of a class Windows has, pumped on the thread that made it.
            unsafe {
                CreateWindowExW(0, class.as_ptr(), class.as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 20, 20, 200, 100, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
                let mut msg: MSG = std::mem::zeroed();
                while Instant::now() < until {
                    while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        DispatchMessageW(&msg);
                    }
                    visible_titled_windows();
                    owner.0.fetch_add(1, Ordering::Relaxed);
                    std::thread::sleep(Duration::from_millis(3));
                }
            }
        });
        let asker = counts.clone();
        std::thread::spawn(move || {
            while Instant::now() < until {
                visible_titled_windows();
                asker.1.fetch_add(1, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        std::thread::sleep(Duration::from_secs(3));
        let before = (counts.0.load(Ordering::Relaxed), counts.1.load(Ordering::Relaxed));
        std::thread::sleep(Duration::from_millis(700));
        assert!(counts.0.load(Ordering::Relaxed) > before.0 && counts.1.load(Ordering::Relaxed) > before.1, "stuck at {before:?}");
    }

    #[test]
    fn dscans_and_structure_links() {
        assert_eq!(dscan_lines("29990\tA ship\tLoki\t2.1 AU\r\n22456\t\tSabre\t-\r\n"), 2);
        assert_eq!(dscan_lines("ABC-123\tCosmic Signature\tWormhole\tX\t100%\t1 AU"), 0);
        assert_eq!(dscan_lines("102 km\tJ1 - x\tFortizar\t[TAVER]"), 0);
        assert_eq!(dscan_lines(""), 0);
        assert!(is_linked_structure("<font size=\"13\"><a href=\"showinfo:35833//1021628175407\">J1 - Home (Corp)</a></font>"));
        assert!(!is_linked_structure("<url=showinfo:1377//95465499>Tsawind</url>"));
        assert!(!is_linked_structure("J1 - Home (Corp)"));
    }

    #[test]
    fn only_eves_own_program_is_a_client() {
        assert!(is_eve_program_path(r"C:\EVE\SharedCache\tq\bin64\exefile.exe"));
        assert!(is_eve_program_path(r"D:\Games\EVE\bin64\ExeFile.EXE"));
        assert!(!is_eve_program_path(r"C:\Windows\System32\dwm.exe"));
        assert!(!is_eve_program_path(r"C:\Users\me\AppData\Local\eve-online\eve-online.exe"));
        assert!(!is_eve_program_path("exefile.exe.bak"));
    }

    const SCAN: &str = "ABC-123\tCosmic Signature\tWormhole\tUnstable Wormhole\t100.0%\t4.32 AU\n\
                        DEF-456\tCosmic Signature\t\t\t12.5%\t9.10 AU\n\
                        GHI-789\tCosmic Anomaly\tCombat Site\tPerimeter Ambush Point\t100.0%\t2.01 AU\n";

    #[test]
    fn counts_structures_in_dscan_and_overview_copies() {
        let dscan = "35833\tJ145735 - Old-Daisy\tFortizar\t27.7 AU\n12011\tA Legion\tLegion\t3.1 AU\n16213\tTower\tAmarr Control Tower Large\t4 AU";
        assert_eq!(structure_lines(dscan), 2);
        assert_eq!(structure_lines("27.7 AU\tJ145735 - Old-Daisy\tFortizar\t-\t-\t\t[TDVS]"), 1);
        assert_eq!(structure_lines("3.3 AU\tJ145735 - Star\tSun G5 (Pink)\t-"), 0);
        assert_eq!(structure_lines("anyone seen the Fortizar?"), 0);
        assert_eq!(structure_lines(SCAN), 0);
        assert_eq!(structure_lines(""), 0);
    }

    #[test]
    fn login_numbers_stay_put() {
        assert_eq!(login_numbers(&[101, 102, 103]), vec![Some(0), Some(1), Some(2)]);
        // 102 logged in: the others keep their numbers.
        assert_eq!(login_numbers(&[101, 103]), vec![Some(0), Some(2)]);
        // A new one takes the free number.
        assert_eq!(login_numbers(&[101, 103, 104]), vec![Some(0), Some(2), Some(1)]);
        assert!(is_login_label("Login 12") && !is_login_label("Login Screen Guy"));
        login_numbers(&[]);
    }

    #[test]
    fn login_screens_take_their_accounts_number() {
        let accounts = vec![(Some("1".to_string()), Some(7_205_846)), (None, None), (Some("29".to_string()), Some(555))];
        // Account 01's login screen is Login 1, account 03's is Login 3.
        assert_eq!(pick_login_number(None, Some("1"), &accounts, &[]), 0);
        assert_eq!(pick_login_number(None, Some("29"), &accounts, &[0]), 2);
        // Unknown profile, or no profile: after every account's number.
        assert_eq!(pick_login_number(None, Some("77"), &accounts, &[]), 3);
        assert_eq!(pick_login_number(None, None, &accounts, &[3]), 4);
        // The same account open twice: the second one gets a free number after the accounts'.
        assert_eq!(pick_login_number(None, Some("1"), &accounts, &[0]), 3);
        // No accounts synced: plain lowest free number.
        assert_eq!(pick_login_number(None, Some("1"), &[], &[0, 2]), 1);
        // The sign-in token wins over the profile: account 03 started with settings_1 is Login 3.
        assert_eq!(pick_login_number(Some(555), Some("1"), &accounts, &[]), 2);
        // A token naming an EVE account we don't have: not taken for account 01 by its profile,
        // but given the free account no EVE account is tied to (account 02).
        assert_eq!(pick_login_number(Some(999), Some("1"), &accounts, &[]), 1);
        // …unless that one is open already: after every account's number.
        assert_eq!(pick_login_number(Some(999), Some("Alphas"), &accounts, &[1]), 3);
        // No token: never guessed onto an untied account.
        assert_eq!(pick_login_number(None, Some("Alphas"), &accounts, &[]), 3);
    }

    #[test]
    fn knows_a_short_copy() {
        assert!(is_short_copy("J170845 - Main Barracks (E85 Holding Services)"));
        assert!(!is_short_copy(""));
        assert!(!is_short_copy("a\tb\tc"));
        assert!(!is_short_copy("one\ntwo\nthree"));
    }

    #[test]
    fn a_local_list_has_the_copying_pilot_on_it() {
        let list = "Ada Vex\r\nTsawind\r\nO'Neil Mc-Fly 2\r\n";
        assert!(is_local_list(list, "Tsawind"));
        assert!(!is_local_list(list, "Somebody Else"));
        assert!(!is_local_list("Tsawind", "Tsawind"));
        assert!(!is_local_list("[Vargur, HD]\nTsawind", "Tsawind"));
        assert!(!is_local_list("Tsawind\n645\tDominix\t2 km", "Tsawind"));
    }

    #[test]
    fn hidden_characters_leave_the_list_before_it_goes_up() {
        let here = ["Tsawind", "Secret Spy", "Unknown AltOther Alt"].map(String::from);
        let public = |name: &str| name == "Tsawind";
        let held = |name: &str| name == "Marked Spy";
        let list = "Ada Vex\r\nTsawind\r\nsecret spy\r\nOther Alt\r\nMarked Spy\r\nBron Tarrow";
        assert_eq!(strip_hidden(list, &here, public, held), "Ada Vex\nTsawind\nBron Tarrow");
    }

    #[test]
    fn counts_probe_scan_rows() {
        assert_eq!(probe_scan_lines(SCAN), 3);
        assert_eq!(probe_scan_lines("ABC-123\tCosmic Signature\t\t\t0.0%\t1 AU"), 1);
    }

    #[test]
    fn ignores_text_that_is_not_a_scan() {
        assert_eq!(probe_scan_lines(""), 0);
        assert_eq!(probe_scan_lines("  * A2 OPP C3"), 0);
        assert_eq!(probe_scan_lines("ABC-123 is the static"), 0);
        // A d-scan (type id first) is not a probe scan.
        assert_eq!(probe_scan_lines("670\tCapsule\tCapsule\t-\n11176\tCrow\tInterceptor\t1,234 km"), 0);
        // Mostly chat with one row in it.
        let chat = "hi\nwhere are you\nABC-123\tCosmic Signature\t\t\t0.0%\t1 AU\nok\nbrb";
        assert_eq!(probe_scan_lines(chat), 0);
    }

    #[test]
    fn reads_the_character_from_an_eve_window_title() {
        assert_eq!(eve_character_from_title("EVE - Tsawind"), Some("Tsawind".into()));
        assert_eq!(eve_character_from_title("EVE - Mario Squirrel "), Some("Mario Squirrel".into()));
        assert_eq!(eve_character_from_title("EVE"), None);
        assert_eq!(eve_character_from_title("EVE - "), None);
        assert_eq!(eve_character_from_title("Devil's Rage"), None);
    }
}
