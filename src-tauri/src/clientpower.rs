//! 28 Nov: clients you're not looking at use less of the PC. The client in front (and the one
//! that was in front just before, for the pedal's back-and-forth) run at full speed; every other
//! EVE client gets a CPU cap, below-normal priority and Windows' efficiency mode, and can have its
//! memory handed back to Windows. This is ordinary Windows process management (like Process
//! Lasso): nothing in EVE is read, changed or clicked.
//!
//! The cap is a Windows job object per client, named `DevilsRage-EVE-<pid>`, so a restarted app
//! finds and lifts it. Caps never kill anything (no kill-on-close), are lifted when the app
//! closes, and lifted at start-up in case the app crashed.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use tauri::AppHandle;

const FILE: &str = "client-power.json";
/// How long a newly started client runs at full speed before it's parked.
const WARM_UP: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Power {
    /// "off", "light", "strong" or "max".
    pub level: String,
    /// Hand parked clients' memory back to Windows every few minutes.
    #[serde(default)]
    pub trim: bool,
    /// 28 Nov: mute parked clients (Windows' per-app volume, as in the Volume Mixer). A capped
    /// client's sound cut in and out about twice a second. Off unless ticked: a client you're
    /// not looking at must still be heard (getting shot, a hole activating).
    #[serde(default)]
    pub mute: bool,
}

impl Default for Power {
    fn default() -> Self {
        Power { level: "off".into(), trim: false, mute: false }
    }
}

/// A parked client's CPU cap, in hundredths of a percent of the whole CPU (all cores).
fn cap_of(level: &str) -> Option<u32> {
    match level {
        "light" => Some(1000), // 10%
        "strong" => Some(400), // 4%
        "max" => Some(150),    // 1.5%
        _ => None,
    }
}

static SETTINGS: Mutex<Option<Power>> = Mutex::new(None);

fn load(app: &AppHandle) -> Power {
    let mut s = SETTINGS.lock().unwrap();
    s.get_or_insert_with(|| crate::shared::app_config(app, FILE).and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()).clone()
}

#[tauri::command]
pub fn client_power_get(app: AppHandle) -> Power {
    load(&app)
}

#[tauri::command]
pub fn client_power_set(app: AppHandle, power: Power) -> Result<(), String> {
    if !["off", "light", "strong", "max"].contains(&power.level.as_str()) {
        return Err("not a level".into());
    }
    if let Some(path) = crate::shared::app_config(&app, FILE) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        std::fs::write(path, serde_json::to_string_pretty(&power).unwrap_or_default()).map_err(|e| e.to_string())?;
    }
    *SETTINGS.lock().unwrap() = Some(power.clone());
    log::info!("client power: parked clients {}{}", power.level, if power.trim { ", memory handed back" } else { "" });
    if power.level == "off" {
        imp::release_all();
    }
    if power.level == "off" || !power.mute {
        sound::set_muted(&[]);
    }
    Ok(())
}

/// What the loop has done to each client: pid → its cap (None: full speed).
static STATE: Mutex<Option<HashMap<u32, Option<u32>>>> = Mutex::new(None);

