//! 30 Nov: fast switching. A key of its own for one client (for a Stream Deck button, a pedal
//! or F13–F24): one press brings that one client to the front. Nothing is typed or clicked in
//! EVE; the window is only brought forward, like clicking its preview.
//!
//! Plus a switch-speed test: bring each open client forward in turn and time how long Windows
//! takes to put it in front, and how long until the client draws its first new frame.

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use tauri::AppHandle;

pub const FILE: &str = "client-keys.json";

/// One client's key: "F13", "Control+Alt+Digit1"… and the client's name ("Login 3" for a login screen).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ClientKey {
    pub key: String,
    pub client: String,
}

pub fn load(app: &AppHandle) -> Vec<ClientKey> {
    crate::shared::app_config(app, FILE)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Vec<ClientKey>>(&s).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|k| !k.key.trim().is_empty() && !k.client.trim().is_empty())
        .collect()
}

#[tauri::command]
pub fn client_keys_get(app: AppHandle) -> Vec<ClientKey> {
    load(&app)
}

/// The open clients' names (characters first, then login screens), for the key list.
#[tauri::command]
pub fn client_keys_open() -> Vec<String> {
    let mut names: Vec<String> = crate::clipboard::open_clients()
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    names.sort_by_key(|n| {
        (
            crate::launch::login_number(n).is_some(),
            crate::launch::login_number(n).unwrap_or(0),
            n.to_lowercase(),
        )
    });
    names.dedup();
    names
}

/// Save the client keys and take them at once (the other app picks the file up within 2 s).
#[tauri::command]
pub fn client_keys_set(app: AppHandle, keys: Vec<ClientKey>) -> Result<(), String> {
    let keys = tidy(keys);
    let path = crate::shared::app_config(&app, FILE).ok_or("no settings folder")?;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&keys).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    #[cfg(desktop)]
    crate::launch::register_cycle_hotkeys(&app);
    Ok(())
}

/// Drop empty rows and give each key to one client only (the first row keeps it).
fn tidy(keys: Vec<ClientKey>) -> Vec<ClientKey> {
    let mut seen = std::collections::HashSet::new();
    keys.into_iter()
        .map(|k| ClientKey {
            key: k.key.trim().to_string(),
            client: k.client.trim().to_string(),
        })
        .filter(|k| !k.key.is_empty() && !k.client.is_empty())
        .filter(|k| seen.insert(k.key.to_ascii_uppercase()))
        .collect()
}

/// A client's key fired: wake it and bring it forward. Returns whether it was open.
pub fn bring(app: &AppHandle, name: &str) -> bool {
    let pressed = Instant::now();
    let clients = crate::clipboard::open_clients();
    let Some(handle) = clients
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, h)| *h)
    else {
        log::info!("client key: {name} isn't open");
        return false;
    };
    crate::clientpower::pedal(handle, &[handle]);
    crate::capture::focus_handle(handle);
    crate::previews::push_active(
        app,
        Some(name).filter(|n| crate::launch::login_number(n).is_none()),
    );
    log::info!(
        "client key: brought {name} forward ({} ms)",
        pressed.elapsed().as_millis()
    );
    true
}

/// One switch in the speed test.
#[derive(Serialize)]
pub struct Switch {
    pub client: String,
    /// Press → Windows says the client is in front (None: it never came forward in 2 s).
    pub front_ms: Option<f64>,
    /// Press → the client's first new frame after that (None: no frame in 2 s).
    pub frame_ms: Option<f64>,
}

/// Bring each open client (or the ones named) forward in turn, `rounds` times, and time each switch.
/// The clients are woken first, as the pedal does; `pause_ms` is the wait between switches.
#[tauri::command]
pub async fn switch_speed_test(
    app: AppHandle,
    clients: Option<Vec<String>>,
    rounds: Option<u32>,
    pause_ms: Option<u64>,
) -> Result<Vec<Switch>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        run_test(
            &app,
            clients,
            rounds.unwrap_or(2).clamp(1, 10),
            pause_ms.unwrap_or(400).clamp(50, 5000),
        )
    })
    .await
    .map_err(|e| e.to_string())
}

