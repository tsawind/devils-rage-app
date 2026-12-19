//! 18 Dec (Tsa: templates "open in game, probably labeled by character, planet, material, date,
//! then deleted after it's installed"): PI templates put where EVE lists them (Documents\EVE\
//! PlanetaryInteractionTemplates), each file named so you can tell it apart, and the ones the app
//! put there taken away again after one 6 d 20 h cycle (installed by then), or when you ask.
//! Only files the app wrote (noted in eve-pi-templates.json) are ever removed.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

/// One cycle and a bit: a template put in for a restart has been used by then.
const KEEP_FOR: Duration = Duration::from_secs(8 * 24 * 3600);

#[derive(Default, Serialize, Deserialize)]
struct Written {
    /// File name → when it was written (unix seconds).
    #[serde(default)]
    files: std::collections::BTreeMap<String, u64>,
}

pub fn folder() -> Option<PathBuf> {
    dirs::document_dir().map(|d| d.join("EVE").join("PlanetaryInteractionTemplates"))
}

fn notes_path(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_config_dir().ok().map(|d| d.join("eve-pi-templates.json"))
}

fn load(app: &AppHandle) -> Written {
    notes_path(app).and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(app: &AppHandle, w: &Written) {
    if let Some(p) = notes_path(app) {
        let _ = std::fs::write(p, serde_json::to_string_pretty(w).unwrap_or_default());
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// A name Windows takes: letters, digits, spaces and - · _ ( ) kept, the rest as spaces.
pub fn file_name(parts: &[&str], day: &str) -> String {
    let clean = |t: &str| -> String {
        let kept: String = t.chars().map(|c| if c.is_alphanumeric() || " -_()·.".contains(c) { c } else { ' ' }).collect();
        kept.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let mut name: Vec<String> = parts.iter().map(|p| clean(p)).filter(|p| !p.is_empty()).collect();
    if !day.is_empty() {
        name.push(clean(day));
    }
    let joined = name.join(" - ");
    let joined: String = joined.chars().take(120).collect();
    format!("{}.json", if joined.is_empty() { "PI template".to_string() } else { joined.trim_end_matches('.').to_string() })
}

/// Put one template in EVE's folder. `body`: EVE's template JSON (checked to parse).
pub fn put(app: &AppHandle, parts: &[&str], day: &str, body: &str) -> Result<String, String> {
    serde_json::from_str::<serde_json::Value>(body).map_err(|e| format!("That isn't a template EVE can read ({e})."))?;
    let dir = folder().ok_or("Couldn't find your Documents folder.")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't make {}: {e}", dir.display()))?;
    let name = file_name(parts, day);
    std::fs::write(dir.join(&name), body).map_err(|e| format!("Couldn't write {name}: {e}"))?;
    let mut w = load(app);
    w.files.insert(name.clone(), now());
    save(app, &w);
    log::info!("PI template put in EVE's templates folder: {name}");
    Ok(name)
}

/// Take away the templates the app put in: all of them, or only those older than one cycle.
pub fn clear(app: &AppHandle, all: bool) -> usize {
    let Some(dir) = folder() else { return 0 };
    let mut w = load(app);
    let cutoff = now().saturating_sub(KEEP_FOR.as_secs());
    let mut gone = 0;
    w.files.retain(|name, at| {
        if !all && *at > cutoff {
            return true;
        }
        let path = dir.join(name);
        if !path.exists() {
            return false;
        }
        if std::fs::remove_file(&path).is_ok() {
            gone += 1;
            return false;
        }
        true
    });
    save(app, &w);
    if gone > 0 {
        log::info!("PI templates: took {gone} the app had put in out of EVE's templates folder");
    }
    gone
}

/// Once at start and then every few hours: templates past one cycle go.
pub fn start(app: AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(60));
        clear(&app, false);
        std::thread::sleep(Duration::from_secs(6 * 3600));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_files_are_named_to_be_told_apart() {
        assert_eq!(file_name(&["LuigiSquirrel", "J145735 VIII", "Oxides (P2)"], "2026-12-18"), "LuigiSquirrel - J145735 VIII - Oxides (P2) - 2026-12-18.json");
        assert_eq!(file_name(&["a/b:c*?", ""], ""), "a b c.json");
        assert_eq!(file_name(&[], ""), "PI template.json");
    }
}
