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

/// Whether a launch group's name in the launcher is the one asked for (spaces and case aside).
#[cfg_attr(not(windows), allow(dead_code))]
fn same_group(shown: &str, wanted: &str) -> bool {
    shown.trim().eq_ignore_ascii_case(wanted.trim())
}

#[cfg(windows)]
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
        UIA_ListControlTypeId, UIA_ListItemControlTypeId, UIA_ScrollItemPatternId, UIA_SelectionItemPatternId, UIA_ValuePatternId, UIA_PATTERN_ID,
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
            if !is_front(hwnd) {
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

        /// Enter: take the highlighted row.
        pub fn enter(hwnd: isize) -> bool {
            send(hwnd, &[key(VK_RETURN, 0, 0), key(VK_RETURN, 0, KEYEVENTF_KEYUP)])
        }

        /// Down then Enter: the first match in the list.
        pub fn down_enter(hwnd: isize) -> bool {
            send(hwnd, &[key(VK_DOWN, 0, 0), key(VK_DOWN, 0, KEYEVENTF_KEYUP)]) && {
                std::thread::sleep(std::time::Duration::from_millis(150));
                send(hwnd, &[key(VK_RETURN, 0, 0), key(VK_RETURN, 0, KEYEVENTF_KEYUP)])
            }
        }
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
            // Open the list, or type the name into the box to narrow it, then pick the group.
            // SAFETY: as above.
            unsafe {
                let _ = combo_el.SetFocus();
            }
            log::info!("launch group: the group box is {}:{}{}", combo.kind, combo.name, describe_patterns(&combo_el));
            if let Some(p) = pattern::<IUIAutomationExpandCollapsePattern>(&combo_el, UIA_ExpandCollapsePatternId) {
                // SAFETY: as above.
                let _ = unsafe { p.Expand() };
            } else {
                // No "expand": open it the way a click on it would.
                let _ = press(&combo_el);
            }
            std::thread::sleep(Duration::from_millis(500));
            let mut item = group_row(scan(&ua, &root), group);
            // dev.319: the text box inside it ("Pick a launch group", an edit box of its own):
            // the name goes there, as typing it would (dev.318 set the combo box's value, which
            // changed nothing, and its list never showed up for Windows to see).
            let edit_el = scan(&ua, &root).into_iter().find(|n| n.kind == UIA_EditControlTypeId.0 && n.name.to_lowercase().contains("launch group")).map(|n| n.el);
            if item.is_none() {
                if let Some(p) = edit_el.as_ref().and_then(|e| pattern::<IUIAutomationValuePattern>(e, UIA_ValuePatternId)) {
                    // SAFETY: as above.
                    let _ = unsafe { p.SetValue(&BSTR::from(group)) };
                }
                std::thread::sleep(Duration::from_millis(600));
                item = group_row(scan(&ua, &root), group);
            }
            if item.is_none() {
                // Last way: really type it into the launcher's box (the launcher only, never
                // EVE: keys are sent only while the launcher's window is in front), then take
                // the list's first match. What the box then shows is checked before LAUNCH.
                if let Some(edit) = edit_el.as_ref() {
                    // SAFETY: as above.
                    unsafe {
                        let _ = edit.SetFocus();
                    }
                    if keys::front(hwnd) {
                        keys::select_all_and_type(hwnd, group);
                        std::thread::sleep(Duration::from_millis(600));
                        item = group_row(scan(&ua, &root), group);
                        if item.is_none() && keys::down_enter(hwnd) {
                            log::info!("launch group: typed \"{group}\" into the launcher's box and took the list's first match");
                            std::thread::sleep(Duration::from_millis(600));
                        }
                    } else {
                        log::info!("launch group: the launcher didn't come to the front: nothing typed");
                    }
                }
            }
            let picked_by_keys = item.is_none() && same_group(&group_box(&scan(&ua, &root)).map(|n| value(&n.el)).unwrap_or_default(), group);
            if picked_by_keys {
                // Picked already (by typing): straight on to LAUNCH below.
            } else if let Some(item) = item {
                if let Some(p) = pattern::<IUIAutomationScrollItemPattern>(&item.el, UIA_ScrollItemPatternId) {
                    // SAFETY: as above.
                    let _ = unsafe { p.ScrollIntoView() };
                }
                log::info!("launch group: picking {}:{}{}", item.kind, item.name, describe_patterns(&item.el));
                // dev.320: a click on the row first ("select" only highlighted it: the box
                // still said "Pick a launch group").
                let clicked = pattern::<IUIAutomationInvokePattern>(&item.el, UIA_InvokePatternId)
                    // SAFETY: as above.
                    .is_some_and(|p| unsafe { p.Invoke() }.is_ok());
                if !clicked && !press_up(&ua, &item.el) {
                    log_tree(&scan(&ua, &root));
                    return Err(format!("Found \"{group}\" in the launcher's list but couldn't pick it."));
                }
                std::thread::sleep(Duration::from_millis(500));
                let shows = |ua: &IUIAutomation| same_group(&group_box(&scan(ua, &root)).map(|n| value(&n.el)).unwrap_or_default(), group);
                if !shows(&ua) {
                    // Still not taken: Down + Enter in the launcher's box, as Tsa does by hand.
                    if let Some(edit) = edit_el.as_ref() {
                        // SAFETY: as above.
                        unsafe {
                            let _ = edit.SetFocus();
                        }
                    }
                    // Enter alone first (the row may already be the highlighted one), then
                    // Down + Enter.
                    if keys::front(hwnd) && keys::enter(hwnd) {
                        log::info!("launch group: the row didn't take a click: pressed Enter in the launcher's box");
                        std::thread::sleep(Duration::from_millis(600));
                    }
                    if !shows(&ua) && keys::front(hwnd) && keys::down_enter(hwnd) {
                        log::info!("launch group: pressed Down + Enter in the launcher's box");
                        std::thread::sleep(Duration::from_millis(600));
                    }
                }
            } else {
                log_tree(&scan(&ua, &root));
                return Err(format!("The launcher has no launch group named \"{group}\" (or its list didn't open; the launcher's controls are in Peepshow's log)."));
            }
        }
        let nodes = scan(&ua, &root);
        let shown = group_box(&nodes).map(|n| value(&n.el)).unwrap_or_default();
        if !shown.is_empty() && !same_group(&shown, group) {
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
}

#[cfg(test)]
mod tests {
    use super::same_group;

    #[test]
    fn group_names_match_loosely() {
        assert!(same_group(" DailyLogin ", "dailylogin"));
        assert!(same_group("12-26+28-33 alphas", "12-26+28-33 Alphas"));
        assert!(!same_group("all", "All Omega"));
        assert!(!same_group("Daisy", "Daisy Bhaals"));
    }
}
