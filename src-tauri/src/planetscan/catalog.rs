//! 1 Dec (Tsa: "start building a catalog of multiple resolutions and graphics settings"): what a
//! sky / planet map was recorded with — the client's settings profile, its picture size and the
//! graphics settings in that profile — kept next to the map, every change also added to
//! `catalog.jsonl`, and compared with the client scanning now (maps made on other settings track
//! badly: planet IV, 30 Nov).

use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The scanning client's setup now: profile, picture size, graphics settings.
pub fn settings_now(client: &str, size: (usize, usize)) -> Value {
    let handle = crate::clipboard::open_eve_windows().into_iter().find(|(n, _)| n == client).map(|(_, h)| h);
    let profile = handle.and_then(crate::startline::settings_folder_of_window);
    let graphics = profile
        .as_ref()
        .and_then(|p| crate::profiles::root().ok().map(|r| r.join(format!("settings_{p}")).join("core_public__.yaml")))
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|t| crate::tuning::read_values(&t))
        .unwrap_or_default();
    json!({ "profile": profile, "size": [size.0, size.1], "graphics": graphics })
}

fn sidecar(dir: &Path, planet: u64, kind: &str) -> std::path::PathBuf {
    dir.join(format!("{planet}-{kind}-settings.json"))
}

/// Differences between a map's settings and now, in words ("Texture quality: map 2, now 1").
pub fn differences(saved: &Value, now: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if saved["profile"] != now["profile"] && !saved["profile"].is_null() && !now["profile"].is_null() {
        out.push(format!("profile: map {}, now {}", saved["profile"].as_str().unwrap_or("?"), now["profile"].as_str().unwrap_or("?")));
    }
    if saved["size"] != now["size"] {
        let s = |v: &Value| format!("{}×{}", v[0], v[1]);
        out.push(format!("window: map {}, now {}", s(&saved["size"]), s(&now["size"])));
    }
    if let (Some(a), Some(b)) = (saved["graphics"].as_object(), now["graphics"].as_object()) {
        for (key, was) in a {
            if let Some(is) = b.get(key).filter(|is| *is != was) {
                let label = crate::tuning::lever(key).map_or(key.as_str(), |l| l.label);
                out.push(format!("{label}: map {}, now {}", was.as_str().unwrap_or("?"), is.as_str().unwrap_or("?")));
            }
        }
    }
    out
}

/// After a map is written: keep what it was recorded with. A map carried on under other
/// settings is marked mixed; every new combination is added to the catalog.
pub fn record(dir: &Path, planet: u64, kind: &str, client: &str, size: (usize, usize)) {
    let now = settings_now(client, size);
    // Its profile is still being read (or can't be): nothing to note yet.
    if now["profile"].is_null() {
        return;
    }
    let path = sidecar(dir, planet, kind);
    let before: Option<Value> = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok());
    let changed = before.as_ref().map_or(true, |b| !differences(b, &now).is_empty());
    let mixed = before.as_ref().is_some_and(|b| b["mixed"].as_bool() == Some(true)) || (changed && before.is_some());
    if !changed && before.is_some() {
        return;
    }
    let entry = json!({ "planet": planet, "map": kind, "client": client, "at": chrono_now(), "mixed": mixed, "profile": now["profile"], "size": now["size"], "graphics": now["graphics"] });
    let _ = std::fs::write(&path, entry.to_string());
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("catalog.jsonl")) {
        let _ = writeln!(f, "{entry}");
    }
}

fn chrono_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// For the scan page, at most every 5 s: this planet's maps against the client now.
static CHECK: Mutex<Option<(Instant, String, Value)>> = Mutex::new(None);

pub fn check(dir: &Path, planet: u64, client: &str, size: (usize, usize)) -> Value {
    let key = format!("{planet}|{client}|{}x{}", size.0, size.1);
    let mut cache = CHECK.lock().unwrap();
    if let Some((at, k, v)) = cache.as_ref() {
        if *k == key && at.elapsed() < Duration::from_secs(5) {
            return v.clone();
        }
    }
    let now = settings_now(client, size);
    let mut maps = serde_json::Map::new();
    for kind in ["sky", "bare"] {
        let saved: Option<Value> = std::fs::read_to_string(sidecar(dir, planet, kind)).ok().and_then(|t| serde_json::from_str(&t).ok());
        maps.insert(kind.into(), saved.map_or(Value::Null, |s| json!({ "differs": differences(&s, &now), "mixed": s["mixed"], "profile": s["profile"], "size": s["size"] })));
    }
    let v = json!({ "now": now, "maps": maps });
    *cache = Some((Instant::now(), key, v.clone()));
    v
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn differences_in_words() {
        let map = json!({ "profile": "Scan", "size": [1918, 1024], "graphics": { "textureQuality": "2", "shaderQuality": "1" } });
        let now = json!({ "profile": "2", "size": [1918, 1024], "graphics": { "textureQuality": "1", "shaderQuality": "1" } });
        let d = super::differences(&map, &now);
        assert_eq!(d.len(), 2);
        assert!(d[0].starts_with("profile: map Scan, now 2"));
        assert!(d[1].contains("map 2, now 1"));
        assert!(super::differences(&map, &map).is_empty());
    }
}