/// Start the watcher (Peepshow, or the Devils app when Peepshow isn't running).
pub fn start(app: &AppHandle) {
    imp::release_leftovers();
    let app = app.clone();
    std::thread::Builder::new()
        .name("client-power".into())
        .spawn(move || {
            let mut recent: Vec<u32> = Vec::new();
            let mut last_trim = std::time::Instant::now();
            // 28 Nov: a client starting up loads at full speed for its first minute (a capped
            // client took ages to reach the character screen), then is parked and trimmed.
            let mut first_seen: HashMap<u32, std::time::Instant> = HashMap::new();
            let mut last_sound = std::time::Instant::now();
            let mut was_muting = false;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(150));
                if !crate::clienttools::on() && crate::clienttools::peepshow_owns() {
                    continue;
                }
                let power = load(&app);
                let Some(cap) = cap_of(&power.level) else {
                    if was_muting {
                        sound::set_muted(&[]);
                        was_muting = false;
                    }
                    continue;
                };
                let front = imp::pid_of_window(crate::clipboard::foreground_handle());
                let clients: Vec<u32> = crate::clipboard::open_clients().into_iter().filter_map(|(_, h)| imp::pid_of_window(h)).collect();
                if let Some(f) = front.filter(|f| clients.contains(f)) {
                    if recent.first() != Some(&f) {
                        recent.retain(|p| *p != f);
                        recent.insert(0, f);
                        recent.truncate(2);
                    }
                }
                let trim_now = power.trim && last_trim.elapsed() > std::time::Duration::from_secs(120);
                if trim_now {
                    last_trim = std::time::Instant::now();
                }
                let mut changed = false;
                let mut state = STATE.lock().unwrap();
                let state = state.get_or_insert_with(HashMap::new);
                state.retain(|pid, _| clients.contains(pid));
                first_seen.retain(|pid, _| clients.contains(pid));
                for pid in &clients {
                    let warming = first_seen.entry(*pid).or_insert_with(std::time::Instant::now).elapsed() < WARM_UP;
                    let parked = !recent.contains(pid) && !warming;
                    let want = parked.then_some(cap);
                    if state.get(pid) != Some(&want) {
                        imp::set(*pid, want);
                        // Just parked: hand its memory back now, not in two minutes.
                        if parked && power.trim {
                            imp::trim(*pid);
                        }
                        state.insert(*pid, want);
                        changed = true;
                    }
                    if parked && trim_now {
                        imp::trim(*pid);
                    }
                }
                // Sound: at once when a client is parked or lifted, and every 2 s for clients
                // that only start playing sound later (a login screen's music).
                if changed || last_sound.elapsed() > std::time::Duration::from_secs(2) || was_muting != power.mute {
                    last_sound = std::time::Instant::now();
                    let parked: Vec<u32> = if power.mute { state.iter().filter(|(_, c)| c.is_some()).map(|(p, _)| *p).collect() } else { Vec::new() };
                    sound::set_muted(&parked);
                    was_muting = power.mute;
                }
            }
        })
        .ok();
}

/// Lift every cap (the app is closing).
pub fn release_all() {
    imp::release_all();
    sound::set_muted(&[]);
}

/// Parked clients' sound, through Windows' per-app volume (the Volume Mixer's mute switch):
/// muted while parked, unmuted the moment they're not. Only sessions this app muted are ever
/// unmuted, so a client you muted yourself in the Volume Mixer stays muted.
mod sound {
    use std::collections::HashSet;
    use std::sync::Mutex;

    static MUTED: Mutex<Option<HashSet<u32>>> = Mutex::new(None);

    /// Mute exactly these clients (by process id); unmute the ones we muted before that aren't.
    pub fn set_muted(pids: &[u32]) {
        let want: HashSet<u32> = pids.iter().copied().collect();
        let mut guard = MUTED.lock().unwrap();
        let before = guard.get_or_insert_with(HashSet::new);
        if want.is_empty() && before.is_empty() {
            return;
        }
        let done = imp::apply(&want, before);
        *before = done;
    }

    #[cfg(windows)]
    mod imp {
        use std::collections::HashSet;
        use windows::core::Interface;
        use windows::Win32::Media::Audio::{eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE};
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};

        /// Returns the clients now muted by us.
        pub fn apply(want: &HashSet<u32>, before: &HashSet<u32>) -> HashSet<u32> {
            match each(want, before) {
                Ok(done) => done,
                Err(err) => {
                    log::info!("client power: couldn't change a client's sound: {err}");
                    before.clone()
                }
            }
        }

