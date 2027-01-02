//! 28 Nov (Tsa: "Can it type? or click and scroll, to find the right launch group?"): Peepshow's
//! Launch button starts one of the official launcher's launch groups by pressing the launcher's
//! own controls through Windows' accessibility interface (UI Automation: the way screen readers
//! press buttons), not by moving the mouse: pick the group in its "Pick a launch group" box, then
//! press its LAUNCH button.
//!
//! The launcher signs in and starts the clients itself, as when you press LAUNCH by hand. Nothing
//! here reads or keeps a password or token, and nothing is typed or clicked inside EVE.

/// Start `group` in the EVE launcher. Ok: what was done; Err: why not (for the page).
#[tauri::command]
pub async fn launch_group(group: String) -> Result<String, String> {
    let group = group.trim().to_string();
    if group.is_empty() {
        return Err("Type the launch group's name first.".into());
    }
    tauri::async_runtime::spawn_blocking(move || imp::launch(&group)).await.map_err(|e| e.to_string())?
}

/// 28 Nov (dev.323): start one account in the launcher: click its row, then PLAY NOW. It starts
/// with that account's own client profile (Account Settings → Select Client Profile).
#[tauri::command]
pub async fn launch_account(account: String) -> Result<String, String> {
    let account = account.trim().to_string();
    if account.is_empty() {
        return Err("Type the account's name as the launcher shows it (e.g. Tsawind2).".into());
    }
    tauri::async_runtime::spawn_blocking(move || imp::play_account(&account)).await.map_err(|e| e.to_string())?
}

/// 28 Nov (dev.324, Tsa: "there has to be a way to click and hold on a client"): start one
/// character with the launcher's Quick launch: open its account's row, then press and hold the
/// mouse on the character's portrait, as Tsa does by hand. The mouse is only pressed while the
/// launcher is the window in front and nothing covers that spot; it's put back where it was.
/// 30 Nov (Home): start one account, or one of its characters, with a chosen client profile:
/// the launcher's profile for that account is set, the client starts, and after 12 s the
/// account goes back to its own (default) profile (so its next normal launch is as before).
/// 17 Dec (Tsa: "It's okay to launch with a certain profile, just make sure that the app puts it
/// back to the accounts 'default' profile again"): it's put back whenever it was changed, also
/// when the launch itself fails, and to the profile the launcher had before when Your accounts
/// has no default for the account.
#[tauri::command]
pub async fn launch_with_profile(account: String, character: Option<String>, profile: Option<String>, own: Option<String>) -> Result<String, String> {
    let clean = |v: Option<String>| v.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
    let (account, character, profile, own) = (account.trim().to_string(), clean(character), clean(profile), clean(own));
    tauri::async_runtime::spawn_blocking(move || {
        // dev.346 (Tsa): check the account's profile before every launch: the one asked for, or
        // its own. A wrong one is set (and checked); if it can't be, nothing is launched.
        let wanted = profile.clone().or(own.clone());
        let mut said = Vec::new();
        let mut before: Option<String> = None;
        if let Some(w) = &wanted {
            let was = imp::set_profile(&account, w)?;
            if !was.eq_ignore_ascii_case(w) {
                said.push(format!("{account} was on profile \"{was}\": set to {w} for this launch."));
            }
            before = Some(was);
        }
        // Where it goes back to: its own (default) profile, else what the launcher had.
        let home = own.clone().or_else(|| before.clone().filter(|b| !b.trim().is_empty()));
        let changed_for_now = match (&wanted, &home) {
            (Some(w), Some(h)) => !w.eq_ignore_ascii_case(h),
            _ => false,
        };
        let started = match &character {
            Some(c) => imp::play_character(&account, c),
            None => imp::play_account(&account),
        };
        let started = match started {
            Ok(s) => s,
            Err(e) => {
                if let (true, Some(h)) = (changed_for_now, &home) {
                    let back = imp::set_profile(&account, h).map(|_| format!(" {account} was put back on profile {h}.")).unwrap_or_else(|e2| format!(" ⚠ {account} may still be on profile {}: set it back to {h} by hand ({e2}).", wanted.clone().unwrap_or_default()));
                    return Err(format!("{e}{back}"));
                }
                return Err(e);
            }
        };
        said.insert(0, started);
        // Another profile than its default just for this launch: put the default back once the
        // client has started, and read it again a few seconds later.
        if let (true, Some(h)) = (changed_for_now, &home) {
            std::thread::sleep(std::time::Duration::from_secs(12));
            let back = imp::set_profile(&account, h).and_then(|_| {
                std::thread::sleep(std::time::Duration::from_secs(3));
                imp::profile_now(&account)
            });
            let which = if own.is_some() { "its default profile" } else { "the profile it had" };
            match back {
                Ok(now) if now.trim().eq_ignore_ascii_case(h) => said.push(format!("{account} is back on {which} {h} (checked).")),
                Ok(now) => said.push(format!("⚠ {account} shows profile \"{now}\", not {which} {h}: set it by hand before launching it again.")),
                Err(e) => said.push(format!("⚠ {account} may not be back on {which} {h}: {e}")),
            }
        }
        Ok(said.join("\n"))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 30 Nov: make a launch group in the launcher (if `create`) and add these rows (account,
/// character or "" for the login screen, client profile) by typing into its empty last row.
pub fn add_group_rows(group: &str, create: bool, rows: &[(String, String, String)]) -> Result<String, String> {
    imp::add_group_rows(group, create, rows)
}

/// 30 Nov: read one launch group live from the launcher's Manage screen (opened and closed
/// again; nothing changed). None: the launcher has no group of that name.
pub fn read_group(group: &str) -> Result<Option<Vec<(String, String, String)>>, String> {
    imp::read_group(group)
}

/// 7 Dec: several groups in one visit to the Manage screen (None: the launcher hasn't it).
#[allow(clippy::type_complexity)]
pub fn read_groups(groups: &[String]) -> Result<Vec<(String, Option<Vec<(String, String, String)>>)>, String> {
    imp::read_groups(groups)
}

/// 30 Nov: make the launcher's group these rows: create it, remove rows not wanted, set wrong
/// profiles, add missing rows. Returns what was done and the group's rows after.
/// 7 Dec (Tsa: "it might be easier to just delete an entire group and rebuild from scratch"):
/// `rebuild` deletes a group that differs and makes it again, rows in order; `ignore_order`
/// leaves rows that are only out of order where they are.
/// `force`: rebuild it even when it matches (to put the launcher's groups in the page's order:
/// a new group always goes to the top of the launcher's list).
/// `profiles`: the client profiles on this PC (EVE's settings_* folders), the launcher's list.
pub fn sync_group(group: &str, wanted: &[(String, String, String)], rebuild: bool, ignore_order: bool, force: bool, profiles: &[String]) -> Result<(String, Vec<(String, String, String)>), String> {
    imp::sync_group(group, wanted, rebuild, ignore_order, force, &launcher_order(profiles))
}

/// 7 Dec (Tsa: 32 Downs from "Default" picked "8"): the launcher's Client profile list is the
/// profile folders sorted as text, any case ("1", "10" … "19", "2", "20" … "8", "9", "Alphas",
/// "DailyLogin", "Default", "PI1" … "tsawind").
pub fn launcher_order(profiles: &[String]) -> Vec<String> {
    let mut list: Vec<String> = profiles.iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
    list.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b)));
    list.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    list
}

/// Esc was pressed during the last launcher job (its keyboard / mouse hold).
pub fn esc_pressed() -> bool {
    imp::esc_pressed()
}

/// 7 Dec: delete a launch group in the launcher (its trash button, then the launcher's own
/// "Remove launch group" question, checked to name this group, confirmed).
pub fn delete_group(group: &str) -> Result<String, String> {
    imp::delete_group(group)
}

/// 7 Dec: rename a launch group in the launcher (keyboard on its pencil, Enter, the new name,
/// Enter).
pub fn rename_group(from: &str, to: &str) -> Result<String, String> {
    imp::rename_group(from, to)
}

/// For the PI page's Log in tab (lib.rs): the same, from a thread of the caller's.
pub fn play_character_now(account: &str, character: &str) -> Result<String, String> {
    imp::play_character(account.trim(), character.trim())
}

#[tauri::command]
pub async fn launch_character(account: String, character: String) -> Result<String, String> {
    let (account, character) = (account.trim().to_string(), character.trim().to_string());
    if account.is_empty() || character.is_empty() {
        return Err("Type the account (e.g. Tsawind2) and the character's name.".into());
    }
    tauri::async_runtime::spawn_blocking(move || imp::play_character(&account, &character)).await.map_err(|e| e.to_string())?
}

/// dev.323: write every control on the launcher's current screen to Peepshow's log (for Claude
/// to learn a screen, e.g. Manage launch groups). Nothing is pressed.
#[tauri::command]
pub async fn launcher_record() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(imp::record).await.map_err(|e| e.to_string())?
}

/// 30 Nov: read every account in the launcher, one after another: its row, then each of its tabs
/// on the right (EVE Online, PLEX, Clone State, Account Settings). Selecting rows and tabs only,
/// through the launcher's accessibility tree (no mouse, no keys); nothing is changed or pressed
/// inside a tab. Saved to launcher-survey.json in the app's settings folder and logged.
#[tauri::command]
pub async fn launcher_survey() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(imp::survey).await.map_err(|e| e.to_string())?
}

/// A launch group's rows from its boxes in order: ("User account", v), ("Character", v),
/// ("Client profile", v)… → (account, character, profile); the empty "add" row is dropped.
#[cfg_attr(not(windows), allow(dead_code))]
fn group_rows(boxes: &[(String, String)]) -> Vec<(String, String, String)> {
    let mut rows = Vec::new();
    let mut now: (Option<String>, String, String) = (None, String::new(), String::new());
    for (label, value) in boxes {
        match label.to_lowercase().as_str() {
            "user account" => {
                if let Some(account) = now.0.take() {
                    rows.push((account, std::mem::take(&mut now.1), std::mem::take(&mut now.2)));
                }
                now = (Some(value.clone()), String::new(), String::new());
            }
            "character" => now.1 = value.clone(),
            "client profile" => now.2 = value.clone(),
            _ => {}
        }
    }
    if let Some(account) = now.0 {
        rows.push((account, now.1, now.2));
    }
    rows.retain(|r| !r.0.is_empty());
    rows
}

/// 30 Nov: learn how a launch group row's lists open (for the editor to come).
#[tauri::command]
pub async fn launcher_learn_dropdown() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(imp::learn_dropdown).await.map_err(|e| e.to_string())?
}

/// The account name of a launcher row: the row's last word ("Girl Shady … Tsawind tsawind" → "tsawind").
#[cfg_attr(not(windows), allow(dead_code))]
fn account_of_row(row: &str) -> Option<String> {
    if row.trim().to_lowercase().ends_with(EMPTY_SLOT) {
        return None;
    }
    row.split_whitespace().last().map(str::to_string)
}

/// What an empty character slot says.
pub const EMPTY_SLOT: &str = "create a capsuleer";

/// Whether a row still has to be clicked to open it: an open one is named with its characters
/// first. One without any characters says "Create a Capsuleer" closed too: clicked to be sure.
#[cfg_attr(not(windows), allow(dead_code))]
fn row_closed(row: &str, account: &str) -> bool {
    row.trim().len() <= account.trim().len() || row.trim().to_lowercase().starts_with(EMPTY_SLOT)
}

/// Where the launcher's right-hand panel starts: after the launch group's LAUNCH button.
/// 31 Dec (Dagwar): the launcher only shows that button once there's a launch group; without one,
/// it's after ADD ACCOUNT. `buttons`: the buttons' names with their places, in order.
#[cfg_attr(not(windows), allow(dead_code))]
fn panel_start(buttons: &[(usize, String)]) -> Option<usize> {
    let after = |name: &str| {
        let (at, _) = buttons.iter().find(|(_, n)| n.trim().eq_ignore_ascii_case(name))?;
        buttons.iter().any(|(i, n)| i > at && n.trim().to_lowercase().starts_with("clone state")).then_some(at + 1)
    };
    after("launch").or_else(|| after("add account")).or_else(|| {
        // Neither: from its first tab with a name of its own.
        let plex = buttons.iter().position(|(_, n)| n.trim().to_lowercase().starts_with("plex"))?;
        Some(buttons[plex.saturating_sub(1)].0)
    })
}

/// Whether a button is this tab of the panel ("Clone State Omega"; a narrow launcher says
/// "Settings" for Account Settings).
#[cfg_attr(not(windows), allow(dead_code))]
fn is_tab(name: &str, tab: &str) -> bool {
    let name = name.trim().to_lowercase();
    name.starts_with(&tab.to_lowercase()) || (tab == "Account Settings" && name == "settings")
}

/// Whether an account row's name is this account's: the row is named after the account, and an
/// open (selected) row starts with its characters' names ("Girl Shady Tsawind Gallente Tsawind
/// tsawind").
#[cfg_attr(not(windows), allow(dead_code))]
fn row_of_account(row: &str, account: &str) -> bool {
    let (row, account) = (row.trim().to_lowercase(), account.trim().to_lowercase());
    !account.is_empty() && (row == account || row.ends_with(&format!(" {account}")))
}

/// Whether a launch group's name in the launcher is the one asked for (spaces and case aside).
#[cfg_attr(not(windows), allow(dead_code))]
fn same_group(shown: &str, wanted: &str) -> bool {
    shown.trim().eq_ignore_ascii_case(wanted.trim())
}