fn run_test(
    app: &AppHandle,
    wanted: Option<Vec<String>>,
    rounds: u32,
    pause_ms: u64,
) -> Vec<Switch> {
    let open = crate::clipboard::open_clients();
    let mut picked: Vec<(String, isize)> = match &wanted {
        Some(names) if !names.is_empty() => names
            .iter()
            .filter_map(|n| {
                open.iter()
                    .find(|(o, _)| o.eq_ignore_ascii_case(n))
                    .cloned()
            })
            .collect(),
        _ => open
            .into_iter()
            .filter(|(n, _)| crate::launch::login_number(n).is_none())
            .collect(),
    };
    picked.truncate(40);
    let handles: Vec<isize> = picked.iter().map(|(_, h)| *h).collect();
    crate::fpsmeter::also(&handles);
    // The frame counter needs about a second to start counting each window.
    std::thread::sleep(Duration::from_millis(1500));
    let mut out = Vec::new();
    for _ in 0..rounds {
        for (name, handle) in &picked {
            let pressed = Instant::now();
            crate::clientpower::pedal(*handle, &handles);
            crate::capture::focus_handle(*handle);
            let mut front_ms = None;
            while pressed.elapsed() < Duration::from_secs(2) {
                if crate::clipboard::foreground_handle() == *handle {
                    front_ms = Some(ms(pressed));
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let mut frame_ms = None;
            if front_ms.is_some() {
                let front_at = Instant::now();
                while pressed.elapsed() < Duration::from_secs(3) {
                    if crate::fpsmeter::last_frame(*handle).is_some_and(|at| at > front_at) {
                        frame_ms = Some(ms(pressed));
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            crate::previews::push_active(app, Some(name.as_str()));
            out.push(Switch {
                client: name.clone(),
                front_ms,
                frame_ms,
            });
            std::thread::sleep(Duration::from_millis(pause_ms));
        }
    }
    crate::fpsmeter::also(&[]);
    log::info!("switch speed test: {}", summary(&out));
    out
}

fn ms(since: Instant) -> f64 {
    (since.elapsed().as_secs_f64() * 10_000.0).round() / 10.0
}

/// "N switches · in front: median X ms, worst Y · first frame: median X ms, worst Y · Z missed".
pub fn summary(switches: &[Switch]) -> String {
    let stat = |mut v: Vec<f64>| -> String {
        if v.is_empty() {
            return "—".into();
        }
        v.sort_by(f64::total_cmp);
        format!(
            "median {:.0} ms, worst {:.0} ms",
            v[v.len() / 2],
            v[v.len() - 1]
        )
    };
    let front: Vec<f64> = switches.iter().filter_map(|s| s.front_ms).collect();
    let frame: Vec<f64> = switches.iter().filter_map(|s| s.frame_ms).collect();
    let missed = switches.iter().filter(|s| s.front_ms.is_none()).count();
    format!(
        "{} switches · in front: {} · first frame: {} · {missed} didn't come forward",
        switches.len(),
        stat(front),
        stat(frame)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_key_one_client_and_no_empty_rows() {
        let keys = vec![
            ClientKey {
                key: "F13".into(),
                client: "Tsawind".into(),
            },
            ClientKey {
                key: " f13 ".into(),
                client: "Other".into(),
            },
            ClientKey {
                key: "".into(),
                client: "Nobody".into(),
            },
            ClientKey {
                key: "F14".into(),
                client: " Darkness Holder ".into(),
            },
        ];
        let tidy = tidy(keys);
        assert_eq!(tidy.len(), 2);
        assert_eq!(tidy[0].client, "Tsawind");
        assert_eq!(tidy[1].client, "Darkness Holder");
    }

    #[test]
    fn summary_reads_medians_and_misses() {
        let s = summary(&[
            Switch {
                client: "A".into(),
                front_ms: Some(10.0),
                frame_ms: Some(30.0),
            },
            Switch {
                client: "B".into(),
                front_ms: Some(20.0),
                frame_ms: Some(50.0),
            },
            Switch {
                client: "C".into(),
                front_ms: None,
                frame_ms: None,
            },
        ]);
        assert!(s.starts_with("3 switches"));
        assert!(s.contains("worst 20 ms"));
        assert!(s.ends_with("1 didn't come forward"));
    }
}