        fn each(want: &HashSet<u32>, before: &HashSet<u32>) -> windows::core::Result<HashSet<u32>> {
            let mut done: HashSet<u32> = HashSet::new();
            // SAFETY: Windows' audio session interfaces, used as documented on this thread
            // (COM is started on it first; calling that again is harmless).
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let devices = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
                for d in 0..devices.GetCount()? {
                    let Ok(device) = devices.Item(d) else { continue };
                    let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
                    let Ok(sessions) = manager.GetSessionEnumerator() else { continue };
                    for s in 0..sessions.GetCount()? {
                        let Ok(control) = sessions.GetSession(s) else { continue };
                        let Ok(control2) = control.cast::<IAudioSessionControl2>() else { continue };
                        let Ok(pid) = control2.GetProcessId() else { continue };
                        let mute = want.contains(&pid);
                        if !mute && !before.contains(&pid) {
                            continue;
                        }
                        let Ok(volume) = control.cast::<ISimpleAudioVolume>() else { continue };
                        let _ = volume.SetMute(mute, std::ptr::null());
                        if mute {
                            done.insert(pid);
                        }
                    }
                }
            }
            Ok(done)
        }
    }

    #[cfg(not(windows))]
    mod imp {
        use std::collections::HashSet;
        pub fn apply(_want: &HashSet<u32>, _before: &HashSet<u32>) -> HashSet<u32> {
            HashSet::new()
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::sync::Mutex;

    type Handle = *mut c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn CloseHandle(h: Handle) -> i32;
        fn CreateJobObjectW(attrs: *const c_void, name: *const u16) -> Handle;
        fn OpenJobObjectW(access: u32, inherit: i32, name: *const u16) -> Handle;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn SetInformationJobObject(job: Handle, class: u32, info: *const c_void, len: u32) -> i32;
        fn SetPriorityClass(process: Handle, class: u32) -> i32;
        fn SetProcessInformation(process: Handle, class: u32, info: *const c_void, len: u32) -> i32;
        fn K32EmptyWorkingSet(process: Handle) -> i32;
    }
    #[link(name = "user32")]
    extern "system" {
        fn GetWindowThreadProcessId(hwnd: Handle, pid: *mut u32) -> u32;
    }

    const PROCESS_TERMINATE: u32 = 0x0001;
    const PROCESS_SET_QUOTA: u32 = 0x0100;
    const PROCESS_SET_INFORMATION: u32 = 0x0200;
    const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
    const JOB_OBJECT_ALL_ACCESS: u32 = 0x1F_001F;
    const JOB_CPU_RATE: u32 = 15; // JobObjectCpuRateControlInformation
    const CPU_RATE_ENABLE: u32 = 0x1;
    const CPU_RATE_HARD_CAP: u32 = 0x4;
    const NORMAL_PRIORITY: u32 = 0x20;
    const BELOW_NORMAL_PRIORITY: u32 = 0x4000;
    const PROCESS_POWER_THROTTLING: u32 = 4;
    const THROTTLE_EXECUTION_SPEED: u32 = 0x1;

    #[repr(C)]
    struct CpuRate {
        flags: u32,
        rate: u32,
    }

    #[repr(C)]
    struct Throttle {
        version: u32,
        control: u32,
        state: u32,
    }

    /// Our job per client (pid → job handle, kept open while the client runs).
    struct Jobs(HashMap<u32, isize>);
    static JOBS: Mutex<Option<Jobs>> = Mutex::new(None);

    fn name(pid: u32) -> Vec<u16> {
        format!("DevilsRage-EVE-{pid}").encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn pid_of_window(handle: isize) -> Option<u32> {
        if handle == 0 {
            return None;
        }
        let mut pid = 0u32;
        // SAFETY: only reads which process owns the window.
        unsafe { GetWindowThreadProcessId(handle as Handle, &mut pid) };
        (pid != 0).then_some(pid)
    }

    fn rate(job: Handle, cap: Option<u32>) {
        let info = match cap {
            Some(r) => CpuRate { flags: CPU_RATE_ENABLE | CPU_RATE_HARD_CAP, rate: r.max(1) },
            None => CpuRate { flags: 0, rate: 0 },
        };
        // SAFETY: our job handle and a correctly sized struct.
        unsafe { SetInformationJobObject(job, JOB_CPU_RATE, &info as *const CpuRate as *const c_void, std::mem::size_of::<CpuRate>() as u32) };
    }

    /// Park a client (`Some(cap)`) or let it run at full speed (`None`).
    pub fn set(pid: u32, cap: Option<u32>) {
        // SAFETY: opened with only the rights used below, closed at the end.
        let process = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE | PROCESS_SET_INFORMATION, 0, pid) };
        if process.is_null() {
            return;
        }
        let mut jobs = JOBS.lock().unwrap();
        let jobs = jobs.get_or_insert_with(|| Jobs(HashMap::new()));
        let job = match jobs.0.get(&pid) {
            Some(j) => *j as Handle,
            None => {
                let n = name(pid);
                // SAFETY: a named job object; never kill-on-close, so closing it can't end EVE.
                let job = unsafe { CreateJobObjectW(std::ptr::null(), n.as_ptr()) };
                if job.is_null() {
                    unsafe { CloseHandle(process) };
                    return;
                }
                // SAFETY: both handles are valid; nested jobs are fine on Windows 8+.
                if unsafe { AssignProcessToJobObject(job, process) } == 0 {
                    log::info!("client power: couldn't take client {pid} in hand");
                }
                jobs.0.insert(pid, job as isize);
                job
            }
        };
        rate(job, cap);
        let parked = cap.is_some();
        // SAFETY: plain priority and power-throttling settings on a process we opened.
        unsafe {
            SetPriorityClass(process, if parked { BELOW_NORMAL_PRIORITY } else { NORMAL_PRIORITY });
            let t = Throttle { version: 1, control: THROTTLE_EXECUTION_SPEED, state: if parked { THROTTLE_EXECUTION_SPEED } else { 0 } };
            SetProcessInformation(process, PROCESS_POWER_THROTTLING, &t as *const Throttle as *const c_void, std::mem::size_of::<Throttle>() as u32);
            CloseHandle(process);
        }
    }

    /// Hand a parked client's memory back to Windows (it comes back as the client needs it).
    pub fn trim(pid: u32) {
        // SAFETY: opened with the rights EmptyWorkingSet needs, closed after.
        unsafe {
            let p = OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_INFORMATION, 0, pid);
            if !p.is_null() {
                K32EmptyWorkingSet(p);
                CloseHandle(p);
            }
        }
    }

    pub fn release_all() {
        let all: Vec<(u32, isize)> = JOBS.lock().unwrap().as_ref().map(|j| j.0.iter().map(|(p, h)| (*p, *h)).collect()).unwrap_or_default();
        for (pid, _) in &all {
            set(*pid, None);
        }
        if let Some(st) = super::STATE.lock().unwrap().as_mut() {
            st.clear();
        }
    }

    /// Caps left by an app that crashed: lift them on every running client.
    pub fn release_leftovers() {
        for (_, handle) in crate::clipboard::open_clients() {
            let Some(pid) = pid_of_window(handle) else { continue };
            let n = name(pid);
            // SAFETY: opens our own named job if it exists.
            let job = unsafe { OpenJobObjectW(JOB_OBJECT_ALL_ACCESS, 0, n.as_ptr()) };
            if !job.is_null() {
                rate(job, None);
                unsafe { CloseHandle(job) };
                log::info!("client power: lifted a cap left on client {pid}");
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn pid_of_window(_handle: isize) -> Option<u32> {
        None
    }
    pub fn set(_pid: u32, _cap: Option<u32>) {}
    pub fn trim(_pid: u32) {}
    pub fn release_all() {}
    pub fn release_leftovers() {}
}

#[cfg(test)]
mod tests {
    #[test]
    fn levels() {
        assert_eq!(super::cap_of("off"), None);
        assert_eq!(super::cap_of("light"), Some(1000));
        assert!(super::cap_of("max").unwrap() < super::cap_of("strong").unwrap());
    }
}
