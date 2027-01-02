//! 29 Nov (dev.326): "Tune this PC". Checks the Windows settings that mattered in Tsa's 33-client
//! tests (28 Nov) and fixes the safe ones with one click:
//! - memory and the commit limit (each EVE client reserves ~1.7–2 GB; at the limit nothing new
//!   can start: Tsa hit 106/114 GB before his page file was made bigger)
//! - "Show shadows under windows" (33 stacked clients made one black band)
//! - Xbox Game Bar's background recording (Game DVR)
//! - Game Mode, and hardware-accelerated GPU scheduling (read only)
//!
//! Only the current user's own settings are changed (no admin): the drop shadow through Windows'
//! own setting call, Game DVR through `reg add` under HKCU. Everything else is shown with how to
//! change it by hand.

use serde::Serialize;

#[derive(Debug, Clone, Serialize, Default)]
pub struct PcStatus {
    pub ram_total_mb: u64,
    pub ram_used_mb: u64,
    /// Windows' commit limit (RAM + page file) and how much of it is in use.
    pub commit_limit_mb: u64,
    pub commit_used_mb: u64,
    /// None: couldn't tell.
    pub shadows: Option<bool>,
    pub game_dvr: Option<bool>,
    pub game_mode: Option<bool>,
    pub gpu_scheduling: Option<bool>,
    pub eve_clients: usize,
}

/// 1 Jan: memory in use and in all, in MB (a quick question, unlike the rest here).
pub fn memory_mb() -> Option<(u64, u64)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // SAFETY: a zeroed MEMORYSTATUSEX with its length set, filled by Windows.
        let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: as above.
        if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 {
            return Some(((m.ullTotalPhys - m.ullAvailPhys.min(m.ullTotalPhys)) / 1_048_576, m.ullTotalPhys / 1_048_576));
        }
    }
    None
}

#[tauri::command]
pub async fn pc_tune_status() -> PcStatus {
    tauri::async_runtime::spawn_blocking(imp::status).await.unwrap_or_default()
}

/// Fix one item: "shadows" (turn window shadows off) or "game_dvr" (background recording off).
#[tauri::command]
pub async fn pc_tune_fix(item: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || imp::fix(&item)).await.map_err(|e| e.to_string())?
}

/// A DWORD value out of `reg query` output (`    Name    REG_DWORD    0x1`).
#[cfg_attr(not(windows), allow(dead_code))]
fn dword_in(output: &str, name: &str) -> Option<u32> {
    output.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        (parts.next()? == name && parts.next()? == "REG_DWORD").then_some(())?;
        let value = parts.next()?;
        u32::from_str_radix(value.trim_start_matches("0x"), 16).ok()
    })
}

#[cfg(windows)]
mod imp {
    use super::{dword_in, PcStatus};
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;

    fn reg_dword(key: &str, name: &str) -> Option<u32> {
        let out = std::process::Command::new("reg").args(["query", key, "/v", name]).creation_flags(NO_WINDOW).output().ok()?;
        dword_in(&String::from_utf8_lossy(&out.stdout), name)
    }

    fn reg_set(key: &str, name: &str, value: u32) -> Result<(), String> {
        let ok = std::process::Command::new("reg")
            .args(["add", key, "/v", name, "/t", "REG_DWORD", "/d", &value.to_string(), "/f"])
            .creation_flags(NO_WINDOW)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            Ok(())
        } else {
            Err(format!("Windows didn't take {name}."))
        }
    }

    const DVR_STORE: &str = r"HKCU\System\GameConfigStore";
    const DVR_CAPTURE: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\GameDVR";

    fn shadows() -> Option<bool> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETDROPSHADOW};
        let mut on: i32 = 0;
        // SAFETY: SPI_GETDROPSHADOW writes one BOOL into `on`.
        let ok = unsafe { SystemParametersInfoW(SPI_GETDROPSHADOW, 0, &mut on as *mut i32 as *mut _, 0) } != 0;
        ok.then_some(on != 0)
    }

    pub fn status() -> PcStatus {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // SAFETY: a zeroed MEMORYSTATUSEX with its length set, filled by Windows.
        let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: as above.
        unsafe { GlobalMemoryStatusEx(&mut m) };
        let mb = |b: u64| b / (1024 * 1024);
        PcStatus {
            ram_total_mb: mb(m.ullTotalPhys),
            ram_used_mb: mb(m.ullTotalPhys.saturating_sub(m.ullAvailPhys)),
            commit_limit_mb: mb(m.ullTotalPageFile),
            commit_used_mb: mb(m.ullTotalPageFile.saturating_sub(m.ullAvailPageFile)),
            shadows: shadows(),
            // Recording is on unless either switch says off.
            game_dvr: match (reg_dword(DVR_STORE, "GameDVR_Enabled"), reg_dword(DVR_CAPTURE, "AppCaptureEnabled")) {
                (Some(0), _) | (_, Some(0)) => Some(false),
                (None, None) => None,
                _ => Some(true),
            },
            // Game Mode is on unless switched off.
            game_mode: Some(reg_dword(r"HKCU\Software\Microsoft\GameBar", "AutoGameModeEnabled") != Some(0)),
            gpu_scheduling: reg_dword(r"HKLM\SYSTEM\CurrentControlSet\Control\GraphicsDrivers", "HwSchMode").map(|v| v == 2),
            eve_clients: crate::profiles::clients_open(),
        }
    }

    pub fn fix(item: &str) -> Result<String, String> {
        match item {
            "shadows" => {
                use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_SETDROPSHADOW};
                // SAFETY: SPI_SETDROPSHADOW takes the new value in pvParam (0 = off).
                let ok = unsafe { SystemParametersInfoW(SPI_SETDROPSHADOW, 0, std::ptr::null_mut(), SPIF_UPDATEINIFILE | SPIF_SENDCHANGE) } != 0;
                if ok {
                    log::info!("tune: window shadows off");
                    Ok("Window shadows are off.".into())
                } else {
                    Err("Windows didn't take it: untick \"Show shadows under windows\" in Performance Options.".into())
                }
            }
            "game_dvr" => {
                reg_set(DVR_STORE, "GameDVR_Enabled", 0)?;
                reg_set(DVR_CAPTURE, "AppCaptureEnabled", 0)?;
                log::info!("tune: Game Bar background recording off");
                Ok("Game Bar's background recording is off.".into())
            }
            _ => Err("not something this page changes".into()),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::PcStatus;
    pub fn status() -> PcStatus {
        PcStatus::default()
    }
    pub fn fix(_item: &str) -> Result<String, String> {
        Err("Only on Windows.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::dword_in;

    #[test]
    fn reads_a_dword_from_reg_query() {
        let out = "\r\nHKEY_CURRENT_USER\\System\\GameConfigStore\r\n    GameDVR_Enabled    REG_DWORD    0x1\r\n\r\n";
        assert_eq!(dword_in(out, "GameDVR_Enabled"), Some(1));
        assert_eq!(dword_in(out, "AppCaptureEnabled"), None);
        assert_eq!(dword_in("    HwSchMode    REG_DWORD    0x2", "HwSchMode"), Some(2));
    }
}