#[cfg(windows)]
#[allow(dead_code, unused_imports)] // dev.321: the accessibility ways of picking stay for later; typing does it now
mod imp {
    use super::same_group;
    use std::time::Duration;
    use windows::core::{Interface, BSTR};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern,
        IUIAutomationScrollItemPattern, IUIAutomationSelectionItemPattern, IUIAutomationValuePattern, TreeScope_Descendants, UIA_ButtonControlTypeId,
        UIA_ComboBoxControlTypeId, UIA_EditControlTypeId, UIA_ExpandCollapsePatternId, UIA_InvokePatternId, UIA_LegacyIAccessiblePatternId,
        UIA_ListControlTypeId, UIA_ImageControlTypeId, UIA_ListItemControlTypeId, UIA_ScrollItemPatternId, UIA_SelectionItemPatternId, UIA_TextControlTypeId, IUIAutomationTogglePattern, UIA_TogglePatternId, UIA_ValuePatternId, UIA_PATTERN_ID,
    };

    struct Node {
        name: String,
        kind: i32,
        el: IUIAutomationElement,
    }

    fn pattern<T: Interface>(el: &IUIAutomationElement, id: UIA_PATTERN_ID) -> Option<T> {
        // SAFETY: a COM call on a live element; a missing pattern is an error, not a crash.
        unsafe { el.GetCurrentPattern(id) }.ok().and_then(|u| u.cast::<T>().ok())
    }

    fn value(el: &IUIAutomationElement) -> String {
        pattern::<IUIAutomationValuePattern>(el, UIA_ValuePatternId)
            // SAFETY: as above.
            .and_then(|p| unsafe { p.CurrentValue() }.ok())
            .map(|b| b.to_string())
            .unwrap_or_default()
    }

    fn scan(ua: &IUIAutomation, root: &IUIAutomationElement) -> Vec<Node> {
        let mut out = Vec::new();
        // SAFETY: COM calls on the launcher's accessibility tree; each failure just ends the scan.
        unsafe {
            let Ok(cond) = ua.CreateTrueCondition() else { return out };
            let Ok(all) = root.FindAll(TreeScope_Descendants, &cond) else { return out };
            let n = all.Length().unwrap_or(0);
            for i in 0..n {
                let Ok(el) = all.GetElement(i) else { continue };
                let name = el.CurrentName().map(|b| b.to_string()).unwrap_or_default();
                let kind = el.CurrentControlType().map(|t| t.0).unwrap_or(0);
                out.push(Node { name, kind, el });
            }
        }
        out
    }

    fn press_up(ua: &IUIAutomation, el: &IUIAutomationElement) -> bool {
        if press(el) {
            return true;
        }
        // dev.317: the launcher's list rows may be plain text inside a clickable row: try the
        // element around it, a few levels up.
        // SAFETY: COM calls on the launcher's tree; failures just stop the walk.
        let Ok(walker) = (unsafe { ua.RawViewWalker() }) else { return false };
        let mut now = el.clone();
        for _ in 0..3 {
            let Ok(parent) = (unsafe { walker.GetParentElement(&now) }) else { return false };
            if press(&parent) {
                return true;
            }
            now = parent;
        }
        false
    }

    fn press(el: &IUIAutomationElement) -> bool {
        if let Some(p) = pattern::<IUIAutomationSelectionItemPattern>(el, UIA_SelectionItemPatternId) {
            // SAFETY: as above.
            if unsafe { p.Select() }.is_ok() {
                return true;
            }
        }
        if let Some(p) = pattern::<IUIAutomationInvokePattern>(el, UIA_InvokePatternId) {
            // SAFETY: as above.
            if unsafe { p.Invoke() }.is_ok() {
                return true;
            }
        }
        if let Some(p) = pattern::<IUIAutomationLegacyIAccessiblePattern>(el, UIA_LegacyIAccessiblePatternId) {
            // SAFETY: as above.
            if unsafe { p.DoDefaultAction() }.is_ok() {
                return true;
            }
        }
        false
    }

    /// The launcher's main window: a visible top-level window of eve-online.exe.
    fn launcher_window() -> Option<isize> {
        use windows_sys::Win32::Foundation::{BOOL, HWND as RawHwnd, LPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindow, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, GW_OWNER};
        unsafe extern "system" fn each(hwnd: RawHwnd, data: LPARAM) -> BOOL {
            // SAFETY: `data` is the Vec below, alive for the whole EnumWindows call.
            let list = unsafe { &mut *(data as *mut Vec<(isize, u32)>) };
            let mut pid = 0u32;
            // SAFETY: plain queries on a window handle EnumWindows gave us.
            unsafe {
                if IsWindowVisible(hwnd) != 0 && GetWindow(hwnd, GW_OWNER).is_null() {
                    let mut r = std::mem::zeroed::<windows_sys::Win32::Foundation::RECT>();
                    if GetWindowRect(hwnd, &mut r) != 0 && r.right - r.left >= 400 && r.bottom - r.top >= 300 {
                        GetWindowThreadProcessId(hwnd, &mut pid);
                        list.push((hwnd as isize, pid));
                    }
                }
            }
            1
        }
        let mut found: Vec<(isize, u32)> = Vec::new();
        // SAFETY: the callback only pushes into the Vec.
        unsafe { EnumWindows(Some(each), &mut found as *mut Vec<(isize, u32)> as LPARAM) };
        found.into_iter().find(|(_, pid)| program_name(*pid).is_some_and(|n| n.eq_ignore_ascii_case("eve-online.exe"))).map(|(h, _)| h)
    }

    fn program_name(pid: u32) -> Option<String> {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
        // SAFETY: opened for limited queries only, closed below.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: `buf` holds `len` characters.
        let ok = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) } != 0;
        // SAFETY: the handle opened above.
        unsafe { CloseHandle(process) };
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]).rsplit(['\\', '/']).next().unwrap_or("").to_string())
    }

    fn launch_button(nodes: &[Node]) -> Option<&Node> {
        nodes.iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim().eq_ignore_ascii_case("launch"))
    }

    /// The "Pick a launch group" box: a combo box, or an edit box named after it.
    fn group_box(nodes: &[Node]) -> Option<&Node> {
        let boxy = |n: &&Node| n.kind == UIA_ComboBoxControlTypeId.0 || n.kind == UIA_EditControlTypeId.0;
        let named = |n: &&Node| n.name.to_lowercase().contains("launch group") || value(&n.el).to_lowercase().contains("launch group");
        nodes
            .iter()
            .find(|n| boxy(n) && named(n))
            .or_else(|| nodes.iter().find(|n| n.kind == UIA_ComboBoxControlTypeId.0))
    }

    fn log_tree(nodes: &[Node]) {
        // dev.317: named controls and every box / list one (the unnamed rest is noise), all of
        // them (dev.316's first 400 stopped before the launch group box).
        let lines: Vec<String> = nodes
            .iter()
            .filter(|n| !n.name.trim().is_empty() || [UIA_ComboBoxControlTypeId.0, UIA_EditControlTypeId.0, UIA_ListControlTypeId.0, UIA_ListItemControlTypeId.0].contains(&n.kind))
            .take(1500)
            .map(|n| format!("{}:{}{}", n.kind, n.name.chars().take(30).collect::<String>(), describe_patterns(&n.el)))
            .collect();
        log::info!("launch group: the launcher's controls (type:name[patterns]): {}", lines.join(" | "));
    }

    /// Which of the patterns we use an element offers, for the log: e.g. "[value=DailyLogin, expand]".
    fn describe_patterns(el: &IUIAutomationElement) -> String {
        let mut out = Vec::new();
        if let Some(p) = pattern::<IUIAutomationValuePattern>(el, UIA_ValuePatternId) {
            // SAFETY: as above.
            let v = unsafe { p.CurrentValue() }.map(|b| b.to_string()).unwrap_or_default();
            out.push(format!("value={}", v.chars().take(30).collect::<String>()));
        }
        if pattern::<IUIAutomationExpandCollapsePattern>(el, UIA_ExpandCollapsePatternId).is_some() {
            out.push("expand".into());
        }
        if pattern::<IUIAutomationInvokePattern>(el, UIA_InvokePatternId).is_some() {
            out.push("invoke".into());
        }
        if pattern::<IUIAutomationSelectionItemPattern>(el, UIA_SelectionItemPatternId).is_some() {
            out.push("select".into());
        }
        if out.is_empty() {
            String::new()
        } else {
            format!("[{}]", out.join(", "))
        }
    }

    /// The group's row in the launcher's open list: a list item named after it, else any named
    /// element that isn't the box itself.
    fn group_row(nodes: Vec<Node>, group: &str) -> Option<Node> {
        let mut rows: Vec<Node> = nodes.into_iter().filter(|n| same_group(&n.name, group) && n.kind != UIA_ComboBoxControlTypeId.0 && n.kind != UIA_EditControlTypeId.0).collect();
        rows.sort_by_key(|n| if n.kind == UIA_ListItemControlTypeId.0 { 0 } else { 1 });
        rows.into_iter().next()
    }

    /// dev.319: typing into the launcher's box, as Tsa would. Keys go only to the launcher:
    /// every send checks that the launcher's window is the one in front, so nothing can land in
    /// an EVE client (or anywhere else).
    mod keys {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_RETURN,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};

        fn is_front(hwnd: isize) -> bool {
            // SAFETY: plain query.
            unsafe { GetForegroundWindow() as isize == hwnd }
        }

        /// Bring the launcher to the front (Peepshow is in front after its button was pressed,
        /// so Windows allows it). True when it's there.
        pub fn front(hwnd: isize) -> bool {
            // SAFETY: plain window call on the launcher's window.
            unsafe { SetForegroundWindow(hwnd as _) };
            std::thread::sleep(std::time::Duration::from_millis(250));
            is_front(hwnd)
        }

        fn key(vk: VIRTUAL_KEY, scan: u16, flags: u32) -> INPUT {
            INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
        }

        fn send(hwnd: isize, inputs: &[INPUT]) -> bool {
            if super::lockout::stopped() || !is_front(hwnd) {
                return false;
            }
            // SAFETY: `inputs` is a slice of fully set up keyboard inputs.
            unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
            true
        }

        /// Ctrl+A (clear what's in the box), then the name, letter by letter.
        pub fn select_all_and_type(hwnd: isize, text: &str) -> bool {
            const VK_A: VIRTUAL_KEY = 0x41;
            if !send(hwnd, &[key(VK_CONTROL, 0, 0), key(VK_A, 0, 0), key(VK_A, 0, KEYEVENTF_KEYUP), key(VK_CONTROL, 0, KEYEVENTF_KEYUP)]) {
                return false;
            }
            for unit in text.encode_utf16() {
                if !send(hwnd, &[key(0, unit, KEYEVENTF_UNICODE), key(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)]) {
                    return false;
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            true
        }

        /// dev.355 (Tsa: the launch groups page is laggy): Ctrl+A, then the text letter by letter
        /// `gap_ms` apart.
        pub fn type_slow(hwnd: isize, text: &str, gap_ms: u64) -> bool {
            const VK_A: VIRTUAL_KEY = 0x41;
            if !send(hwnd, &[key(VK_CONTROL, 0, 0), key(VK_A, 0, 0), key(VK_A, 0, KEYEVENTF_KEYUP), key(VK_CONTROL, 0, KEYEVENTF_KEYUP)]) {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
            for unit in text.encode_utf16() {
                if !send(hwnd, &[key(0, unit, KEYEVENTF_UNICODE), key(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)]) {
                    return false;
                }
                std::thread::sleep(std::time::Duration::from_millis(gap_ms));
            }
            true
        }

        /// Press and hold the left mouse button at (x, y) for `ms`, then let go and put the mouse
        /// back. Only while the launcher is in front and is the window at that spot.
        pub fn hold_at(hwnd: isize, x: i32, y: i32, ms: u64) -> Result<(), String> {
            use windows_sys::Win32::Foundation::POINT;
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT};
            use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GetCursorPos, SetCursorPos, WindowFromPoint, GA_ROOT};
            let mouse = |flags| INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } };
            let mut was = POINT { x: 0, y: 0 };
            // SAFETY: plain cursor and window queries.
            unsafe {
                GetCursorPos(&mut was);
                let at = WindowFromPoint(POINT { x, y });
                if GetAncestor(at, GA_ROOT) as isize != hwnd {
                    return Err("Something covers that spot in the launcher: nothing pressed.".into());
                }
                SetCursorPos(x, y);
            }
            std::thread::sleep(std::time::Duration::from_millis(60));
            if !send(hwnd, &[mouse(MOUSEEVENTF_LEFTDOWN)]) {
                // SAFETY: as above.
                unsafe { SetCursorPos(was.x, was.y) };
                return Err("The launcher lost the front: nothing pressed.".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(ms));
            // Always let go, whatever is in front now.
            // SAFETY: a fully set up mouse input.
            unsafe {
                let up = [mouse(MOUSEEVENTF_LEFTUP)];
                SendInput(1, up.as_ptr(), std::mem::size_of::<INPUT>() as i32);
                SetCursorPos(was.x, was.y);
            }
            Ok(())
        }

        /// Shift+Tab, Shift+Tab, Enter (closes the Manage screen, as Tsa found).
        pub fn shift_tab_twice_enter(hwnd: isize) -> bool {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_SHIFT, VK_TAB};
            for _ in 0..2 {
                if !send(hwnd, &[key(VK_SHIFT, 0, 0), key(VK_TAB, 0, 0), key(VK_TAB, 0, KEYEVENTF_KEYUP), key(VK_SHIFT, 0, KEYEVENTF_KEYUP)]) {
                    return false;
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            send(hwnd, &[key(VK_RETURN, 0, 0), key(VK_RETURN, 0, KEYEVENTF_KEYUP)])
        }

        /// Enter: take the highlighted row.
        pub fn enter(hwnd: isize) -> bool {
            send(hwnd, &[key(VK_RETURN, 0, 0), key(VK_RETURN, 0, KEYEVENTF_KEYUP)])
        }

        /// Down: the next row in a list.
        pub fn down(hwnd: isize) -> bool {
            send(hwnd, &[key(VK_DOWN, 0, 0), key(VK_DOWN, 0, KEYEVENTF_KEYUP)])
        }

        /// Up: the row before in a list.
        pub fn up(hwnd: isize) -> bool {
            let vk = windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_UP;
            send(hwnd, &[key(vk, 0, 0), key(vk, 0, KEYEVENTF_KEYUP)])
        }

        fn tap(hwnd: isize, vk: VIRTUAL_KEY, shift: bool) -> bool {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_SHIFT;
            if shift {
                send(hwnd, &[key(VK_SHIFT, 0, 0), key(vk, 0, 0), key(vk, 0, KEYEVENTF_KEYUP), key(VK_SHIFT, 0, KEYEVENTF_KEYUP)])
            } else {
                send(hwnd, &[key(vk, 0, 0), key(vk, 0, KEYEVENTF_KEYUP)])
            }
        }

        /// dev.357 (Tsa: "use tab, shift tab, arrows, and enter"): Tab / Shift+Tab.
        pub fn tab(hwnd: isize, back: bool) -> bool {
            tap(hwnd, windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_TAB, back)
        }

        /// Esc: close an open list.
        pub fn escape(hwnd: isize) -> bool {
            tap(hwnd, windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE, false)
        }

        /// Ctrl+A, Backspace: empty the box (after a row is added, the launcher leaves the typed
        /// account in the new empty row's box).
        pub fn clear(hwnd: isize) -> bool {
            const VK_A: VIRTUAL_KEY = 0x41;
            send(hwnd, &[key(VK_CONTROL, 0, 0), key(VK_A, 0, 0), key(VK_A, 0, KEYEVENTF_KEYUP), key(VK_CONTROL, 0, KEYEVENTF_KEYUP)])
                && tap(hwnd, windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_BACK, false)
        }

        /// Down then Enter: the first match in the list.
        pub fn down_enter(hwnd: isize) -> bool {
            send(hwnd, &[key(VK_DOWN, 0, 0), key(VK_DOWN, 0, KEYEVENTF_KEYUP)]) && {
                std::thread::sleep(std::time::Duration::from_millis(150));
                send(hwnd, &[key(VK_RETURN, 0, 0), key(VK_RETURN, 0, KEYEVENTF_KEYUP)])
            }
        }
    }

    fn connect() -> Result<(isize, IUIAutomation, IUIAutomationElement), String> {
        let hwnd = launcher_window().ok_or("Open the EVE launcher (signed in) first.")?;
        // SAFETY: COM set up for this worker thread; the automation object is released when dropped.
        let ua: IUIAutomation = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).map_err(|e| format!("Windows' accessibility interface isn't available: {e}"))?
        };
        // SAFETY: as above.
        let root = unsafe { ua.ElementFromHandle(HWND(hwnd as _)) }.map_err(|e| format!("couldn't reach the launcher: {e}"))?;
        Ok((hwnd, ua, root))
    }

    /// One control for the survey: "type:name[value=…, on/off, selected]".
    fn survey_line(n: &Node) -> String {
        let mut extra = Vec::new();
        let v = value(&n.el);
        if !v.is_empty() {
            extra.push(format!("value={v}"));
        }
        if let Some(t) = pattern::<IUIAutomationTogglePattern>(&n.el, UIA_TogglePatternId) {
            // SAFETY: as above.
            let on = unsafe { t.CurrentToggleState() }.map(|s| s.0 == 1).unwrap_or(false);
            extra.push(if on { "on".into() } else { "off".into() });
        }
        if let Some(p) = pattern::<IUIAutomationSelectionItemPattern>(&n.el, UIA_SelectionItemPatternId) {
            // SAFETY: as above.
            if unsafe { p.CurrentIsSelected() }.is_ok_and(|b| b.as_bool()) {
                extra.push("selected".into());
            }
        }
        let tail = if extra.is_empty() { String::new() } else { format!("[{}]", extra.join(", ")) };
        format!("{}:{}{}", n.kind, n.name.trim(), tail)
    }

    /// The account rows' names, top to bottom: the buttons between the news list and ADD ACCOUNT.
    fn account_rows(nodes: &[Node]) -> Vec<String> {
        let buttons: Vec<&Node> = nodes.iter().filter(|n| n.kind == UIA_ButtonControlTypeId.0).collect();
        let Some(end) = buttons.iter().position(|n| n.name.trim().eq_ignore_ascii_case("add account")) else { return Vec::new() };
        let start = buttons.iter().position(|n| n.name.trim().eq_ignore_ascii_case("view news archive")).map_or(0, |i| i + 1);
        buttons[start..end].iter().filter_map(|n| super::account_of_row(&n.name)).collect()
    }

    fn panel_at(nodes: &[Node]) -> Option<usize> {
        super::panel_start(&nodes.iter().enumerate().filter(|(_, n)| n.kind == UIA_ButtonControlTypeId.0).map(|(i, n)| (i, n.name.clone())).collect::<Vec<_>>())
    }

    /// The right-hand panel: every control after the LAUNCH button, up to the server status line.
    fn panel(nodes: &[Node]) -> Vec<String> {
        let Some(at) = panel_at(nodes) else { return Vec::new() };
        nodes[at..]
            .iter()
            .take_while(|n| !n.name.trim().starts_with("Tranquility"))
            .filter(|n| !n.name.trim().is_empty() || !value(&n.el).is_empty())
            .take(300)
            .map(survey_line)
            .collect()
    }

    /// Every named control in the launcher, as survey lines.
    fn whole(ua: &IUIAutomation, root: &IUIAutomationElement) -> Vec<String> {
        scan(ua, root).iter().filter(|n| !n.name.trim().is_empty() || !value(&n.el).is_empty()).take(1500).map(survey_line).collect()
    }

    /// Press the button with exactly this name in Account Settings and return what appeared
    /// (every control that wasn't there before, in order). None: no such button.
    fn sub_page(ua: &IUIAutomation, root: &IUIAutomationElement, name: &str) -> Option<Vec<String>> {
        let before = whole(ua, root);
        let nodes = scan(ua, root);
        let button = nodes.iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim().eq_ignore_ascii_case(name))?;
        if !press(&button.el) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(800));
        let seen: std::collections::HashSet<&String> = before.iter().collect();
        Some(whole(ua, root).into_iter().filter(|l| !seen.contains(l)).collect())
    }

    /// Back to Account Settings' first page (Select Client Profile): true when its profile box shows.
    fn back_to_profile(ua: &IUIAutomation, root: &IUIAutomationElement) -> bool {
        let nodes = scan(ua, root);
        if let Some(button) = nodes.iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim().eq_ignore_ascii_case("select client profile")) {
            let _ = press(&button.el);
            std::thread::sleep(Duration::from_millis(600));
        }
        scan(ua, root).iter().any(|n| n.name.trim().eq_ignore_ascii_case("choose profile"))
    }

    /// 30 Nov: press MANAGE, then open each launch group in turn (its ⌄, through the accessibility
    /// tree) and read its rows: user account, character, client profile. Each group is closed
    /// again after; nothing is edited. The Manage screen is left open.
    /// dev.337: close the Manage screen. Its ✕ has no name: it's the unnamed button level with the
    /// "Launch Groups" heading, right of it. Else Shift+Tab twice and Enter (Tsa: that closes it),
    /// only with the launcher in front.
    fn close_manage(hwnd: isize, ua: &IUIAutomation, root: &IUIAutomationElement) {
        let nodes = scan(ua, root);
        let heading = nodes.iter().filter(|n| n.kind == UIA_TextControlTypeId.0 && n.name.trim() == "Launch Groups").filter_map(|n| rect_of(&n.el)).max_by_key(|r| r.2 - r.0);
        if let Some(h) = heading {
            let mid = (h.1 + h.3) / 2;
            let close = nodes
                .iter()
                .filter(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim().is_empty())
                .filter_map(|n| rect_of(&n.el).map(|r| (n, r)))
                .filter(|(_, r)| r.0 > h.2 && (((r.1 + r.3) / 2) - mid).abs() < 40)
                .max_by_key(|(_, r)| r.0);
            if let Some((button, _)) = close {
                if press(&button.el) {
                    log::info!("launcher survey: closed the Manage screen (its ✕)");
                    return;
                }
            }
        }
        if keys::front(hwnd) && keys::shift_tab_twice_enter(hwnd) {
            log::info!("launcher survey: closed the Manage screen (Shift+Tab, Shift+Tab, Enter)");
        } else {
            log::info!("launcher survey: left the Manage screen open (couldn't find its ✕)");
        }
    }

    fn read_launch_groups(hwnd: isize, ua: &IUIAutomation, root: &IUIAutomationElement) -> serde_json::Value {
        let nodes = scan(ua, root);
        if let Some(button) = nodes.iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim().eq_ignore_ascii_case("manage")) {
            let _ = press(&button.el);
        }
        // The Manage screen: its CREATE button shows once it's up (a few seconds at most).
        let mut nodes = Vec::new();
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(300));
            nodes = scan(ua, root);
            if nodes.iter().any(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim() == "CREATE") {
                break;
            }
        }
        let Some(create) = nodes.iter().position(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim() == "CREATE") else {
            return serde_json::json!({ "error": "the Manage screen didn't open" });
        };
        let names: Vec<String> = nodes[create + 1..]
            .iter()
            .filter(|n| n.kind == UIA_ButtonControlTypeId.0 && pattern::<IUIAutomationExpandCollapsePattern>(&n.el, UIA_ExpandCollapsePatternId).is_some())
            .map(|n| n.name.trim().to_string())
            .collect();
        let mut groups = Vec::new();
        for name in &names {
            let nodes = scan(ua, root);
            let Some(button) = nodes.iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim() == name) else { continue };
            let Some(ec) = pattern::<IUIAutomationExpandCollapsePattern>(&button.el, UIA_ExpandCollapsePatternId) else { continue };
            // SAFETY: as above.
            let was_open = unsafe { ec.CurrentExpandCollapseState() }.is_ok_and(|s| s.0 != 0);
            if !was_open {
                // SAFETY: as above.
                let _ = unsafe { ec.Expand() };
            }
            // dev.336: the Manage screen is slow (6 of 11 groups read empty after 600 ms): wait
            // until the group's rows are there and stop changing, up to 6 s.
            let mut nodes = Vec::new();
            let mut last = usize::MAX;
            for _ in 0..12 {
                std::thread::sleep(Duration::from_millis(500));
                nodes = scan(ua, root);
                let boxes = nodes.iter().filter(|n| n.kind == UIA_EditControlTypeId.0 && n.name.trim().eq_ignore_ascii_case("user account")).count();
                if boxes > 0 && boxes == last {
                    break;
                }
                last = boxes;
            }
            let at = nodes.iter().position(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim() == name).unwrap_or(nodes.len());
            let end = nodes[at.saturating_add(1).min(nodes.len())..]
                .iter()
                .position(|n| n.kind == UIA_ButtonControlTypeId.0 && names.iter().any(|g| g == n.name.trim()))
                .map_or(nodes.len(), |i| at + 1 + i);
            let rows = super::group_rows(&nodes[(at + 1).min(end)..end].iter().filter(|n| n.kind == UIA_EditControlTypeId.0).map(|n| (n.name.trim().to_string(), value(&n.el))).collect::<Vec<_>>());
            groups.push(serde_json::json!({ "name": name, "members": rows.iter().map(|(a, c, p)| serde_json::json!({ "account": a, "character": c, "profile": p })).collect::<Vec<_>>() }));
            if !was_open {
                if let Some(button) = scan(ua, root).iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim() == name) {
                    if let Some(ec) = pattern::<IUIAutomationExpandCollapsePattern>(&button.el, UIA_ExpandCollapsePatternId) {
                        // SAFETY: as above.
                        let _ = unsafe { ec.Collapse() };
                    }
                }
                std::thread::sleep(Duration::from_millis(800));
            }
        }
        close_manage(hwnd, ua, root);
        serde_json::json!({ "groups": groups })
    }

    /// 30 Nov: for the launch group editor to come: open the Manage screen, open the first group
    /// with characters, open one row's Character list (through the tree, nothing picked) and
    /// write what appears to the log; then close it all again.
    pub fn learn_dropdown() -> Result<String, String> {
        let (hwnd, ua, root) = connect()?;
        let has_create = |ua: &IUIAutomation, root: &IUIAutomationElement| scan(ua, root).iter().any(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim() == "CREATE");
        if !has_create(&ua, &root) {
            let nodes = scan(&ua, &root);
            let launch = panel_at(&nodes).unwrap_or(0);
            if let Some(tab) = nodes[launch..].iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim().eq_ignore_ascii_case("account settings")) {
                let _ = press(&tab.el);
                std::thread::sleep(Duration::from_millis(800));
            }
            if sub_page(&ua, &root, "Manage Launch Groups").is_none() {
                return Err("Couldn't open Account Settings → Manage Launch Groups (open an account in the launcher first).".into());
            }
            if let Some(b) = scan(&ua, &root).iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim().eq_ignore_ascii_case("manage")) {
                let _ = press(&b.el);
            }
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(300));
                if has_create(&ua, &root) {
                    break;
                }
            }
        }
        let nodes = scan(&ua, &root);
        let Some(group) = nodes.iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && ["Daisy Bhaals", "Daisy", "The Shady Fleet"].contains(&n.name.trim())) else {
            return Err("The Manage screen didn't open.".into());
        };
        let group_name = group.name.trim().to_string();
        let Some(ec) = pattern::<IUIAutomationExpandCollapsePattern>(&group.el, UIA_ExpandCollapsePatternId) else { return Err("That group can't be opened.".into()) };
        // SAFETY: as above.
        let _ = unsafe { ec.Expand() };
        std::thread::sleep(Duration::from_millis(2500));
        let nodes = scan(&ua, &root);
        let at = nodes.iter().position(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim() == group_name).unwrap_or(0);
        // A row: User account combo, Character combo, Client profile combo: the second one.
        let combos: Vec<&Node> = nodes[at..].iter().filter(|n| n.kind == UIA_ComboBoxControlTypeId.0).take(3).collect();
        let Some(combo) = combos.get(1) else { return Err("Couldn't find a row's Character box.".into()) };
        let before = whole(&ua, &root);
        let opened = pattern::<IUIAutomationExpandCollapsePattern>(&combo.el, UIA_ExpandCollapsePatternId).map(|p| {
            // SAFETY: as above.
            let _ = unsafe { p.Expand() };
            p
        });
        std::thread::sleep(Duration::from_millis(1200));
        let seen: std::collections::HashSet<&String> = before.iter().collect();
        let mut appeared: Vec<String> = whole(&ua, &root).into_iter().filter(|l| !seen.contains(l)).collect();
        // Unnamed list items too (their kind is what we need).
        appeared.extend(scan(&ua, &root).iter().filter(|n| [UIA_ListControlTypeId.0, UIA_ListItemControlTypeId.0].contains(&n.kind)).take(40).map(|n| format!("{}:{}{}", n.kind, n.name.trim(), describe_patterns(&n.el))));
        log::info!("launcher dropdown ({group_name}, a row's Character list): {}", appeared.join(" | "));
        if let Some(p) = opened {
            // SAFETY: as above.
            let _ = unsafe { p.Collapse() };
        }
        std::thread::sleep(Duration::from_millis(500));
        // SAFETY: as above.
        let _ = unsafe { ec.Collapse() };
        std::thread::sleep(Duration::from_millis(800));
        close_manage(hwnd, &ua, &root);
        Ok(format!("Learned a Character list ({} controls) from {group_name}; written to Peepshow's log.", appeared.len()))
    }

    pub fn survey() -> Result<String, String> {
        let (hwnd, ua, root) = connect()?;
        // The launcher builds its tree when it's first asked: the first look can be empty.
        let mut accounts = Vec::new();
        for _ in 0..8 {
            accounts = account_rows(&scan(&ua, &root));
            if !accounts.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        if accounts.is_empty() {
            return Err("Couldn't see the launcher's account list (open its EVE Online page).".into());
        }
        let started = std::time::Instant::now();
        let mut out = Vec::new();
        // A tab that doesn't change the panel (e.g. one that opens a web page instead) is
        // read once, then left alone for the other accounts.
        let mut skip: Vec<&str> = Vec::new();
        for account in &accounts {
            let nodes = scan(&ua, &root);
            let Some(row) = nodes.iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && super::row_of_account(&n.name, account)) else { continue };
            if super::row_closed(&row.name, account) {
                let _ = press(&row.el);
                std::thread::sleep(Duration::from_millis(700));
            }
            let nodes = scan(&ua, &root);
            let row_name = nodes.iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && super::row_of_account(&n.name, account)).map(|n| n.name.trim().to_string()).unwrap_or_default();
            let mut tabs = serde_json::Map::new();
            let mut before = panel(&scan(&ua, &root));
            for tab in ["EVE Online", "PLEX", "Clone State", "Account Settings"] {
                if skip.contains(&tab) {
                    continue;
                }
                let nodes = scan(&ua, &root);
                let launch = panel_at(&nodes).unwrap_or(0);
                let Some(button) = nodes[launch..].iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && super::is_tab(&n.name, tab)) else { continue };
                let title = button.name.trim().to_string();
                let _ = press(&button.el);
                std::thread::sleep(Duration::from_millis(700));
                let now = panel(&scan(&ua, &root));
                if now == before && !now.is_empty() && tab != "EVE Online" {
                    log::info!("launcher survey: the {tab} tab didn't change the panel; not reading it on the other accounts");
                    skip.push(tab);
                }
                tabs.insert(tab.to_string(), serde_json::json!({ "tab": title, "panel": now.clone() }));
                before = now;
                // 30 Nov: Account Settings has its own sub-pages. Launch Settings is read on every
                // account; the buttons are picked by their exact names only (never "Remove Account").
                if tab == "Account Settings" && !skip.contains(&"Launch Settings") {
                    if let Some(lines) = sub_page(&ua, &root, "Launch Settings") {
                        tabs.insert("Launch Settings".into(), serde_json::json!({ "tab": "Launch Settings", "panel": lines }));
                        // dev.333: the profile page can take a moment to come back (account 8 of 33
                        // took longer and the rest were skipped): try a few times, and go on anyway.
                        if !(0..4).any(|_| back_to_profile(&ua, &root)) {
                            log::warn!("launcher survey: {account}: Select Client Profile didn't come back after Launch Settings");
                        }
                    }
                }
            }
            out.push(serde_json::json!({ "account": account, "row": row_name, "tabs": tabs }));
        }
        // Manage Launch Groups once, on the last account, as the last step (it may open a screen
        // of its own: it's left open for you to close).
        // dev.333: that page only explains launch groups; its MANAGE button opens the list.
        let manage = sub_page(&ua, &root, "Manage Launch Groups").map(|_| read_launch_groups(hwnd, &ua, &root));
        let report = serde_json::json!({ "manage_launch_groups": manage, "at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0), "accounts": out });
        if let (Some(path), Ok(text)) = (crate::shared::app_config_plain("launcher-survey.json"), serde_json::to_string_pretty(&report)) {
            let _ = crate::safefile::save(path, text);
        }
        log::info!("launcher survey: {} accounts in {} s: {}", out.len(), started.elapsed().as_secs(), report);
        // Say so when the tabs didn't come along, instead of leaving it looking done.
        let states = out.iter().filter(|a| a["tabs"]["Clone State"]["panel"].as_array().is_some_and(|p| !p.is_empty())).count();
        if states < out.len() {
            log::warn!("launcher survey: Clone State read on {states} of {} accounts", out.len());
            return Ok(format!("Read {} accounts in the launcher, but Omega and PLEX on only {states} of them. Leave the launcher open on its EVE Online page and try again.", out.len()));
        }
        Ok(format!("Done: read all {} accounts in the launcher ({} s).", out.len(), started.elapsed().as_secs()))
    }

    pub fn record() -> Result<String, String> {
        let (_, ua, root) = connect()?;
        let mut nodes = Vec::new();
        for _ in 0..4 {
            nodes = scan(&ua, &root);
            if nodes.iter().any(|n| !n.name.trim().is_empty()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        log_tree(&nodes);
        Ok(format!("Recorded the launcher's screen ({} controls) in Peepshow's log.", nodes.len()))
    }

    /// The character the launcher has selected: the text just after its PLAY NOW button.
    fn selected_character(nodes: &[Node]) -> Option<String> {
        let at = nodes.iter().position(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim().eq_ignore_ascii_case("play now"))?;
        nodes[at + 1..].iter().find(|n| n.kind == UIA_TextControlTypeId.0 && !n.name.trim().is_empty()).map(|n| n.name.trim().to_string())
    }

    fn play_button(nodes: &[Node]) -> Option<&Node> {
        nodes.iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim().eq_ignore_ascii_case("play now"))
    }

    fn rect_of(el: &IUIAutomationElement) -> Option<(i32, i32, i32, i32)> {
        // SAFETY: as above.
        let r = unsafe { el.CurrentBoundingRectangle() }.ok()?;
        (r.right > r.left && r.bottom > r.top).then_some((r.left, r.top, r.right, r.bottom))
    }

    /// Open an account's row (click it unless it's open already). Its nodes after.
    fn open_row(ua: &IUIAutomation, root: &IUIAutomationElement, account: &str) -> Result<Vec<Node>, String> {
        use super::row_of_account;
        let mut nodes = Vec::new();
        for _ in 0..6 {
            nodes = scan(ua, root);
            if nodes.iter().any(|n| n.kind == UIA_ButtonControlTypeId.0 && row_of_account(&n.name, account)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let Some(row) = nodes.iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && row_of_account(&n.name, account)) else {
            log_tree(&nodes);
            return Err(format!("The launcher has no account \"{account}\" in its list (open its EVE Online page; names as it shows them, e.g. Tsawind2)."));
        };
        if row.name.trim().len() > account.trim().len() {
            return Ok(nodes);
        }
        if !press(&row.el) {
            return Err(format!("Couldn't click \"{account}\" in the launcher."));
        }
        std::thread::sleep(Duration::from_millis(800));
        let nodes = scan(ua, root);
        if !nodes.iter().any(|n| n.kind == UIA_ButtonControlTypeId.0 && row_of_account(&n.name, account) && n.name.trim().len() > account.trim().len()) {
            log_tree(&nodes);
            return Err(format!("Clicked \"{account}\" but the launcher didn't open it."));
        }
        Ok(nodes)
    }

    pub fn play_character(account: &str, character: &str) -> Result<String, String> {
        use super::{row_of_account, same_group};
        let (hwnd, ua, root) = connect()?;
        let nodes = open_row(&ua, &root, account)?;
        let row = nodes
            .iter()
            .find(|n| n.kind == UIA_ButtonControlTypeId.0 && row_of_account(&n.name, account))
            .and_then(|n| rect_of(&n.el))
            .ok_or("Couldn't see where the account's row is.")?;
        // 30 Nov (Tsa's launcher): an open row is one button named "<characters…> <account>";
        // the portraits inside it have no names of their own. It holds three character slots,
        // one above the other, portraits at the left. Find which slot is the character: click
        // each slot (a short click only selects it) and read the selected name beside PLAY NOW.
        let width = row.2 - row.0;
        let height = row.3 - row.1;
        let slot = |i: i32| (row.0 + width * 12 / 100, row.1 + height * (2 * i + 1) / 6);
        let row_name = nodes.iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && row_of_account(&n.name, account)).map(|n| n.name.clone()).unwrap_or_default();
        if !row_name.to_lowercase().contains(&character.trim().to_lowercase()) {
            log_tree(&nodes);
            return Err(format!("\"{character}\" isn't on account \"{account}\" in the launcher."));
        }
        if !keys::front(hwnd) {
            return Err("The launcher didn't come to the front: nothing pressed.".into());
        }
        let mut found = None;
        for i in 0..3 {
            let (x, y) = slot(i);
            keys::hold_at(hwnd, x, y, 60)?;
            std::thread::sleep(Duration::from_millis(500));
            if selected_character(&scan(&ua, &root)).is_some_and(|c| same_group(&c, character)) {
                found = Some(i);
                break;
            }
        }
        let Some(i) = found else {
            log_tree(&scan(&ua, &root));
            return Err(format!("Couldn't find \"{character}\"'s portrait in \"{account}\"'s row."));
        };
        let (x, y) = slot(i);
        if !keys::front(hwnd) {
            return Err("The launcher didn't come to the front: nothing pressed.".into());
        }
        keys::hold_at(hwnd, x, y, 2000)?;
        log::info!("launch group: held the mouse on \"{character}\" ({account}, slot {} at {x},{y}; row {row:?}) for Quick launch", i + 1);
        Ok(format!("Quick-launched \"{character}\"."))
    }

    pub fn play_account(account: &str) -> Result<String, String> {
        use super::row_of_account;
        let (_, ua, root) = connect()?;
        let mut nodes = Vec::new();
        for _ in 0..6 {
            nodes = scan(&ua, &root);
            if nodes.iter().any(|n| n.kind == UIA_ButtonControlTypeId.0 && row_of_account(&n.name, account)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let Some(row) = nodes.iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && row_of_account(&n.name, account)) else {
            log_tree(&nodes);
            return Err(format!("The launcher has no account \"{account}\" in its list (open its EVE Online page; names as it shows them, e.g. Tsawind2)."));
        };
        // A row that's already open is named with its characters first: no need to click it.
        let open = row.name.trim().len() > account.trim().len();
        if !open {
            if !press(&row.el) {
                return Err(format!("Couldn't click \"{account}\" in the launcher."));
            }
            std::thread::sleep(Duration::from_millis(800));
            nodes = scan(&ua, &root);
            let now_open = nodes.iter().any(|n| n.kind == UIA_ButtonControlTypeId.0 && row_of_account(&n.name, account) && n.name.trim().len() > account.trim().len());
            if !now_open {
                log_tree(&nodes);
                return Err(format!("Clicked \"{account}\" but the launcher didn't open it: not playing."));
            }
        }
        let Some(play) = play_button(&nodes) else {
            if nodes.iter().any(|n| n.name.to_lowercase().contains("client is running")) {
                return Err(format!("\"{account}\" is already running."));
            }
            log_tree(&nodes);
            return Err("Couldn't find the launcher's PLAY NOW button.".into());
        };
        if !press(&play.el) {
            return Err("Couldn't press PLAY NOW.".into());
        }
        log::info!("launch group: played account \"{account}\" in the launcher");
        Ok(format!("Starting \"{account}\"."))
    }

    /// Open the launcher's Manage screen (Account Settings → Manage Launch Groups → MANAGE) unless
    /// it's open; true when its CREATE button shows.
    fn open_manage(ua: &IUIAutomation, root: &IUIAutomationElement) -> bool {
        let has_create = || scan(ua, root).iter().any(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim() == "CREATE");
        if has_create() {
            return true;
        }
        let _ = press_tab(ua, root, "Account Settings");
        let _ = sub_page(ua, root, "Manage Launch Groups");
        if let Some(b) = scan(ua, root).iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim().eq_ignore_ascii_case("manage")) {
            let _ = press(&b.el);
        }
        (0..20).any(|_| {
            std::thread::sleep(Duration::from_millis(300));
            has_create()
        })
    }

    /// Type `text` into a launcher box that suggests as you type (focus, type, Down + Enter) and
    /// read it back. `find` finds the box again after each step (the screen redraws).
    fn type_pick(hwnd: isize, ua: &IUIAutomation, root: &IUIAutomationElement, find: &dyn Fn(&[Node]) -> Option<usize>, text: &str, pick: bool) -> Result<(), String> {
        // dev.355 (Tsa: "that launch groups page is kind of laggy"; PI 1 got tsawind20 and a
        // profile "I1Yo"): one box at a time, slowly. The keys only go in once that very box has
        // the keyboard; the list's pick is tried in turn (Down + Enter, Enter, Down Down + Enter…)
        // and each one is read back until it holds still: only the exact name counts.
        let read = |nodes: &[Node]| find(nodes).map(|i| value(&nodes[i].el));
        let settled = || -> String {
            let mut last = read(&scan(ua, root)).unwrap_or_default();
            for _ in 0..4 {
                std::thread::sleep(Duration::from_millis(500));
                let now = read(&scan(ua, root)).unwrap_or_default();
                if now == last {
                    return now;
                }
                last = now;
            }
            last
        };
        if read(&scan(ua, root)).is_some_and(|v| same_group(&v, text)) {
            return Ok(());
        }
        // 7 Dec (Daisy2: "Lost the box to type into"): the box may not be drawn yet.
        wait_for(ua, root, 8, |n| find(n).is_some());
        let tries: &[usize] = if pick { &[1, 0, 2, 3, 4, 5, 6] } else { &[0] };
        let mut shown = String::new();
        for &downs in tries {
            if !keys::front(hwnd) {
                return Err("The launcher lost the front: stopped.".into());
            }
            let mut focused = false;
            for _ in 0..3 {
                let nodes = scan(ua, root);
                let i = find(&nodes).ok_or("Lost the box to type into.")?;
                // SAFETY: as above.
                unsafe {
                    let _ = nodes[i].el.SetFocus();
                }
                std::thread::sleep(Duration::from_millis(600));
                // SAFETY: as above.
                focused = unsafe { ua.GetFocusedElement() }.ok().is_some_and(|f| unsafe { ua.CompareElements(&f, &nodes[i].el) }.is_ok_and(|b| b.as_bool()));
                if focused {
                    break;
                }
            }
            if !focused {
                return Err(format!("Couldn't put the cursor in the box for \"{text}\" (the launcher is busy?): stopped before typing."));
            }
            if !keys::type_slow(hwnd, text, 70) {
                return Err("The launcher lost the front while typing: stopped.".into());
            }
            std::thread::sleep(Duration::from_millis(1300));
            if pick {
                for _ in 0..downs {
                    if !keys::down(hwnd) {
                        return Err("The launcher lost the front: stopped.".into());
                    }
                    std::thread::sleep(Duration::from_millis(350));
                }
                if !keys::enter(hwnd) {
                    return Err("The launcher lost the front: stopped.".into());
                }
            }
            std::thread::sleep(Duration::from_millis(1200));
            shown = settled();
            if same_group(&shown, text) {
                return Ok(());
            }
            log::info!("launcher: box shows \"{shown}\" after typing \"{text}\" and {downs} Down; trying the next");
        }
        Err(format!("The launcher shows \"{shown}\" instead of \"{text}\": stopped."))
    }

    pub fn add_group_rows(group: &str, create: bool, rows: &[(String, String, String)]) -> Result<String, String> {
        let (hwnd, ua, root) = connect()?;
        if !open_manage(&ua, &root) {
            return Err("Couldn't open the launcher's Manage launch groups screen (open an account's row in the launcher first).".into());
        }
        if !keys::front(hwnd) {
            return Err("The launcher didn't come to the front, so nothing was typed.".into());
        }
        let group_button = |nodes: &[Node]| nodes.iter().position(|n| n.kind == UIA_ButtonControlTypeId.0 && same_group(&n.name, group) && pattern::<IUIAutomationExpandCollapsePattern>(&n.el, UIA_ExpandCollapsePatternId).is_some());
        if create && group_button(&scan(&ua, &root)).is_none() {
            let add_box = |nodes: &[Node]| nodes.iter().position(|n| n.kind == UIA_EditControlTypeId.0 && n.name.trim().eq_ignore_ascii_case("add launch group"));
            type_pick(hwnd, &ua, &root, &add_box, group, false)?;
            let nodes = scan(&ua, &root);
            let create_button = nodes.iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim() == "CREATE").ok_or("No CREATE button.")?;
            let _ = press(&create_button.el);
            std::thread::sleep(Duration::from_millis(1500));
            if group_button(&scan(&ua, &root)).is_none() {
                return Err(format!("Pressed CREATE but \"{group}\" didn't appear."));
            }
            log::info!("launcher: made launch group \"{group}\"");
        }
        // Open the group (its rows show below its button).
        {
            let nodes = scan(&ua, &root);
            let i = group_button(&nodes).ok_or(format!("The launcher has no group \"{group}\"."))?;
            if let Some(ec) = pattern::<IUIAutomationExpandCollapsePattern>(&nodes[i].el, UIA_ExpandCollapsePatternId) {
                // SAFETY: as above.
                if unsafe { ec.CurrentExpandCollapseState() }.is_ok_and(|s| s.0 == 0) {
                    let _ = unsafe { ec.Expand() };
                }
            }
            std::thread::sleep(Duration::from_millis(2500));
        }
        // The group's boxes: from its button to the next group's.
        let boxes = |nodes: &[Node], label: &str| -> Vec<usize> {
            let Some(start) = group_button(nodes) else { return Vec::new() };
            let end = nodes[start + 1..]
                .iter()
                .position(|n| n.kind == UIA_ButtonControlTypeId.0 && pattern::<IUIAutomationExpandCollapsePattern>(&n.el, UIA_ExpandCollapsePatternId).is_some() && !n.name.trim().is_empty())
                .map_or(nodes.len(), |i| start + 1 + i);
            (start + 1..end).filter(|&i| nodes[i].kind == UIA_EditControlTypeId.0 && nodes[i].name.trim().eq_ignore_ascii_case(label)).collect()
        };
        let mut added = 0;
        for (account, character, profile) in rows {
            // The empty row at the end: its User account box is the last one.
            let last_of = |label: &'static str| move |nodes: &[Node]| -> Option<usize> { boxes(nodes, label).last().copied() };
            type_pick(hwnd, &ua, &root, &last_of("User account"), account, true).map_err(|e| format!("{account}: {e} ({added} rows added)"))?;
            // Character from its list first (picking one puts the profile back to Default), then the profile.
            if !character.is_empty() {
                pick_character(hwnd, &ua, &root, group, account, character).map_err(|e| format!("{account} / {character}: {e} ({added} rows added)"))?;
            }
            if !profile.is_empty() {
                let profile_box = |nodes: &[Node]| -> Option<usize> { row_nodes(nodes, group).iter().rev().find(|(u, _, _)| same_group(&value(&nodes[*u].el), account)).and_then(|r| r.2) };
                type_pick(hwnd, &ua, &root, &profile_box, profile, true).map_err(|e| format!("{account} profile {profile}: {e} ({added} rows added)"))?;
            }
            added += 1;
            log::info!("launcher: {group} + {account} / {} / {profile}", if character.is_empty() { "login screen" } else { character });
        }
        close_manage(hwnd, &ua, &root);
        Ok(format!("Added {added} row(s) to \"{group}\" in the launcher.{}", if create { " (made the group first)" } else { "" }))
    }

    type Row = (String, String, String);

    /// A launch group on the Manage screen: its ⌄ button and where the next group's starts.
    fn group_range(nodes: &[Node], group: &str) -> Option<(usize, usize)> {
        let is_group = |n: &Node| n.kind == UIA_ButtonControlTypeId.0 && pattern::<IUIAutomationExpandCollapsePattern>(&n.el, UIA_ExpandCollapsePatternId).is_some();
        let start = nodes.iter().position(|n| is_group(n) && same_group(&n.name, group))?;
        let end = nodes[start + 1..].iter().position(|n| is_group(n) && !n.name.trim().is_empty()).map_or(nodes.len(), |i| start + 1 + i);
        Some((start, end))
    }

    /// The group's boxes with this label ("User account", "Character", "Client profile"), in order
    /// (the empty add row's last).
    fn boxes_in(nodes: &[Node], group: &str, label: &str) -> Vec<usize> {
        let Some((start, end)) = group_range(nodes, group) else { return Vec::new() };
        (start + 1..end).filter(|&i| nodes[i].kind == UIA_EditControlTypeId.0 && nodes[i].name.trim().eq_ignore_ascii_case(label)).collect()
    }

    fn rows_now(nodes: &[Node], group: &str) -> Vec<Row> {
        let Some((start, end)) = group_range(nodes, group) else { return Vec::new() };
        super::group_rows(&nodes[start + 1..end].iter().filter(|n| n.kind == UIA_EditControlTypeId.0).map(|n| (n.name.trim().to_string(), value(&n.el))).collect::<Vec<_>>())
    }

    /// The group's rows in order: (its User account box, its character, its Client profile box).
    /// dev.356: by the boxes' order, not by counting each kind (an empty Character box isn't one
    /// of the launcher's text boxes, so counting put rows out of step).
    fn row_nodes(nodes: &[Node], group: &str) -> Vec<(usize, String, Option<usize>)> {
        let Some((start, end)) = group_range(nodes, group) else { return Vec::new() };
        let mut rows: Vec<(usize, String, Option<usize>)> = Vec::new();
        for i in start + 1..end {
            if nodes[i].kind != UIA_EditControlTypeId.0 {
                continue;
            }
            match nodes[i].name.trim().to_lowercase().as_str() {
                "user account" => rows.push((i, String::new(), None)),
                "character" => {
                    if let Some(r) = rows.last_mut() {
                        r.1 = value(&nodes[i].el);
                    }
                }
                "client profile" => {
                    if let Some(r) = rows.last_mut() {
                        r.2 = Some(i);
                    }
                }
                _ => {}
            }
        }
        rows
    }

    /// dev.356: pick a row's character. The Character box is a list, not a text box (Tsa's
    /// screenshots): it gets the keyboard, Down opens the list on its first name, so Down × k +
    /// Enter picks the k-th; after each try the row is read again and only the exact name counts.
    /// An account has three characters at most.
    fn pick_character(hwnd: isize, ua: &IUIAutomation, root: &IUIAutomationElement, group: &str, account: &str, character: &str) -> Result<(), String> {
        let line = |nodes: &[Node]| -> Option<(i32, i32, i32)> {
            let rows = row_nodes(nodes, group);
            let (u, _, p) = rows.iter().rev().find(|(u, _, _)| same_group(&value(&nodes[*u].el), account))?.clone();
            let ur = rect_of(&nodes[u].el)?;
            let mid = (ur.1 + ur.3) / 2;
            let right = p.and_then(|p| rect_of(&nodes[p].el)).map_or(ur.2 + (ur.2 - ur.0) * 2, |p| p.0);
            Some((mid, ur.2, right))
        };
        let cell = |nodes: &[Node], (mid, left, right): (i32, i32, i32)| -> Vec<usize> {
            (0..nodes.len())
                .filter(|&i| rect_of(&nodes[i].el).is_some_and(|r| ((r.1 + r.3) / 2 - mid).abs() < 20 && (r.0 + r.2) / 2 > left && (r.0 + r.2) / 2 < right))
                .collect()
        };
        let shown = |nodes: &[Node]| -> bool {
            line(nodes).is_some_and(|l| cell(nodes, l).iter().any(|&i| nodes[i].name.trim().eq_ignore_ascii_case(character.trim()) || value(&nodes[i].el).trim().eq_ignore_ascii_case(character.trim())))
        };
        if shown(&scan(ua, root)) {
            return Ok(());
        }
        for k in 1..=4 {
            if !keys::front(hwnd) {
                return Err("The launcher lost the front: stopped.".into());
            }
            let nodes = scan(ua, root);
            let l = line(&nodes).ok_or(format!("Lost {account}'s row."))?;
            let parts = cell(&nodes, l);
            let target = parts
                .iter()
                .copied()
                .find(|&i| nodes[i].kind == UIA_EditControlTypeId.0)
                .or_else(|| parts.iter().copied().find(|&i| nodes[i].kind == UIA_ComboBoxControlTypeId.0))
                .or_else(|| parts.iter().copied().max_by_key(|&i| rect_of(&nodes[i].el).map_or(0, |r| r.2 - r.0)))
                .ok_or(format!("No Character box on {account}'s row."))?;
            // SAFETY: as above.
            unsafe {
                let _ = nodes[target].el.SetFocus();
            }
            std::thread::sleep(Duration::from_millis(700));
            // SAFETY: as above.
            let focused = unsafe { ua.GetFocusedElement() }.ok().is_some_and(|f| parts.iter().any(|&i| unsafe { ua.CompareElements(&f, &nodes[i].el) }.is_ok_and(|b| b.as_bool())));
            if !focused {
                return Err(format!("Couldn't put the cursor in {account}'s Character box: stopped before pressing anything."));
            }
            for _ in 0..k {
                if !keys::down(hwnd) {
                    return Err("The launcher lost the front: stopped.".into());
                }
                std::thread::sleep(Duration::from_millis(450));
            }
            if !keys::enter(hwnd) {
                return Err("The launcher lost the front: stopped.".into());
            }
            std::thread::sleep(Duration::from_millis(1800));
            if shown(&scan(ua, root)) {
                log::info!("launcher: {group}: {account} / {character} (list item {k})");
                return Ok(());
            }
        }
        Err(format!("Couldn't pick {character} on {account}'s row: stopped."))
    }

    /// Open a group (its ⌄) and wait until its rows are there and stop changing (up to 6 s).
    fn open_group(ua: &IUIAutomation, root: &IUIAutomationElement, group: &str) -> Result<(), String> {
        let nodes = scan(ua, root);
        let (start, _) = group_range(&nodes, group).ok_or(format!("The launcher has no group \"{group}\"."))?;
        if let Some(ec) = pattern::<IUIAutomationExpandCollapsePattern>(&nodes[start].el, UIA_ExpandCollapsePatternId) {
            // SAFETY: as above.
            if unsafe { ec.CurrentExpandCollapseState() }.is_ok_and(|s| s.0 == 0) {
                let _ = unsafe { ec.Expand() };
            }
        }
        let mut last = usize::MAX;
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(500));
            let n = boxes_in(&scan(ua, root), group, "User account").len();
            if n > 0 && n == last {
                break;
            }
            last = n;
        }
        Ok(())
    }

    /// 7 Dec (Tsa: "it could just check the entire in-game launch groups at once"): read every
    /// named group in one visit to the Manage screen. A group that reads empty is read again
    /// once at the end, after the screen is opened anew (the page fills in slowly).
    pub fn read_groups(groups: &[String]) -> Result<Vec<(String, Option<Vec<Row>>)>, String> {
        let (hwnd, ua, root) = connect()?;
        if !open_manage(&ua, &root) {
            return Err("couldn't open the launcher's Manage launch groups screen".into());
        }
        let mut out: Vec<(String, Option<Vec<Row>>)> = Vec::new();
        for group in groups {
            if group_range(&scan(&ua, &root), group).is_none() {
                out.push((group.clone(), None));
                continue;
            }
            open_group(&ua, &root, group)?;
            out.push((group.clone(), Some(settled_rows(&ua, &root, group))));
        }
        if out.iter().any(|(_, rows)| rows.as_ref().is_some_and(Vec::is_empty)) {
            close_manage(hwnd, &ua, &root);
            std::thread::sleep(Duration::from_secs(2));
            if open_manage(&ua, &root) {
                for (group, rows) in out.iter_mut().filter(|(_, rows)| rows.as_ref().is_some_and(Vec::is_empty)) {
                    if group_range(&scan(&ua, &root), group).is_some() {
                        open_group(&ua, &root, group)?;
                        *rows = Some(settled_rows(&ua, &root, group));
                    }
                }
            }
        }
        close_manage(hwnd, &ua, &root);
        log::info!("launcher: read {} group(s) in one visit", out.len());
        Ok(out)
    }

    pub fn read_group(group: &str) -> Result<Option<Vec<Row>>, String> {
        let (hwnd, ua, root) = connect()?;
        if !open_manage(&ua, &root) {
            return Err("couldn't open the launcher's Manage launch groups screen".into());
        }
        if group_range(&scan(&ua, &root), group).is_none() {
            close_manage(hwnd, &ua, &root);
            return Ok(None);
        }
        open_group(&ua, &root, group)?;
        let mut rows = settled_rows(&ua, &root, group);
        // 1 Dec: an existing group read empty (right after an Update): close the screen, open it
        // again and read once more, as pressing Check launcher by hand does.
        if rows.is_empty() {
            close_manage(hwnd, &ua, &root);
            std::thread::sleep(Duration::from_secs(2));
            if open_manage(&ua, &root) && group_range(&scan(&ua, &root), group).is_some() {
                open_group(&ua, &root, group)?;
                rows = settled_rows(&ua, &root, group);
            }
        }
        close_manage(hwnd, &ua, &root);
        log::info!("launcher: read \"{group}\" live: {} row(s)", rows.len());
        Ok(Some(rows))
    }

    /// dev.359 (PI 3 read "0 rows" right after an Update): the laggy page fills a group's rows
    /// in after opening it. Read until two reads a second apart agree, and give an empty group
    /// up to 6 s to show rows.
    fn settled_rows(ua: &IUIAutomation, root: &IUIAutomationElement, group: &str) -> Vec<Row> {
        let mut last = rows_now(&scan(ua, root), group);
        for i in 0..12 {
            std::thread::sleep(Duration::from_millis(700));
            let now = rows_now(&scan(ua, root), group);
            if now == last && (!now.is_empty() || i >= 8) {
                return now;
            }
            last = now;
        }
        last
    }

    /// dev.357: the element with the keyboard right now.
    fn focused(ua: &IUIAutomation) -> Option<IUIAutomationElement> {
        // SAFETY: plain query.
        unsafe { ua.GetFocusedElement() }.ok()
    }

    fn is_focused(ua: &IUIAutomation, el: &IUIAutomationElement) -> bool {
        // SAFETY: plain compare.
        focused(ua).is_some_and(|f| unsafe { ua.CompareElements(&f, el) }.is_ok_and(|b| b.as_bool()))
    }

    /// 7 Dec (All Omega's 6th row: "couldn't put the keyboard in the Client profile box"): a box
    /// below the visible part of the screen is scrolled into view first.
    fn focus_seen(ua: &IUIAutomation, el: &IUIAutomationElement) -> bool {
        if focus_on(ua, el) {
            return true;
        }
        for _ in 0..3 {
            if let Some(p) = pattern::<IUIAutomationScrollItemPattern>(el, UIA_ScrollItemPatternId) {
                // SAFETY: a plain call on a launcher element.
                let _ = unsafe { p.ScrollIntoView() };
            }
            std::thread::sleep(Duration::from_millis(600));
            if focus_on(ua, el) {
                return true;
            }
        }
        false
    }

    /// Put the keyboard in one box (the only step that isn't a key) and check it's there.
    fn focus_on(ua: &IUIAutomation, el: &IUIAutomationElement) -> bool {
        for _ in 0..3 {
            // SAFETY: plain call on a launcher element.
            unsafe {
                let _ = el.SetFocus();
            }
            std::thread::sleep(Duration::from_millis(600));
            if is_focused(ua, el) {
                return true;
            }
        }
        false
    }

    /// Wait (laggy page) until `ok` holds on a fresh read, up to `secs`.
    fn wait_for(ua: &IUIAutomation, root: &IUIAutomationElement, secs: u64, ok: impl Fn(&[Node]) -> bool) -> bool {
        for _ in 0..secs * 2 {
            // 7 Dec (Tsa: "pressing Esc didn't immediately make the app stop"): no waiting on.
            if lockout::stopped() {
                return false;
            }
            if ok(&scan(ua, root)) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        false
    }

    fn key_ok(done: bool) -> Result<(), String> {
        if done {
            Ok(())
        } else if lockout::stopped() {
            Err("Stopped: you pressed Esc.".into())
        } else {
            Err("The launcher lost the front: stopped.".into())
        }
    }

    /// 7 Dec (Tsa: "a way to lock out the mouse and keyboard inputs while doing it"): while the
    /// app types into the launcher, your own keys and mouse are held back (only the app's typed
    /// keys get through); Esc stops it and gives them back. Ends by itself after `max`.
    mod lockout {
        use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
        use std::time::{Duration, SystemTime, UNIX_EPOCH};
        use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CallNextHookEx, GetMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL,
            WH_MOUSE_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN,
        };

        static STOP: AtomicBool = AtomicBool::new(false);
        static ON: AtomicBool = AtomicBool::new(false);
        static UNTIL_MS: AtomicU64 = AtomicU64::new(0);
        static THREAD: AtomicU32 = AtomicU32::new(0);

        fn now_ms() -> u64 {
            SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
        }

        fn holding() -> bool {
            ON.load(Ordering::Relaxed) && now_ms() < UNTIL_MS.load(Ordering::Relaxed)
        }

        /// Esc was pressed since the hold began.
        pub fn stopped() -> bool {
            STOP.load(Ordering::Relaxed)
        }

        unsafe extern "system" fn keyboard(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
            if code >= 0 && holding() {
                // SAFETY: for WH_KEYBOARD_LL, lParam points at a KBDLLHOOKSTRUCT.
                let k = unsafe { &*(l as *const KBDLLHOOKSTRUCT) };
                if k.flags & LLKHF_INJECTED == 0 {
                    if k.vkCode == u32::from(VK_ESCAPE) && (w as u32 == WM_KEYDOWN || w as u32 == WM_SYSKEYDOWN) {
                        STOP.store(true, Ordering::Relaxed);
                        ON.store(false, Ordering::Relaxed);
                    }
                    return 1;
                }
            }
            // SAFETY: passing the event on, as every hook must.
            unsafe { CallNextHookEx(std::ptr::null_mut(), code, w, l) }
        }

        unsafe extern "system" fn mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
            if code >= 0 && holding() {
                // SAFETY: for WH_MOUSE_LL, lParam points at an MSLLHOOKSTRUCT.
                let m = unsafe { &*(l as *const MSLLHOOKSTRUCT) };
                if m.flags & LLMHF_INJECTED == 0 {
                    return 1;
                }
            }
            // SAFETY: as above.
            unsafe { CallNextHookEx(std::ptr::null_mut(), code, w, l) }
        }

        /// Hands off until this is dropped (or `max` passes, or Esc).
        pub struct Hold;

        pub fn hold(max: Duration) -> Hold {
            STOP.store(false, Ordering::Relaxed);
            UNTIL_MS.store(now_ms() + max.as_millis() as u64, Ordering::Relaxed);
            ON.store(true, Ordering::Relaxed);
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                // SAFETY: low-level hooks on this thread, which pumps messages until WM_QUIT and
                // then takes them off again.
                unsafe {
                    let _ = tx.send(GetCurrentThreadId());
                    let k = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), std::ptr::null_mut(), 0);
                    let m = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), std::ptr::null_mut(), 0);
                    let mut msg: MSG = std::mem::zeroed();
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {}
                    if !k.is_null() {
                        UnhookWindowsHookEx(k);
                    }
                    if !m.is_null() {
                        UnhookWindowsHookEx(m);
                    }
                }
            });
            if let Ok(id) = rx.recv_timeout(Duration::from_secs(2)) {
                THREAD.store(id, Ordering::Relaxed);
            }
            log::info!("launcher: your keyboard and mouse are held back (Esc gives them back)");
            Hold
        }

        impl Drop for Hold {
            fn drop(&mut self) {
                ON.store(false, Ordering::Relaxed);
                let id = THREAD.swap(0, Ordering::Relaxed);
                if id != 0 {
                    // SAFETY: tells the hook thread to stop pumping and unhook.
                    unsafe { PostThreadMessageW(id, WM_QUIT, 0, 0) };
                }
            }
        }
    }

    /// 7 Dec: a group's pencil (rename) and trash (delete) buttons: the small buttons on its
    /// header's line, right of the middle (trash the right-most).
    fn header_buttons(nodes: &[Node], group: &str) -> Option<(usize, usize)> {
        let (start, _) = group_range(nodes, group)?;
        let h = rect_of(&nodes[start].el)?;
        let mid = (h.1 + h.3) / 2;
        let mut buttons: Vec<(usize, (i32, i32, i32, i32))> = nodes
            .iter()
            .enumerate()
            .filter(|(i, n)| *i != start && n.kind == UIA_ButtonControlTypeId.0)
            .filter_map(|(i, n)| rect_of(&n.el).map(|r| (i, r)))
            .filter(|(_, r)| (((r.1 + r.3) / 2) - mid).abs() < 12 && r.2 - r.0 < 60 && r.0 > h.0 + (h.2 - h.0) / 2)
            .collect();
        buttons.sort_by_key(|(_, r)| r.0);
        let n = buttons.len();
        (n >= 2).then(|| (buttons[n - 2].0, buttons[n - 1].0))
    }

    /// 7 Dec (found with Tsa): the launcher's question after the trash button, "Remove launch
    /// group: Please confirm that you want to remove the launch group 'Roll Fleet'." with CONFIRM
    /// and CANCEL. Its CONFIRM button, only when the question names this group.
    fn confirm_remove(nodes: &[Node], group: &str) -> Option<usize> {
        let titled = nodes.iter().any(|n| n.name.trim().eq_ignore_ascii_case("Remove launch group"));
        let wanted = group.trim().to_lowercase();
        let names_it = nodes.iter().any(|n| {
            let t = n.name.to_lowercase();
            t.contains("remove the launch group") && (t.contains(&format!("'{wanted}'")) || t.contains(&format!("‘{wanted}’")) || t.contains(&format!("\"{wanted}\"")))
        });
        if !titled || !names_it {
            return None;
        }
        nodes.iter().position(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim() == "CONFIRM")
    }

    /// Delete one group on the open Manage screen: its trash button, the launcher's question
    /// (checked), CONFIRM, and wait until it's gone.
    fn remove_group(hwnd: isize, ua: &IUIAutomation, root: &IUIAutomationElement, group: &str) -> Result<(), String> {
        let nodes = scan(ua, root);
        let (pencil, trash) = header_buttons(&nodes, group).ok_or(format!("couldn't find \"{group}\"'s delete button"))?;
        if !press(&nodes[trash].el) {
            // 7 Dec (Tsa: "tab over to the trash can, hit enter, hit enter"): the keyboard on its
            // pencil, Tab, Enter.
            if !focus_on(ua, &nodes[pencil].el) {
                return Err(format!("couldn't press \"{group}\"'s delete button"));
            }
            key_ok(keys::tab(hwnd, false))?;
            std::thread::sleep(Duration::from_millis(400));
            key_ok(keys::enter(hwnd))?;
        }
        if !wait_for(ua, root, 6, |n| confirm_remove(n, group).is_some()) {
            let _ = keys::escape(hwnd);
            return Err(format!("the launcher didn't ask to remove \"{group}\": nothing confirmed"));
        }
        let nodes = scan(ua, root);
        let confirm = confirm_remove(&nodes, group).ok_or("the question went away")?;
        if !press(&nodes[confirm].el) {
            // CONFIRM has the keyboard when the question opens.
            key_ok(keys::front(hwnd) && keys::enter(hwnd))?;
        }
        if !wait_for(ua, root, 10, |n| group_range(n, group).is_none()) {
            return Err(format!("confirmed, but \"{group}\" is still listed"));
        }
        log::info!("launcher: deleted launch group \"{group}\"");
        std::thread::sleep(Duration::from_millis(800));
        Ok(())
    }

    /// 7 Dec (Tsa: "tab to the pencil, enter, type the change, hit enter"): rename a group on
    /// the open Manage screen and wait until the new name is listed.
    fn rename_in_place(hwnd: isize, ua: &IUIAutomation, root: &IUIAutomationElement, from: &str, to: &str) -> Result<(), String> {
        let nodes = scan(ua, root);
        let (pencil, _) = header_buttons(&nodes, from).ok_or(format!("couldn't find \"{from}\"'s rename button"))?;
        if !focus_on(ua, &nodes[pencil].el) {
            // 7 Dec: the pencil wouldn't take the keyboard: the group's header, then Tab.
            let (header, _) = group_range(&nodes, from).ok_or("lost the group")?;
            if !focus_on(ua, &nodes[header].el) {
                return Err("couldn't put the keyboard on its rename button: nothing typed".into());
            }
            key_ok(keys::tab(hwnd, false))?;
            std::thread::sleep(Duration::from_millis(400));
            let on_pencil = focused(ua).and_then(|f| rect_of(&f)).zip(rect_of(&nodes[pencil].el)).is_some_and(|(f, p)| f == p);
            if !on_pencil {
                let _ = keys::escape(hwnd);
                return Err("Tab didn't land on its rename button: nothing typed".into());
            }
        }
        key_ok(keys::enter(hwnd))?;
        std::thread::sleep(Duration::from_millis(600));
        // The name is a text box now, with the keyboard in it.
        let in_box = focused(ua).is_some_and(|f| value(&f).trim().eq_ignore_ascii_case(from.trim()));
        if !in_box {
            let _ = keys::escape(hwnd);
            return Err("the name didn't turn into a text box: nothing typed".into());
        }
        key_ok(keys::select_all_and_type(hwnd, to))?;
        std::thread::sleep(Duration::from_millis(400));
        key_ok(keys::enter(hwnd))?;
        if !wait_for(ua, root, 8, |n| group_range(n, to).is_some() && group_range(n, from).is_none()) {
            return Err(format!("typed \"{to}\" but the launcher doesn't list it"));
        }
        log::info!("launcher: renamed launch group \"{from}\" to \"{to}\"");
        Ok(())
    }

    pub fn rename_group(from: &str, to: &str) -> Result<String, String> {
        let (hwnd, ua, root) = connect()?;
        if !open_manage(&ua, &root) {
            return Err("Couldn't open the launcher's Manage launch groups screen.".into());
        }
        let nodes = scan(&ua, &root);
        if group_range(&nodes, from).is_none() {
            close_manage(hwnd, &ua, &root);
            return Ok(format!("The launcher has no group \"{from}\" to rename."));
        }
        if group_range(&nodes, to).is_some() {
            close_manage(hwnd, &ua, &root);
            return Err(format!("The launcher already has a group \"{to}\": nothing renamed."));
        }
        if !keys::front(hwnd) {
            return Err("The launcher didn't come to the front, so nothing was typed.".into());
        }
        let hold = lockout::hold(Duration::from_secs(60));
        let done = rename_in_place(hwnd, &ua, &root, from, to);
        drop(hold);
        close_manage(hwnd, &ua, &root);
        done.map(|()| format!("Renamed \"{from}\" to \"{to}\" in the launcher."))
    }

    pub fn delete_group(group: &str) -> Result<String, String> {
        let (hwnd, ua, root) = connect()?;
        if !open_manage(&ua, &root) {
            return Err("Couldn't open the launcher's Manage launch groups screen.".into());
        }
        if group_range(&scan(&ua, &root), group).is_none() {
            close_manage(hwnd, &ua, &root);
            return Ok(format!("The launcher has no group \"{group}\"."));
        }
        if !keys::front(hwnd) {
            return Err("The launcher didn't come to the front, so nothing was pressed.".into());
        }
        let hold = lockout::hold(Duration::from_secs(120));
        let done = remove_group(hwnd, &ua, &root, group);
        drop(hold);
        close_manage(hwnd, &ua, &root);
        done.map(|()| format!("Deleted \"{group}\" in the launcher."))
    }

    /// Row `r`'s cells as the launcher shows them now: (account, character, profile).
    fn row_text(nodes: &[Node], group: &str, r: usize) -> Option<Row> {
        let rows = row_nodes(nodes, group);
        let (u, c, p) = rows.get(r)?;
        Some((value(&nodes[*u].el), c.clone(), p.map(|p| value(&nodes[p].el)).unwrap_or_default()))
    }

    /// Type into the focused box slowly, take the list's first match (Down, Enter), and check.
    fn kb_choose(hwnd: isize, text: &str) -> Result<(), String> {
        key_ok(keys::type_slow(hwnd, text, 70))?;
        std::thread::sleep(Duration::from_millis(1500));
        key_ok(keys::down(hwnd))?;
        std::thread::sleep(Duration::from_millis(600));
        key_ok(keys::enter(hwnd))
    }

    /// Take row `r` off: keyboard in its User account box, Esc, Tab to the box's ✕ (checked:
    /// a button inside the box), Enter, then wait for the row to go.
    fn kb_remove_row(hwnd: isize, ua: &IUIAutomation, root: &IUIAutomationElement, group: &str, r: usize, row: &Row) -> Result<(), String> {
        let nodes = scan(ua, root);
        let rows = row_nodes(&nodes, group);
        let (u, _, _) = rows.get(r).ok_or("the row isn't there")?;
        if !same_group(&value(&nodes[*u].el), &row.0) {
            return Err(format!("row {} shows {} now", r + 1, value(&nodes[*u].el)));
        }
        let count = rows.len();
        if !focus_on(ua, &nodes[*u].el) {
            return Err("couldn't put the keyboard in its User account box: nothing pressed".into());
        }
        key_ok(keys::escape(hwnd))?;
        std::thread::sleep(Duration::from_millis(500));
        // 7 Dec (All Omega's bottom row: "Tab didn't land on the box's ✕"): the page scrolls a
        // row into view when it gets the keyboard, so where the box is is read after that.
        let boxr = rect_of(&nodes[*u].el).ok_or("the row has no place on screen")?;
        key_ok(keys::tab(hwnd, false))?;
        std::thread::sleep(Duration::from_millis(700));
        let on_x = focused(ua).filter(|f| unsafe { f.CurrentControlType() }.is_ok_and(|t| t == UIA_ButtonControlTypeId)).and_then(|f| rect_of(&f)).is_some_and(|b| b.0 >= boxr.0 && b.2 <= boxr.2 + 4 && ((b.1 + b.3) / 2 - (boxr.1 + boxr.3) / 2).abs() < 20);
        if !on_x {
            let _ = keys::escape(hwnd);
            return Err("Tab didn't land on the box's ✕: nothing pressed".into());
        }
        key_ok(keys::enter(hwnd))?;
        let gone = wait_for(ua, root, 10, |n| row_nodes(n, group).len() < count);
        let _ = keys::escape(hwnd);
        std::thread::sleep(Duration::from_millis(500));
        if gone { Ok(()) } else { Err("pressed its ✕ but the row stayed".into()) }
    }

    /// Row `r`'s client profile. 7 Dec (Tsa): the box gets the keyboard (its list opens), the
    /// profile is typed so the list shrinks to the ones holding it ("8": 18, 28, 8), the open list
    /// is read (the app can read every option, in order) and Down is pressed up to the profile's
    /// place in it, then Enter, Tab away (that commits it) and the box is read. If the list can't
    /// be read, the count comes from the profile folders (`launcher_order`), and a miss says how
    /// far off it was. Only the exact name counts; three tries at most.
    #[allow(clippy::too_many_arguments)]
    fn kb_profile(hwnd: isize, ua: &IUIAutomation, root: &IUIAutomationElement, group: &str, r: usize, profile: &str, profiles: &[String]) -> Result<(), String> {
        let place = |list: &[String], name: &str| list.iter().position(|p| p.trim().eq_ignore_ascii_case(name.trim()));
        let folder_place = place(profiles, profile);
        let shows = |nodes: &[Node]| row_text(nodes, group, r).map(|t| t.2).unwrap_or_default();
        let exact = |s: &str| s.trim().eq_ignore_ascii_case(profile.trim());
        let open_list = |nodes: &[Node]| -> Vec<String> {
            nodes
                .iter()
                .filter(|n| n.kind == UIA_ListItemControlTypeId.0 && !n.name.trim().is_empty() && !n.name.to_lowercase().contains("start typing"))
                .map(|n| n.name.trim().to_string())
                .collect()
        };
        let mut last_moves: Option<(i64, i64)> = None;
        for attempt in 0..3 {
            if lockout::stopped() {
                return Err("Stopped: you pressed Esc.".into());
            }
            if attempt > 0 {
                // Back from the profile's ✕ into its box (its list opens), as by hand.
                key_ok(keys::tab(hwnd, true))?;
                std::thread::sleep(Duration::from_millis(500));
            }
            let nodes = scan(ua, root);
            let p = row_nodes(&nodes, group).get(r).and_then(|x| x.2).ok_or("no Client profile box on the row")?;
            if !is_focused(ua, &nodes[p].el) && !focus_seen(ua, &nodes[p].el) {
                return Err("couldn't put the keyboard in the Client profile box: nothing picked".into());
            }
            std::thread::sleep(Duration::from_millis(700));
            if attempt == 0 {
                key_ok(keys::type_slow(hwnd, profile, 70))?;
            }
            std::thread::sleep(Duration::from_millis(900));
            let list = open_list(&scan(ua, root));
            let moves = match place(&list, profile) {
                Some(i) => i as i64 + 1,
                None => match (last_moves, folder_place) {
                    // The list couldn't be read: correct the last count by how far off it was.
                    (Some((moved, off)), _) => moved + off,
                    (None, Some(i)) => i as i64 + 1,
                    (None, None) => return Err(format!("there's no client profile \"{profile}\" in the launcher's list: stopped")),
                },
            };
            log::info!("launcher: {group} row {}: the list shows {} option(s), {moves} Down(s) to \"{profile}\"", r + 1, list.len());
            for _ in 0..moves.unsigned_abs() {
                key_ok(if moves > 0 { keys::down(hwnd) } else { keys::up(hwnd) })?;
                std::thread::sleep(Duration::from_millis(220));
            }
            std::thread::sleep(Duration::from_millis(400));
            key_ok(keys::enter(hwnd))?;
            std::thread::sleep(Duration::from_millis(700));
            // Tab away: the pick is only kept once the box lets go of the keyboard.
            key_ok(keys::tab(hwnd, false))?;
            std::thread::sleep(Duration::from_millis(900));
            let now = shows(&scan(ua, root));
            if exact(&now) {
                return Ok(());
            }
            log::info!("launcher: {group} row {}: the box shows \"{now}\", not \"{profile}\"; trying again", r + 1);
            let off = match (place(profiles, profile), place(profiles, &now)) {
                (Some(w), Some(g)) => w as i64 - g as i64,
                _ => 0,
            };
            last_moves = Some((moves, off));
        }
        let now = shows(&scan(ua, root));
        Err(format!("the box shows \"{now}\" instead of \"{profile}\": stopped"))
    }

    /// Add row `r` at the bottom, the way Tsa does it by hand (dev.357, tried on PI 1):
    /// account box: type, Down, Enter → the launcher adds the row and a new empty one, leaving
    /// the typed name in the empty one (Ctrl+A, Backspace, Esc) → Shift+Tab ×3 to the new row's
    /// Character (its list opens): type, Down, Enter → Tab ×2 to its Client profile: type,
    /// Down, Enter. Each step is read back; anything unexpected stops it.
    fn kb_add_row(hwnd: isize, ua: &IUIAutomation, root: &IUIAutomationElement, group: &str, r: usize, w: &Row, profiles: &[String]) -> Result<(), String> {
        let (account, character, profile) = w;
        // The previous row's new empty row can take a moment to appear (laggy page).
        wait_for(ua, root, 8, |n| row_nodes(n, group).len() == r + 1);
        let nodes = scan(ua, root);
        let rows = row_nodes(&nodes, group);
        if rows.len() != r + 1 {
            return Err(format!("expected {} filled rows above the empty one, found {}", r, rows.len().saturating_sub(1)));
        }
        let empty = rows[r].0;
        if !value(&nodes[empty].el).trim().is_empty() {
            let _ = focus_on(ua, &nodes[empty].el) && keys::clear(hwnd);
        }
        if !is_focused(ua, &nodes[empty].el) && !focus_on(ua, &nodes[empty].el) {
            return Err("couldn't put the keyboard in the empty User account box: nothing typed".into());
        }
        kb_choose(hwnd, account)?;
        if !wait_for(ua, root, 10, |n| row_nodes(n, group).len() == r + 2 && row_text(n, group, r).is_some_and(|t| same_group(&t.0, account))) {
            let shows = row_text(&scan(ua, root), group, r).map(|t| t.0).unwrap_or_default();
            return Err(format!("the launcher didn't add the row (account box shows \"{shows}\")"));
        }
        // The typed name is left in the new empty row: clear it so it isn't added by mistake.
        std::thread::sleep(Duration::from_millis(500));
        let nodes = scan(ua, root);
        let next = row_nodes(&nodes, group).get(r + 1).map(|x| x.0).ok_or("no new empty row")?;
        if !is_focused(ua, &nodes[next].el) && !focus_on(ua, &nodes[next].el) {
            return Err("lost the keyboard after adding the row".into());
        }
        key_ok(keys::clear(hwnd))?;
        std::thread::sleep(Duration::from_millis(400));
        key_ok(keys::escape(hwnd))?;
        std::thread::sleep(Duration::from_millis(600));
        if !character.is_empty() {
            for _ in 0..3 {
                key_ok(keys::tab(hwnd, true))?;
                std::thread::sleep(Duration::from_millis(600));
            }
            // Checked: the keyboard is on this row's line, between its account and profile boxes.
            let nodes = scan(ua, root);
            let rows = row_nodes(&nodes, group);
            let ur = rect_of(&nodes[rows[r].0].el).ok_or("the row has no place on screen")?;
            let pl = rows[r].2.and_then(|p| rect_of(&nodes[p].el)).map_or(i32::MAX, |p| p.0);
            let on_char = focused(ua).and_then(|f| rect_of(&f)).is_some_and(|f| ((f.1 + f.3) / 2 - (ur.1 + ur.3) / 2).abs() < 20 && f.0 >= ur.2 && f.2 <= pl);
            if !on_char {
                let _ = keys::escape(hwnd);
                return Err("Shift+Tab didn't land on the row's Character box: nothing typed".into());
            }
            kb_choose(hwnd, character)?;
            if !wait_for(ua, root, 8, |n| row_text(n, group, r).is_some_and(|t| t.1.trim().eq_ignore_ascii_case(character.trim()))) {
                let _ = keys::escape(hwnd);
                let shows = row_text(&scan(ua, root), group, r).map(|t| t.1).unwrap_or_default();
                return Err(format!("Character shows \"{shows}\" instead of \"{character}\""));
            }
            std::thread::sleep(Duration::from_millis(500));
            // Tab ×2: past the character's ✕ to the profile box (picking a character resets it).
            for _ in 0..2 {
                key_ok(keys::tab(hwnd, false))?;
                std::thread::sleep(Duration::from_millis(600));
            }
        }
        if !profile.is_empty() {
            kb_profile(hwnd, ua, root, group, r, profile, profiles)?;
        }
        let _ = keys::escape(hwnd);
        std::thread::sleep(Duration::from_millis(800));
        Ok(())
    }

    pub fn esc_pressed() -> bool {
        lockout::stopped()
    }

    pub fn sync_group(group: &str, wanted: &[Row], rebuild: bool, ignore_order: bool, force: bool, profiles: &[String]) -> Result<(String, Vec<Row>), String> {
        let (hwnd, ua, root) = connect()?;
        if !open_manage(&ua, &root) {
            return Err("Couldn't open the launcher's Manage launch groups screen (open an account's row in the launcher first).".into());
        }
        if !keys::front(hwnd) {
            return Err("The launcher didn't come to the front, so nothing was typed.".into());
        }
        // Hands off while it types (Esc stops); a big group takes a while.
        let _hold = lockout::hold(Duration::from_secs(60 + 30 * wanted.len() as u64));
        let same = |a: &Row, b: &Row| same_group(&a.0, &b.0) && a.1.trim().eq_ignore_ascii_case(b.1.trim());
        let mut done: Vec<String> = Vec::new();
        let stop = |e: String, done: &[String]| -> String { if done.is_empty() { e } else { format!("{e}\nDone before that: {}", done.join("; ")) } };
        // 7 Dec (Tsa): rebuild: a group that's there and differs is deleted and made again.
        if rebuild && group_range(&scan(&ua, &root), group).is_some() {
            open_group(&ua, &root, group)?;
            let mut have = settled_rows(&ua, &root, group);
            if have.is_empty() {
                close_manage(hwnd, &ua, &root);
                std::thread::sleep(Duration::from_secs(2));
                if !open_manage(&ua, &root) || !keys::front(hwnd) {
                    return Err("Couldn't open the launcher's Manage launch groups screen again: nothing changed.".into());
                }
                open_group(&ua, &root, group)?;
                have = settled_rows(&ua, &root, group);
            }
            let matches = |h: &[Row]| {
                let in_order = h.len() == wanted.len() && h.iter().zip(wanted).all(|(h, w)| same(w, h) && (w.2.is_empty() || h.2.trim().eq_ignore_ascii_case(w.2.trim())));
                let any_order = h.len() == wanted.len() && wanted.iter().all(|w| h.iter().any(|h| same(w, h) && (w.2.is_empty() || h.2.trim().eq_ignore_ascii_case(w.2.trim()))));
                in_order || (ignore_order && any_order)
            };
            if !force && matches(&have) {
                let after = have.clone();
                close_manage(hwnd, &ua, &root);
                return Ok((format!("\"{group}\" already matched the launcher."), after));
            }
            if let Err(e) = remove_group(hwnd, &ua, &root, group) {
                let _ = keys::escape(hwnd);
                close_manage(hwnd, &ua, &root);
                return Err(format!("deleting the old \"{group}\" to rebuild it: {e}"));
            }
            done.push("deleted the old group".into());
        }
        if group_range(&scan(&ua, &root), group).is_none() {
            let add_box = |nodes: &[Node]| nodes.iter().position(|n| n.kind == UIA_EditControlTypeId.0 && n.name.trim().eq_ignore_ascii_case("add launch group"));
            type_pick(hwnd, &ua, &root, &add_box, group, false)?;
            let nodes = scan(&ua, &root);
            let create_button = nodes.iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && n.name.trim() == "CREATE").ok_or("No CREATE button.")?;
            let _ = press(&create_button.el);
            std::thread::sleep(Duration::from_millis(1500));
            if group_range(&scan(&ua, &root), group).is_none() {
                return Err(format!("Pressed CREATE but \"{group}\" didn't appear."));
            }
            log::info!("launcher: made launch group \"{group}\"");
            done.push("made the group".into());
        }
        open_group(&ua, &root, group)?;
        let mut have = settled_rows(&ua, &root, group);
        // 7 Dec (Update all: Daisy, PI 1 and PI 2 read no rows right after the group before was
        // updated, though they have 12, 8 and 7): as reading does, close the screen, open it
        // again and read once more. Still none in a group that was there: stop, nothing typed.
        if have.is_empty() && done.is_empty() {
            close_manage(hwnd, &ua, &root);
            std::thread::sleep(Duration::from_secs(2));
            if !open_manage(&ua, &root) || !keys::front(hwnd) {
                return Err("Couldn't open the launcher's Manage launch groups screen again: nothing changed.".into());
            }
            open_group(&ua, &root, group)?;
            have = settled_rows(&ua, &root, group);
            if have.is_empty() {
                close_manage(hwnd, &ua, &root);
                return Err(format!("The launcher shows no rows in \"{group}\" yet (its page is still filling in): nothing changed. Try Update again."));
            }
        }
        let label = |r: &Row| if r.1.is_empty() { format!("{} (login screen)", r.0) } else { format!("{} / {}", r.0, r.1) };
        let fail = |e: String, done: &[String]| -> String {
            log::warn!("launcher: {group}: stopped: {e}");
            let _ = keys::escape(hwnd);
            close_manage(hwnd, &ua, &root);
            stop(e, done)
        };
        // dev.357 (Tsa: "delete everything down to tsawind2… do it all with hotkeys"): the
        // launcher starts rows top to bottom and only adds at the bottom, so keep the rows that
        // already match from the top, take every row below them off (bottom first), then add the
        // rest in order. All by keyboard, each step read back before the next.
        // 7 Dec (Tsa: "ignore launch group order"): rows the launcher has stay in its order.
        let mut wanted: Vec<Row> = wanted.to_vec();
        if ignore_order {
            wanted.sort_by_key(|w| have.iter().position(|h| same(w, h)).unwrap_or(usize::MAX));
        }
        let wanted = &wanted[..];
        let keep = have.iter().zip(wanted).take_while(|(h, w)| same(w, h)).count();
        for (r, row) in have.iter().enumerate().skip(keep).rev() {
            if let Err(e) = kb_remove_row(hwnd, &ua, &root, group, r, row) {
                return Err(fail(format!("removing {}: {e}", label(row)), &done));
            }
            log::info!("launcher: {group} - {}", label(row));
            done.push(format!("removed {}", label(row)));
        }
        for (r, w) in wanted.iter().enumerate().take(keep) {
            if !w.2.is_empty() && !have[r].2.trim().eq_ignore_ascii_case(w.2.trim()) {
                if let Err(e) = kb_profile(hwnd, &ua, &root, group, r, &w.2, profiles) {
                    return Err(fail(format!("{} profile {}: {e}", label(w), w.2), &done));
                }
                done.push(format!("{} on profile {}", label(w), w.2));
            }
        }
        for (r, w) in wanted.iter().enumerate().skip(keep) {
            if let Err(e) = kb_add_row(hwnd, &ua, &root, group, r, w, profiles) {
                return Err(fail(format!("adding {}: {e}", label(w)), &done));
            }
            log::info!("launcher: {group} + {} / {}", label(w), w.2);
            done.push(format!("added {}", label(w)));
        }
        // The whole group read back against what was wanted, row by row.
        std::thread::sleep(Duration::from_millis(1500));
        let now = rows_now(&scan(&ua, &root), group);
        let right = now.len() == wanted.len() && now.iter().zip(wanted).all(|(h, w)| same(w, h) && (w.2.is_empty() || h.2.trim().eq_ignore_ascii_case(w.2.trim())));
        if !right {
            let shown = now.iter().map(|r| format!("{} · {} · {}", r.0, if r.1.is_empty() { "login screen" } else { &r.1 }, r.2)).collect::<Vec<_>>().join("\n  ");
            return Err(fail(format!("⚠ The group doesn't read back as wanted. The launcher shows:\n  {shown}"), &done));
        }
        std::thread::sleep(Duration::from_millis(600));
        let after = rows_now(&scan(&ua, &root), group);
        close_manage(hwnd, &ua, &root);
        let said = if done.is_empty() { format!("\"{group}\" already matched the launcher.") } else { format!("\"{group}\" in the launcher: {}.", done.join("; ")) };
        Ok((said, after))
    }

    /// 30 Nov: press one of the right panel's tabs ("EVE Online", "Account Settings"…).
    fn press_tab(ua: &IUIAutomation, root: &IUIAutomationElement, tab: &str) -> bool {
        let nodes = scan(ua, root);
        let launch = panel_at(&nodes).unwrap_or(0);
        let Some(button) = nodes[launch..].iter().find(|n| n.kind == UIA_ButtonControlTypeId.0 && super::is_tab(&n.name, tab)) else { return false };
        let pressed = press(&button.el);
        std::thread::sleep(Duration::from_millis(700));
        pressed
    }

    /// 30 Nov (Tsa: "a profile dropdown"): set an account's client profile in the launcher
    /// (Account Settings → Select Client Profile → Choose Profile: typed in, Down + Enter, read
    /// back), then back to its EVE Online tab. Returns the profile it had before.
    /// The account's Select Client Profile page (its row, Account Settings, the sub-page).
    fn open_profile_page(ua: &IUIAutomation, root: &IUIAutomationElement, account: &str) -> Result<(), String> {
        open_row(ua, root, account)?;
        if !press_tab(ua, root, "Account Settings") {
            return Err("Couldn't open the launcher's Account Settings.".into());
        }
        let _ = sub_page(ua, root, "Select Client Profile");
        std::thread::sleep(Duration::from_millis(400));
        Ok(())
    }

    /// The Choose Profile box: its node index and value.
    fn profile_box(nodes: &[Node]) -> Option<(usize, String)> {
        let at = nodes.iter().position(|n| n.name.trim().eq_ignore_ascii_case("choose profile"))?;
        let i = (at..nodes.len()).find(|&i| nodes[i].kind == UIA_EditControlTypeId.0)?;
        Some((i, value(&nodes[i].el)))
    }

    /// 30 Nov (Tsa: Tsawind2 ended up on 12, not 2): read the account's profile fresh, from its
    /// page opened again (the box can show what was typed before the pick lands).
    fn read_profile_fresh(ua: &IUIAutomation, root: &IUIAutomationElement, account: &str) -> Result<String, String> {
        let _ = press_tab(ua, root, "EVE Online");
        std::thread::sleep(Duration::from_millis(500));
        open_profile_page(ua, root, account)?;
        profile_box(&scan(ua, root)).map(|(_, v)| v).ok_or("The launcher shows no Choose Profile box.".into())
    }

    /// What an account's client profile is now (read only).
    pub fn profile_now(account: &str) -> Result<String, String> {
        let (_, ua, root) = connect()?;
        let shown = read_profile_fresh(&ua, &root, account);
        let _ = press_tab(&ua, &root, "EVE Online");
        shown
    }

    /// 30 Nov (Tsa: "a profile dropdown"): set an account's client profile in the launcher.
    /// dev.346 (Tsa: "it didn't go slow enough… ended up loading profile 12"): typed in, then the
    /// list's pick tried in turn (Enter, Down + Enter, Down Down + Enter…), each one checked by
    /// opening the page again and reading the box: only the exact name counts ("12" is not
    /// "2"). Back on the EVE Online tab after. Returns the profile it had before.
    pub fn set_profile(account: &str, profile: &str) -> Result<String, String> {
        let (hwnd, ua, root) = connect()?;
        open_profile_page(&ua, &root, account)?;
        let before = profile_box(&scan(&ua, &root)).map(|(_, v)| v).ok_or("The launcher shows no Choose Profile box.")?;
        if same_group(&before, profile) {
            let _ = press_tab(&ua, &root, "EVE Online");
            return Ok(before);
        }
        let mut shown = before.clone();
        for downs in 0..=6 {
            if !keys::front(hwnd) {
                let _ = press_tab(&ua, &root, "EVE Online");
                return Err(format!("The launcher lost the front while setting {account}'s profile: stopped. It shows \"{shown}\"; check it before launching that account."));
            }
            let nodes = scan(&ua, &root);
            let Some((i, _)) = profile_box(&nodes) else { break };
            // SAFETY: as above.
            unsafe {
                let _ = nodes[i].el.SetFocus();
            }
            std::thread::sleep(Duration::from_millis(300));
            if !keys::select_all_and_type(hwnd, profile) {
                break;
            }
            std::thread::sleep(Duration::from_millis(700));
            for _ in 0..downs {
                if !keys::down(hwnd) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            if !keys::enter(hwnd) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1200));
            shown = read_profile_fresh(&ua, &root, account)?;
            if same_group(&shown, profile) {
                log::info!("launcher: {account}'s client profile {before} → {profile} (checked)");
                let _ = press_tab(&ua, &root, "EVE Online");
                return Ok(before);
            }
            log::info!("launcher: {account}'s profile shows \"{shown}\" after typing \"{profile}\" and {downs} Down; trying the next");
        }
        let _ = press_tab(&ua, &root, "EVE Online");
        Err(format!("Couldn't set {account} to profile \"{profile}\": the launcher shows \"{shown}\". Set it by hand (Account Settings → Select Client Profile) before launching that account."))
    }

    pub fn launch(group: &str) -> Result<String, String> {
        let hwnd = launcher_window().ok_or("Open the EVE launcher (signed in) first.")?;
        // SAFETY: COM set up for this worker thread; the automation object is released when dropped.
        let ua: IUIAutomation = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).map_err(|e| format!("Windows' accessibility interface isn't available: {e}"))?
        };
        // SAFETY: as above.
        let root = unsafe { ua.ElementFromHandle(HWND(hwnd as _)) }.map_err(|e| format!("couldn't reach the launcher: {e}"))?;
        // The launcher (a Chromium page) builds its accessibility tree when first asked: look a
        // few times.
        let mut nodes = Vec::new();
        for _ in 0..6 {
            nodes = scan(&ua, &root);
            if launch_button(&nodes).is_some() && group_box(&nodes).is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let Some(combo) = group_box(&nodes) else {
            log_tree(&nodes);
            return Err("Couldn't find the launcher's \"Pick a launch group\" box (its controls are in Peepshow's log for Claude).".into());
        };
        let combo_el = combo.el.clone();
        if !same_group(&value(&combo_el), group) {
            // dev.321 (Tsa: "if it typed dailylogin then press down then press enter it will
            // work"): exactly that, as typed keys into the launcher's own box. dev.317–320's
            // accessibility shortcuts (setting the text, opening the list, clicking or
            // "selecting" its row) didn't take in the launcher, and a lone Enter took "all".
            log::info!("launch group: the group box is {}:{}{}", combo.kind, combo.name, describe_patterns(&combo_el));
            let edit_el = scan(&ua, &root).into_iter().find(|n| n.kind == UIA_EditControlTypeId.0 && n.name.to_lowercase().contains("launch group")).map(|n| n.el);
            let target = edit_el.unwrap_or_else(|| combo_el.clone());
            // SAFETY: as above.
            unsafe {
                let _ = target.SetFocus();
            }
            if !keys::front(hwnd) {
                return Err("The launcher didn't come to the front, so nothing was typed. Click Launch again.".into());
            }
            // 30 Nov (Tsa saw "ailyLogin"): the launcher takes a moment to put the caret in its
            // box after coming to the front; wait, focus it again, type, and check what it says
            // (once more if a letter was lost).
            for attempt in 0..2 {
                std::thread::sleep(Duration::from_millis(if attempt == 0 { 450 } else { 300 }));
                // SAFETY: as above.
                unsafe {
                    let _ = target.SetFocus();
                }
                std::thread::sleep(Duration::from_millis(150));
                if !keys::select_all_and_type(hwnd, group) {
                    return Err("The launcher lost the front while typing: stopped.".into());
                }
                std::thread::sleep(Duration::from_millis(250));
                let typed = value(&target);
                if typed.is_empty() || same_group(&typed, group) {
                    break;
                }
                log::info!("launch group: the box says \"{typed}\", typing \"{group}\" again");
            }
            std::thread::sleep(Duration::from_millis(400));
            if !keys::down_enter(hwnd) {
                return Err("The launcher lost the front before Down + Enter: stopped.".into());
            }
            log::info!("launch group: typed \"{group}\" into the launcher's box, then Down + Enter");
            std::thread::sleep(Duration::from_millis(600));
        }
        let nodes = scan(&ua, &root);
        let shown = group_box(&nodes).map(|n| value(&n.el)).unwrap_or_default();
        if !same_group(&shown, group) {
            log_tree(&nodes);
            return Err(format!("The launcher shows \"{shown}\", not \"{group}\": not launching."));
        }
        let Some(button) = launch_button(&nodes) else {
            log_tree(&nodes);
            return Err("Couldn't find the launcher's LAUNCH button.".into());
        };
        // SAFETY: as above.
        if !unsafe { button.el.CurrentIsEnabled() }.map(|b| b.as_bool()).unwrap_or(true) {
            return Err("The launcher's LAUNCH button is greyed out (is the launcher still updating, or signed out?).".into());
        }
        if !press(&button.el) {
            log_tree(&nodes);
            return Err("Couldn't press the launcher's LAUNCH button.".into());
        }
        log::info!("launch group: started \"{group}\" in the launcher");
        Ok(format!("Launching \"{group}\"."))
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn launch(_group: &str) -> Result<String, String> {
        Err("Launch groups can only be started on Windows.".into())
    }
    pub fn play_account(_account: &str) -> Result<String, String> {
        Err("Accounts can only be started on Windows.".into())
    }
    pub fn record() -> Result<String, String> {
        Err("Only on Windows.".into())
    }
    pub fn survey() -> Result<String, String> {
        Err("Only on Windows.".into())
    }
    pub fn set_profile(_account: &str, _profile: &str) -> Result<String, String> {
        Err("Only on Windows.".into())
    }
    pub fn profile_now(_account: &str) -> Result<String, String> {
        Err("Only on Windows.".into())
    }
    pub fn add_group_rows(_group: &str, _create: bool, _rows: &[(String, String, String)]) -> Result<String, String> {
        Err("Only on Windows.".into())
    }
    pub fn learn_dropdown() -> Result<String, String> {
        Err("Only on Windows.".into())
    }
    pub fn read_group(_group: &str) -> Result<Option<Vec<(String, String, String)>>, String> {
        Err("Only on Windows.".into())
    }
    #[allow(clippy::type_complexity)]
    pub fn read_groups(_groups: &[String]) -> Result<Vec<(String, Option<Vec<(String, String, String)>>)>, String> {
        Err("Only on Windows.".into())
    }
    pub fn esc_pressed() -> bool {
        false
    }
    pub fn sync_group(_group: &str, _wanted: &[(String, String, String)], _rebuild: bool, _ignore_order: bool, _force: bool, _profiles: &[String]) -> Result<(String, Vec<(String, String, String)>), String> {
        Err("Only on Windows.".into())
    }
    pub fn delete_group(_group: &str) -> Result<String, String> {
        Err("Only on Windows.".into())
    }
    pub fn rename_group(_from: &str, _to: &str) -> Result<String, String> {
        Err("Only on Windows.".into())
    }
    pub fn play_character(_account: &str, _character: &str) -> Result<String, String> {
        Err("Only on Windows.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::same_group;

    #[test]
    fn the_profile_list_is_in_the_launchers_order() {
        let mut names: Vec<String> = (1..=33).map(|n| n.to_string()).collect();
        names.extend(["tsawind", "PI2", "Alphas", "Default", "DailyLogin", "Test01", "PI1", "Scan", "Standard", "RollFleet", "PI3"].map(String::from));
        let list = super::launcher_order(&names);
        // Tsa: from the top, 32 Downs picked "8"; Down once "1", twice "10", three times "11".
        assert_eq!(list.iter().position(|p| p == "8"), Some(31));
        assert_eq!(&list[..3], ["1", "10", "11"]);
        assert_eq!(&list[list.len() - 5..], ["RollFleet", "Scan", "Standard", "Test01", "tsawind"]);
        assert_eq!(list.iter().position(|p| p == "Default"), Some(35));
    }

    #[test]
    fn account_rows_match_open_or_closed() {
        use super::row_of_account;
        assert!(row_of_account("Tsawind2", "tsawind2"));
        assert!(row_of_account("Girl Shady Tsawind Gallente Tsawind tsawind", "tsawind"));
        assert!(!row_of_account("Tsawind2", "tsawind"));
        assert!(!row_of_account("tsawind10", "tsawind1"));
        assert!(!row_of_account("Tsawind2", ""));
    }

    #[test]
    fn the_panel_is_found_without_a_launch_group() {
        let buttons = |names: &[&str]| names.iter().enumerate().map(|(i, n)| (i * 2, n.to_string())).collect::<Vec<_>>();
        // Tsa's: with launch groups there's a LAUNCH button.
        let with = buttons(&["EVE Online", "VIEW NEWS ARCHIVE", "one", "ADD ACCOUNT", "LAUNCH", "EVE Online Ready", "PLEX 25", "Clone State Omega", "Account Settings", "PLAY NOW"]);
        assert_eq!(super::panel_start(&with), Some(9));
        // Dagwar's: none yet, so no LAUNCH; the sidebar's own "EVE Online" isn't the tab.
        let without = buttons(&["EVE Online", "VIEW NEWS ARCHIVE", "one", "ADD ACCOUNT", "EVE Online Ready", "PLEX 0", "Clone State Alpha", "Settings", "PLAY NOW"]);
        assert_eq!(super::panel_start(&without), Some(7));
        // The panel before the accounts in the tree: from the tab before PLEX.
        let turned = buttons(&["EVE Online", "EVE Online Ready", "PLEX 0", "Clone State Alpha", "one", "ADD ACCOUNT"]);
        assert_eq!(super::panel_start(&turned), Some(2));
        assert_eq!(super::panel_start(&buttons(&["EVE Online", "ADD ACCOUNT"])), None);
        assert!(super::is_tab("Settings", "Account Settings") && super::is_tab("Account Settings", "Account Settings"));
        assert!(!super::is_tab("Settings", "PLEX") && super::is_tab("Clone State Omega", "Clone State"));
    }

    #[test]
    fn an_account_without_characters_is_opened() {
        assert!(super::row_closed("observer6", "observer6"));
        assert!(super::row_closed("Create a Capsuleer observer6", "observer6"));
        assert!(!super::row_closed("Observer89 Create a Capsuleer observer5", "observer5"));
        assert_eq!(super::account_of_row("Create a Capsuleer"), None);
        assert_eq!(super::account_of_row("Create a Capsuleer observer6").as_deref(), Some("observer6"));
    }

    #[test]
    fn account_of_an_open_or_closed_row() {
        assert_eq!(super::account_of_row("Girl Shady Tsawind Gallente Tsawind tsawind").as_deref(), Some("tsawind"));
        assert_eq!(super::account_of_row("Tsawind2").as_deref(), Some("Tsawind2"));
        assert_eq!(super::account_of_row("  "), None);
    }

    #[test]
    fn launch_group_rows_from_their_boxes() {
        let b = |l: &str, v: &str| (l.to_string(), v.to_string());
        let rows = super::group_rows(&[
            b("User account", "tsawind"), b("Character", "Tsawind"), b("Client profile", "1"),
            b("User account", "tsawind10"), b("Character", ""), b("Client profile", "10"),
            b("User account", ""), b("Character", ""), b("Client profile", ""),
        ]);
        assert_eq!(rows, vec![("tsawind".into(), "Tsawind".into(), "1".into()), ("tsawind10".into(), String::new(), "10".into())]);
    }

    #[test]
    fn group_names_match_loosely() {
        assert!(same_group(" DailyLogin ", "dailylogin"));
        assert!(same_group("12-26+28-33 alphas", "12-26+28-33 Alphas"));
        assert!(!same_group("all", "All Omega"));
        assert!(!same_group("Daisy", "Daisy Bhaals"));
    }
}
