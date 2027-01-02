//! 8 Dec (Tsa: "make a simulator"): EVE's settings without EVE. One page shows a client profile
//! the way the game would use it, and writes it back with that profile's clients closed:
//!
//! - the layout: every window a character has, at its real spot on a client of the profile's
//!   size, which are open, and its overview windows' tabs;
//! - the settings tabs: every lever mapped on 8 Dec (claude/settings-writer-levers.md), in the
//!   profile file, the account file and the character file;
//! - the shortcuts (`cmd.customCmds`), with EVE's own rule that a key belongs to one command;
//! - a fresh client: a new profile from the launcher's defaults, never in Fullscreen.
//!
//! Every write backs up the files it changes first (the app's backups folder, so Tidy lists
//! them). Fixed rules: the default warp-to distance is never written (it stays 0 km), LOD is
//! never below 1 (0 stops EVE from opening), nothing is ever put in Fullscreen, and no shortcut
//! is ever a bare Ctrl, Alt or Shift.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::blueraw::{self, Key, Node, Value};

/// One setting kept in an account file (`core_user_<id>.dat`) or a character file
/// (`core_char_<id>.dat`).
#[derive(Debug, Clone, Copy, Serialize)]
pub struct DatLever {
    pub tab: &'static str,
    /// "account" or "character".
    pub file: &'static str,
    pub section: &'static str,
    pub key: &'static str,
    /// Written with the same value too (EVE keeps some sliders twice).
    pub also: Option<&'static str>,
    /// "switch" (on / off), "number", "slider" (0 … 1), "signed" (-1 … 1), "choice", "text"
    pub kind: &'static str,
    pub label: &'static str,
    pub choices: &'static [(&'static str, &'static str)],
}

const fn lever(tab: &'static str, file: &'static str, section: &'static str, key: &'static str, kind: &'static str, label: &'static str) -> DatLever {
    DatLever { tab, file, section, key, also: None, kind, label, choices: &[] }
}

const fn pair(tab: &'static str, section: &'static str, key: &'static str, also: &'static str, kind: &'static str, label: &'static str) -> DatLever {
    DatLever { tab, file: "account", section, key, also: Some(also), kind, label, choices: &[] }
}

const fn choice(tab: &'static str, file: &'static str, section: &'static str, key: &'static str, label: &'static str, choices: &'static [(&'static str, &'static str)]) -> DatLever {
    DatLever { tab, file, section, key, also: None, kind: "choice", label, choices }
}

const THEMES: &[(&str, &str)] = &[
    ("UI/ColorThemes/Amarr", "Amarr"),
    ("UI/ColorThemes/Caldari", "Caldari"),
    ("UI/ColorThemes/Gallente", "Gallente"),
    ("UI/ColorThemes/Minmatar", "Minmatar"),
    ("UI/ColorThemes/Photon", "Photon"),
];
const ROUTES: &[(&str, &str)] = &[("shortest", "Shortest"), ("safe", "Safer"), ("unsafe", "Less secure")];
const MARGINS: &[(&str, &str)] = &[("0", "Auto"), ("1", "Normal"), ("2", "Compact")];
const COLOR_BLIND: &[(&str, &str)] = &[("0", "Off"), ("2", "Tritanopia"), ("3", "Custom")];

/// Every account and character lever mapped in game on 8 Dec.
pub const DAT_LEVERS: &[DatLever] = &[
    // Gameplay
    lever("Gameplay", "account", "ui", "autoTargetBack", "number", "Auto Target Back (targets)"),
    choice("Gameplay", "account", "ui", "actionmenuBtn", "Open Radial Menu With", &[("0", "Left mouse"), ("1", "Right mouse"), ("2", "Middle mouse")]),
    lever("Gameplay", "account", "ui", "actionMenuExpandTime", "number", "Radial Menu Delay (ms)"),
    lever("Gameplay", "account", "ui", "tooltipDelayBracket", "number", "Bracket List Delay (ms)"),
    lever("Gameplay", "account", "ui", "bracketmenu_docked", "switch", "Compact list for brackets gathered to edges"),
    lever("Gameplay", "account", "ui", "bracketmenu_floating", "switch", "Compact list for brackets positioned in space"),
    lever("Gameplay", "account", "ui", "use_classic_starmap", "switch", "Use classic star map"),
    lever("Gameplay", "account", "ui", "autoRejectInvitations", "switch", "Chat: Auto Reject Invitations"),
    lever("Gameplay", "account", "ui", "logchat", "switch", "Chat: Log Chat to File (keep on: intel and the app read it)"),
    lever("Gameplay", "account", "ui", "chat_light_background_default", "switch", "New chat windows: light background"),
    lever("Gameplay", "account", "ui", "chat_show_member_list_default", "switch", "New chat windows: member list"),
    lever("Gameplay", "account", "ui", "chat_compact_member_entries", "switch", "New chat windows: compact member entries"),
    lever("Gameplay", "account", "ui", "chat_font_size_default", "number", "Chat font size"),
    lever("Gameplay", "account", "ui", "show_boarding_cinematic", "switch", "Show boarding cinematic"),
    lever("Gameplay", "account", "ui", "flatFleetView", "switch", "Fleet window: flat member list"),
    lever("Gameplay", "account", "ui", "lockModules", "switch", "Lock modules on the ship HUD (F1–F8 slots)"),
    // Combat (the character's own)
    lever("Combat", "character", "ui", "droneAggression", "switch", "Drones: Auto Attack"),
    lever("Combat", "character", "ui", "droneFocusFire", "switch", "Drones: Focus Fire"),
    lever("Combat", "character", "ui", "directionalScannerShowCone", "switch", "D-scan cone shown"),
    choice("Combat", "character", "ui", "pfRouteType", "Autopilot route", ROUTES),
    // Audio (account)
    lever("Audio", "account", "audio", "soundLevel_advancedSettings", "switch", "Advanced Audio Settings"),
    pair("Audio", "audio", "custom_atmosphere", "soundLevel_custom_atmosphere", "slider", "Atmosphere"),
    pair("Audio", "audio", "custom_jumpactivation", "soundLevel_custom_jumpactivation", "slider", "Jump Activation"),
    pair("Audio", "audio", "custom_secondaryinterfaces", "soundLevel_custom_secondaryinterfaces", "slider", "Secondary Interfaces"),
    pair("Audio", "audio", "custom_shipeffects", "soundLevel_custom_shipeffects", "slider", "Ship Effects"),
    pair("Audio", "audio", "custom_shipsounds", "soundLevel_custom_shipsounds", "slider", "Ship Ambience"),
    pair("Audio", "audio", "custom_turrets", "soundLevel_custom_turrets", "slider", "Turret Volume"),
    pair("Audio", "audio", "custom_uiclick", "soundLevel_custom_uiclick", "slider", "UI Click"),
    pair("Audio", "audio", "custom_warningsfx", "soundLevel_custom_warningsfx", "slider", "Warning Sounds"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_advancedSettings", "switch", "Inactive Client Muting"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_master", "switch", "Master"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_music", "switch", "Music"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_turrets", "switch", "Turrets fire"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_shield", "switch", "Shield warning"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_armor", "switch", "Armor warning"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_hull", "switch", "Hull warning"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_shipsound", "switch", "Ship ambience"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_jumpgates", "switch", "Stargates"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_wormholes", "switch", "Wormholes"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_jumping", "switch", "Jumping"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_aura", "switch", "Aura"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_modules", "switch", "Modules"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_explosions", "switch", "Explosions"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_warping", "switch", "Warping"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_locking", "switch", "Locking"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_planets", "switch", "Planets"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_impacts", "switch", "Impacts"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_deployables", "switch", "Deployables"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_boosters", "switch", "Engine / MWD / AB"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_stationint", "switch", "Stations interior"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_stationext", "switch", "Stations exterior"),
    lever("Inactive client muting", "account", "audio", "inactiveSounds_structures", "switch", "Structure ambience"),
    // Camera (account)
    pair("Camera", "ui", "cameraSensitivity", "cameraSensitivitySlider", "signed", "Sensitivity"),
    pair("Camera", "ui", "cameraInertia", "cameraInertiaSlider", "signed", "Inertia"),
    lever("Camera", "account", "ui", "cameraOffset", "signed", "Camera centre (negative = left)"),
    lever("Camera", "account", "ui", "cameraShakeEnabled", "switch", "Camera shake"),
    lever("Camera", "account", "ui", "cameraBobbingEnabled", "switch", "Camera bobbing"),
    lever("Camera", "account", "ui", "invertCameraZoom", "switch", "Invert zoom direction"),
    lever("Camera", "account", "ui", "offsetUIwithCamera", "switch", "Offset interface with camera"),
    lever("Camera", "account", "ui", "cameraDynamicMovement", "switch", "Dynamic camera movement"),
    lever("Camera", "account", "ui", "cameraInvertY", "switch", "Invert Y-axis"),
    // User Interface
    choice("User Interface", "character", "windows", "wndColorThemeID", "Colour theme", THEMES),
    lever("User Interface", "character", "ui", "shiptheme", "switch", "Match theme to active ship"),
    lever("User Interface", "character", "ui", "windowTransparency", "slider", "Window transparency"),
    lever("User Interface", "character", "ui", "windowTransparencyLightMode", "slider", "Light mode transparency"),
    lever("User Interface", "character", "ui", "windowTransparencyNoBlur", "slider", "Transparency while blur is off"),
    lever("User Interface", "character", "ui", "enableWindowBlur", "switch", "Window blur (needs shaders Medium or above)"),
    lever("User Interface", "character", "ui", "window_compact_mode_default", "switch", "Compact mode by default"),
    lever("User Interface", "character", "ui", "only_tint_active_window", "switch", "Only tint the active window's background"),
    lever("User Interface", "character", "ui", "global_font_shadow_enabled", "switch", "Text shadow"),
    lever("User Interface", "character", "ui", "enableInventoryBadging", "switch", "Inventory badging"),
    lever("User Interface", "character", "notifications", "notificationSettingsWidgetEnabled", "switch", "Notifications"),
    lever("User Interface", "character", "ui", "neocomWidth", "number", "Neocom width"),
    lever("User Interface", "account", "ui", "tooltipDelayGeneric", "number", "Tooltip delay (ms)"),
    lever("User Interface", "account", "ui", "stackwndsonshift", "switch", "Only stack windows if Shift is pressed"),
    lever("User Interface", "account", "ui", "useexistinginfownd", "switch", "Try to use the existing info window"),
    choice("User Interface", "account", "ui", "window_margin_mode", "Window margin size", MARGINS),
    choice("User Interface", "account", "ui", "colorBlindMode", "Colour blind mode", COLOR_BLIND),
    // Space visuals (account): the lighter-client switches
    lever("Space visuals", "account", "ui", "turretsEnabled", "switch", "Turrets & launchers"),
    lever("Space visuals", "account", "ui", "effectsEnabled", "switch", "Effects"),
    lever("Space visuals", "account", "ui", "missilesEnabled", "switch", "Missile effects"),
    lever("Space visuals", "account", "ui", "explosionEffectsEnabled", "switch", "Explosions"),
    lever("Space visuals", "account", "ui", "droneModelsEnabled", "switch", "Drone models"),
    lever("Space visuals", "account", "ui", "trailsEnabled", "switch", "Trails"),
    lever("Space visuals", "account", "ui", "gpuParticlesEnabled", "switch", "GPU particles"),
    lever("Space visuals", "account", "ui", "modelSkinsInSpaceEnabled", "switch", "In-space skinning effect"),
    lever("Space visuals", "account", "ui", "UI_ASTEROID_ATMOSPHERICS", "switch", "Asteroid environments"),
    lever("Space visuals", "account", "ui", "UI_ASTEROID_FOG", "switch", "Asteroid fog"),
    lever("Space visuals", "account", "ui", "UI_ASTEROID_GODRAYS", "switch", "Asteroid god rays"),
    lever("Space visuals", "account", "ui", "UI_ASTEROID_PARTICLES", "switch", "Asteroid particles"),
    lever("Space visuals", "account", "ui", "UI_ASTEROID_CLOUDFIELD", "switch", "Asteroid cloud fields"),
    lever("Space visuals", "account", "ui", "NCCgreenscreen", "switch", "Greenscreen portrait background"),
];

/// Keys the simulator never writes, whatever it's asked.
const NEVER: &[&str] = &["defaultTypeWarpToDist"];

/// The value inside EVE's (file time, value) pair, or the value itself.
fn unstamp(v: Value) -> Value {
    match v {
        Value::Tuple(t) if t.len() == 2 && matches!(t[0], Value::Int(n) if n > 100_000_000_000_000_000) => t.into_iter().nth(1).unwrap_or(Value::None),
        v => v,
    }
}

fn file_time() -> i64 {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    (secs + 11_644_473_600) * 10_000_000
}

fn path(section: &str, key: &str) -> Vec<Key> {
    vec![Key::from(section), Key::from(key)]
}

/// A value as the page shows it.
fn to_json(v: &Value) -> serde_json::Value {
    match v {
        Value::None => serde_json::Value::Null,
        Value::Bool(b) => serde_json::json!(b),
        Value::Int(n) => serde_json::json!(n),
        Value::Float(f) => serde_json::json!(f),
        Value::Text(s) => serde_json::json!(s),
        Value::Tuple(items) | Value::List(items) => serde_json::Value::Array(items.iter().map(to_json).collect()),
        Value::Dict(entries) => serde_json::Value::Array(entries.iter().map(|(k, v)| serde_json::json!([to_json(k), to_json(v)])).collect()),
        Value::Other(_) => serde_json::Value::Null,
    }
}

/// The new value for a lever, in the same type EVE already keeps there (a switch stored as a
/// Python bool stays a bool, one stored as 0 / 1 stays a number).
fn typed(lever: &DatLever, old: Option<&Value>, new: &serde_json::Value) -> Result<Value, String> {
    let bad = || format!("{}: {new} isn't a value it takes", lever.label);
    match lever.kind {
        "switch" => {
            let on = new.as_bool().or_else(|| new.as_i64().map(|n| n != 0)).ok_or_else(bad)?;
            Ok(match old {
                Some(Value::Bool(_)) => Value::Bool(on),
                _ => Value::Int(on as i64),
            })
        }
        "number" => {
            let n = new.as_i64().or_else(|| new.as_f64().map(|f| f.round() as i64)).ok_or_else(bad)?;
            if !(0..=100_000).contains(&n) {
                return Err(bad());
            }
            Ok(Value::Int(n))
        }
        "slider" | "signed" => {
            let f = new.as_f64().ok_or_else(bad)?;
            let low = if lever.kind == "slider" { 0.0 } else { -1.0 };
            if !(low..=1.0).contains(&f) {
                return Err(bad());
            }
            Ok(match old {
                Some(Value::Int(_)) if f.fract() == 0.0 => Value::Int(f as i64),
                _ => Value::Float(f),
            })
        }
        "choice" => {
            let s = new.as_str().map(str::to_string).or_else(|| new.as_i64().map(|n| n.to_string())).ok_or_else(bad)?;
            if !lever.choices.iter().any(|(v, _)| *v == s) {
                return Err(bad());
            }
            Ok(match (s.parse::<i64>(), old) {
                (Ok(n), Some(Value::Int(_)) | None) => Value::Int(n),
                (Ok(n), Some(Value::Bool(_))) => Value::Bool(n != 0),
                _ => Value::Text(s),
            })
        }
        _ => Err(bad()),
    }
}

fn find_lever(file: &str, section: &str, key: &str) -> Option<&'static DatLever> {
    DAT_LEVERS.iter().find(|l| l.file == file && l.section == section && l.key == key)
}

// ---- Files ---------------------------------------------------------------------------------

fn profile_dir(profile: &str) -> Result<PathBuf, String> {
    if !crate::profiles::safe_name(profile) {
        return Err(format!("{profile} isn't a profile name"));
    }
    let dir = crate::profiles::root()?.join(format!("settings_{profile}"));
    if !dir.is_dir() {
        return Err(format!("settings_{profile} doesn't exist"));
    }
    Ok(dir)
}

/// The account file (newest if several) and every character file in a profile.
fn dat_files(dir: &Path) -> (Option<(u64, PathBuf)>, Vec<(u64, PathBuf)>) {
    let mut account: Option<(u64, PathBuf, std::time::SystemTime)> = None;
    let mut characters = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        match crate::profiles::settings_file(&name) {
            Some((crate::profiles::Kind::Char, id)) => characters.push((id, entry.path())),
            Some((crate::profiles::Kind::User, id)) => {
                let when = entry.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                if account.as_ref().is_none_or(|a| when > a.2) {
                    account = Some((id, entry.path(), when));
                }
            }
            _ => {}
        }
    }
    characters.sort_by_key(|(id, _)| *id);
    (account.map(|(id, p, _)| (id, p)), characters)
}

fn read_dat(p: &Path) -> Result<blueraw::File, String> {
    blueraw::parse(&std::fs::read(p).map_err(|e| e.to_string())?).map_err(|e| format!("{}: {e}", p.display()))
}

/// Writes a changed file, but only if the lossy reader reads the result (a broken write never
/// reaches EVE).
fn write_dat(p: &Path, f: &blueraw::File) -> Result<(), String> {
    let bytes = f.write();
    crate::blue::read(&bytes).map_err(|e| format!("not written, the result didn't read back: {e}"))?;
    std::fs::write(p, bytes).map_err(|e| e.to_string())
}

/// No client may be using the profile (a running client writes its own copy over ours when it
/// closes). A client whose profile isn't known yet counts as using it.
pub(crate) fn require_closed(profile: &str) -> Result<(), String> {
    let using: Vec<String> = crate::clipboard::open_eve_windows()
        .into_iter()
        .filter(|(_, h)| crate::startline::settings_folder_of_window(*h).is_none_or(|p| p.eq_ignore_ascii_case(profile)))
        .map(|(n, _)| n)
        .collect();
    if using.is_empty() {
        Ok(())
    } else {
        Err(format!("Close the client{} using settings_{profile} first ({}): a running client writes its own settings over these when it closes.", if using.len() == 1 { "" } else { "s" }, using.join(", ")))
    }
}

/// A copy of these files in the app's backups (Tidy lists them), before anything is written.
fn back_up(profile: &str, files: &[&Path]) -> Result<String, String> {
    let root = crate::profiles::root()?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let name = format!("Devils Rage before edit settings_{profile} {stamp}");
    let dir = crate::tidy::backups_dir(&root)?.join(&name);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for f in files {
        if let Some(file_name) = f.file_name() {
            std::fs::copy(f, dir.join(file_name)).map_err(|e| e.to_string())?;
        }
    }
    Ok(name)
}

// ---- Reading -------------------------------------------------------------------------------

/// The client's size in UI units (what EVE's window spots are kept in) and how it opens.
pub(crate) fn client_of(yaml: &str) -> serde_json::Value {
    let mode = crate::setups::device_value(yaml, "WindowMode").and_then(|v| v.parse::<i64>().ok()).unwrap_or(1);
    let block = |key: &str| -> BTreeMap<String, i64> {
        let mut out = BTreeMap::new();
        let mut take = false;
        let mut body = String::new();
        for line in yaml.lines() {
            if line.trim_end() == format!("  {key}:") {
                take = true;
                continue;
            }
            if take {
                if line.starts_with("  -") || line.starts_with("   ") {
                    body.push_str(line.trim());
                    body.push(' ');
                } else {
                    break;
                }
            }
        }
        if let Some(inner) = body.split_once('{').and_then(|(_, r)| r.split_once('}')).map(|(i, _)| i.to_string()) {
            for part in inner.split(',') {
                if let Some((k, v)) = part.split_once(':') {
                    if let Ok(n) = v.trim().parse() {
                        out.insert(k.trim().to_string(), n);
                    }
                }
            }
        }
        out
    };
    let size = if mode == 2 { block("FixedWindowSettings") } else { block("WindowedSettings") };
    let scale = crate::setups::device_value(yaml, "UIScaleWindowed").and_then(|v| v.parse::<f64>().ok()).unwrap_or(1.0);
    let (w, h) = (size.get("width").copied().unwrap_or(1918), size.get("height").copied().unwrap_or(1024));
    serde_json::json!({
        "mode": mode,
        "width": w,
        "height": h,
        "scale": scale,
        "uiWidth": (w as f64 / scale).round() as i64,
        "uiHeight": (h as f64 / scale).round() as i64,
    })
}

fn dict_bools(f: &blueraw::File, section: &str, key: &str) -> BTreeMap<String, bool> {
    let mut out = BTreeMap::new();
    if let Some(Value::Dict(entries)) = f.value_at(&path(section, key)).map(unstamp) {
        for (k, v) in entries {
            if let Value::Text(name) = k {
                out.insert(name, matches!(unstamp(v), Value::Bool(true) | Value::Int(1)));
            }
        }
    }
    out
}

/// A character's windows: name, spot (UI units), the screen it was saved on, open, minimised, locked.
fn windows_of(f: &blueraw::File) -> Vec<serde_json::Value> {
    let open = dict_bools(f, "windows", "openWindows");
    let minimized = dict_bools(f, "windows", "minimizedWindows");
    let locked = dict_bools(f, "windows", "lockedWindows");
    // A window in a stack (stacksWindows: window -> stack) shows inside its stack's window,
    // which is kept under the stack's own name ("1267", "ChatWindowStack").
    let mut stack_of: BTreeMap<String, String> = BTreeMap::new();
    if let Some(Value::Dict(entries)) = f.value_at(&path("windows", "stacksWindows")).map(unstamp) {
        for (k, v) in entries {
            if let (Value::Text(w), Value::Text(st)) = (k, unstamp(v)) {
                stack_of.insert(w, st);
            }
        }
    }
    let mut members: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (w, st) in &stack_of {
        members.entry(st.clone()).or_default().push(w.clone());
    }
    let mut out = Vec::new();
    if let Some(Value::Dict(entries)) = f.value_at(&path("windows", "windowSizesAndPositions_1")).map(unstamp) {
        for (k, v) in entries {
            let Value::Text(name) = k else { continue };
            let nums: Vec<i64> = match unstamp(v) {
                Value::Tuple(t) | Value::List(t) => t.iter().filter_map(|x| if let Value::Int(n) = x { Some(*n) } else { None }).collect(),
                _ => continue,
            };
            if nums.len() < 4 {
                continue;
            }
            out.push(serde_json::json!({
                "name": name,
                "x": nums[0], "y": nums[1], "w": nums[2], "h": nums[3],
                "screenW": nums.get(4), "screenH": nums.get(5),
                "open": open.get(&name).copied().unwrap_or(false),
                "minimized": minimized.get(&name).copied().unwrap_or(false),
                "locked": locked.get(&name).copied().unwrap_or(false),
                "stack": stack_of.get(&name),
                "members": members.get(&name).cloned().unwrap_or_default(),
            }));
        }
    }
    out
}

/// The overview windows' tabs from the account file: window number -> tab names.
fn overview_tabs(f: &blueraw::File) -> Vec<Vec<String>> {
    let mut labels: BTreeMap<i64, String> = BTreeMap::new();
    if let Some(Value::Dict(entries)) = f.value_at(&path("overview", "tabsettings_new")).map(unstamp) {
        for (k, v) in entries {
            let Value::Int(id) = k else { continue };
            if let Value::Dict(fields) = unstamp(v) {
                // The tab's name is kept under a shared key (not a plain text one); without one,
                // the overview preset it shows names it.
                let label = fields
                    .iter()
                    .find_map(|(fk, fv)| match (fk, fv) {
                        (Value::Other(_), Value::Text(t)) if !t.is_empty() => Some(t.clone()),
                        _ => None,
                    })
                    .or_else(|| fields.iter().find_map(|(fk, fv)| match (fk, fv) {
                        (Value::Text(k), Value::Text(t)) if k == "overview" => Some(t.clone()),
                        _ => None,
                    }));
                labels.insert(id, label.unwrap_or_else(|| format!("Tab {id}")));
            }
        }
    }
    let mut out = Vec::new();
    if let Some(Value::List(windows) | Value::Tuple(windows)) = f.value_at(&path("overview", "tabsByWindowInstanceID")).map(unstamp) {
        for w in windows {
            if let Value::List(ids) | Value::Tuple(ids) = unstamp(w) {
                out.push(ids.iter().filter_map(|i| if let Value::Int(n) = i { Some(labels.get(n).cloned().unwrap_or_else(|| format!("Tab {n}"))) } else { None }).collect());
            }
        }
    }
    out
}

/// Everything the page shows for one profile (and one of its characters).
#[tauri::command]
pub async fn sim_read(profile: String, character: Option<u64>) -> Result<serde_json::Value, String> {
    let dir = profile_dir(&profile)?;
    let yaml = std::fs::read_to_string(dir.join("core_public__.yaml")).unwrap_or_default();
    let (account, characters) = dat_files(&dir);
    let account_file = account.as_ref().map(|(_, p)| read_dat(p)).transpose()?;
    let chosen = character.and_then(|id| characters.iter().find(|(c, _)| *c == id)).or_else(|| characters.first());
    let char_file = chosen.map(|(_, p)| read_dat(p)).transpose()?;
    let mut values = serde_json::Map::new();
    for l in DAT_LEVERS {
        let f = if l.file == "account" { account_file.as_ref() } else { char_file.as_ref() };
        let v = f.and_then(|f| f.value_at(&path(l.section, l.key))).map(unstamp);
        values.insert(format!("{}/{}/{}", l.file, l.section, l.key), v.as_ref().map(to_json).unwrap_or(serde_json::Value::Null));
    }
    let distances = char_file.as_ref().map(|f| {
        let first = |key: &str| match f.value_at(&path("ui", key)).map(unstamp) {
            Some(Value::Dict(e)) => e.iter().find(|(k, _)| matches!(k, Value::Int(0))).and_then(|(_, v)| if let Value::Int(n) = unstamp(v.clone()) { Some(n) } else { None }),
            _ => None,
        };
        serde_json::json!({ "orbit": first("defaultTypeOrbitDist"), "keepAtRange": first("defaultTypeKeepAtRangeDist"), "warpTo": first("defaultTypeWarpToDist").unwrap_or(0) })
    });
    let shortcuts: Vec<serde_json::Value> = account_file
        .as_ref()
        .and_then(|f| f.value_at(&path("cmd", "customCmds")).map(unstamp))
        .map(|v| match v {
            Value::Dict(entries) => entries
                .into_iter()
                .filter_map(|(k, v)| {
                    let Value::Text(cmd) = k else { return None };
                    let keys: Option<Vec<i64>> = match unstamp(v) {
                        Value::Tuple(t) | Value::List(t) => Some(t.iter().filter_map(|x| if let Value::Int(n) = x { Some(*n) } else { None }).collect()),
                        _ => None,
                    };
                    Some(serde_json::json!({ "command": cmd, "keys": keys }))
                })
                .collect(),
            _ => Vec::new(),
        })
        .unwrap_or_default();
    Ok(serde_json::json!({
        "profile": profile,
        "client": client_of(&yaml),
        "profileValues": crate::tuning::read_values(&yaml),
        "profileLevers": crate::tuning::LEVERS,
        "levers": DAT_LEVERS,
        "values": values,
        "account": account.map(|(id, _)| id),
        "characters": characters.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        "character": chosen.map(|(id, _)| *id),
        "windows": char_file.as_ref().map(windows_of).unwrap_or_default(),
        "overviews": account_file.as_ref().map(overview_tabs).unwrap_or_default(),
        "distances": distances,
        "shortcuts": shortcuts,
        "inUse": require_closed(&profile).err(),
    }))
}

/// The profiles there are, for the page's picker.
#[tauri::command]
pub async fn sim_profiles() -> Result<Vec<String>, String> {
    let root = crate::profiles::root()?;
    let mut out: Vec<String> = std::fs::read_dir(&root)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|e| e.file_name().to_string_lossy().strip_prefix("settings_").map(str::to_string))
        .filter(|p| crate::profiles::safe_name(p))
        .collect();
    out.sort_by_key(|p| (p.parse::<u32>().unwrap_or(u32::MAX), p.to_lowercase()));
    Ok(out)
}

// ---- Writing -------------------------------------------------------------------------------

/// A window as the page sends it back.
#[derive(Debug, Deserialize)]
pub struct SimWindow {
    pub name: String,
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
    pub open: bool,
}

/// Changes from the page: settings ("file/section/key" -> value), profile-file levers, windows,
/// shortcuts (command -> key codes, null = cleared).
#[derive(Debug, Default, Deserialize)]
pub struct SimChanges {
    #[serde(default)]
    pub values: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub profile_values: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub windows: Vec<SimWindow>,
    #[serde(default)]
    pub shortcuts: BTreeMap<String, Option<Vec<i64>>>,
    /// Screen size the window spots are for (UI units).
    #[serde(default)]
    pub screen: Option<(i64, i64)>,
    /// Orbit / keep-at-range default distances (metres); warp-to is never written.
    #[serde(default)]
    pub orbit: Option<i64>,
    #[serde(default)]
    pub keep_at_range: Option<i64>,
}

/// Shift, Ctrl, Alt.
const MODIFIERS: [i64; 3] = [16, 17, 18];

/// The shortcut list after setting these, with EVE's rule: a key combination belongs to one
/// command, so any other command holding it is cleared (EVE writes those as cleared too).
/// Returns the new list and the commands that lost their key.
pub fn set_shortcuts(current: &[(String, Option<Vec<i64>>)], set: &BTreeMap<String, Option<Vec<i64>>>) -> Result<(Vec<(String, Option<Vec<i64>>)>, Vec<String>), String> {
    for (cmd, keys) in set {
        if let Some(keys) = keys {
            if keys.is_empty() || keys.iter().all(|k| MODIFIERS.contains(k)) {
                return Err(format!("{cmd}: a shortcut needs a key besides Ctrl, Alt and Shift (a bare one takes Ctrl-click locking off Lock Target)."));
            }
            if keys.iter().any(|k| !(1..=254).contains(k)) {
                return Err(format!("{cmd}: that isn't a key"));
            }
        }
    }
    let same = |a: &[i64], b: &[i64]| {
        let (mut a, mut b) = (a.to_vec(), b.to_vec());
        a.sort_unstable();
        b.sort_unstable();
        a == b
    };
    let mut out: Vec<(String, Option<Vec<i64>>)> = current.to_vec();
    let mut cleared = Vec::new();
    for (cmd, keys) in set {
        if let Some(keys) = keys {
            for (other, other_keys) in out.iter_mut() {
                if other != cmd && other_keys.as_deref().is_some_and(|k| same(k, keys)) && !set.contains_key(other) {
                    *other_keys = None;
                    cleared.push(other.clone());
                }
            }
        }
        match out.iter_mut().find(|(c, _)| c == cmd) {
            Some(entry) => entry.1 = keys.clone(),
            None => out.push((cmd.clone(), keys.clone())),
        }
    }
    Ok((out, cleared))
}

fn shortcuts_value(list: &[(String, Option<Vec<i64>>)]) -> Value {
    Value::Dict(list.iter().map(|(c, k)| (Value::Text(c.clone()), k.as_ref().map_or(Value::None, |k| Value::Tuple(k.iter().map(|n| Value::Int(*n)).collect())))).collect())
}

fn put(f: &mut blueraw::File, section: &str, key: &str, v: &Value) -> Result<(), String> {
    if NEVER.contains(&key) {
        return Err(format!("{key} is never written"));
    }
    f.put(&path(section, key), Node::stamped(file_time(), Node::from_value(v)?))
}

/// The first entry (key 0: "everything") of a distance dict set to `metres`.
fn set_first(f: &mut blueraw::File, key: &str, metres: i64) -> Result<(), String> {
    if !(0..=250_000).contains(&metres) {
        return Err(format!("{key}: {metres} m is out of range"));
    }
    let mut entries = match f.value_at(&path("ui", key)).map(unstamp) {
        Some(Value::Dict(e)) => e,
        _ => Vec::new(),
    };
    match entries.iter_mut().find(|(k, _)| matches!(k, Value::Int(0))) {
        Some(e) => e.1 = Value::Int(metres),
        None => entries.push((Value::Int(0), Value::Int(metres))),
    }
    put(f, "ui", key, &Value::Dict(entries))
}

/// Write the page's changes into the profile (its clients closed), backed up first.
#[tauri::command]
pub async fn sim_write(profile: String, character: Option<u64>, changes: SimChanges) -> Result<String, String> {
    let dir = profile_dir(&profile)?;
    require_closed(&profile)?;
    let (account, characters) = dat_files(&dir);
    let char_path = character.and_then(|id| characters.iter().find(|(c, _)| *c == id)).or_else(|| characters.first()).map(|(_, p)| p.clone());
    let yaml_path = dir.join("core_public__.yaml");

    let mut acc = account.as_ref().map(|(_, p)| read_dat(p)).transpose()?;
    let mut chr = char_path.as_ref().map(|p| read_dat(p)).transpose()?;
    let mut yaml = std::fs::read_to_string(&yaml_path).ok();
    let (mut acc_changed, mut chr_changed, mut yaml_changed) = (false, false, false);
    let mut done: Vec<String> = Vec::new();

    for (id, value) in &changes.values {
        let mut parts = id.splitn(3, '/');
        let (Some(file), Some(section), Some(key)) = (parts.next(), parts.next(), parts.next()) else { return Err(format!("{id}?")) };
        let lever = find_lever(file, section, key).ok_or_else(|| format!("{id} isn't a lever the simulator knows"))?;
        let f = if file == "account" { acc.as_mut().ok_or("this profile has no account file yet (log a character in once)")? } else { chr.as_mut().ok_or("this profile has no character file yet (log a character in once)")? };
        let old = f.value_at(&path(section, key)).map(unstamp);
        let new = typed(lever, old.as_ref(), value)?;
        put(f, section, key, &new)?;
        if let Some(also) = lever.also {
            put(f, section, also, &new)?;
        }
        if file == "account" {
            acc_changed = true;
        } else {
            chr_changed = true;
        }
        done.push(lever.label.to_string());
    }

    if !changes.profile_values.is_empty() {
        let text = yaml.as_mut().ok_or("this profile has no core_public__.yaml yet")?;
        let stamp = crate::tuning::file_time_now();
        for (key, value) in &changes.profile_values {
            let lever = crate::tuning::lever(key).ok_or_else(|| format!("{key} isn't a profile lever"))?;
            let shown = crate::tuning::format_value(lever, value).ok_or_else(|| format!("{}: {value} isn't a value it takes", lever.label))?;
            if key == "lodQuality" && shown == "0" {
                return Err("LOD 0 stops EVE from opening: 1 is the lowest.".into());
            }
            *text = crate::tuning::set_value(text, lever, &shown, stamp);
            done.push(lever.label.to_string());
        }
        yaml_changed = true;
    }

    if changes.orbit.is_some() || changes.keep_at_range.is_some() {
        let f = chr.as_mut().ok_or("this profile has no character file yet")?;
        if let Some(m) = changes.orbit {
            set_first(f, "defaultTypeOrbitDist", m)?;
            done.push("default orbit".into());
        }
        if let Some(m) = changes.keep_at_range {
            set_first(f, "defaultTypeKeepAtRangeDist", m)?;
            done.push("default keep at range".into());
        }
        chr_changed = true;
    }

    if !changes.windows.is_empty() {
        let f = chr.as_mut().ok_or("this profile has no character file yet")?;
        let (sw, sh) = changes.screen.ok_or("the screen size the spots are for is missing")?;
        let mut spots = match f.value_at(&path("windows", "windowSizesAndPositions_1")).map(unstamp) {
            Some(Value::Dict(e)) => e,
            _ => Vec::new(),
        };
        let mut open = match f.value_at(&path("windows", "openWindows")).map(unstamp) {
            Some(Value::Dict(e)) => e,
            _ => Vec::new(),
        };
        for w in &changes.windows {
            // Spots are in UI units, the client's pixels divided by its UI scale (up to 2×).
            if w.w < 20 || w.h < 20 || w.x < -w.w || w.y < -w.h || w.x > sw * 2 || w.y > sh * 2 {
                return Err(format!("{}: that spot is off the client", w.name));
            }
            let spot = Value::Tuple([w.x, w.y, w.w, w.h, sw, sh].iter().map(|n| Value::Int(*n)).collect());
            match spots.iter_mut().find(|(k, _)| *k == Value::Text(w.name.clone())) {
                Some(e) => e.1 = spot,
                None => spots.push((Value::Text(w.name.clone()), spot)),
            }
            match open.iter_mut().find(|(k, _)| *k == Value::Text(w.name.clone())) {
                Some(e) => e.1 = Value::Bool(w.open),
                None => open.push((Value::Text(w.name.clone()), Value::Bool(w.open))),
            }
        }
        put(f, "windows", "windowSizesAndPositions_1", &Value::Dict(spots))?;
        put(f, "windows", "openWindows", &Value::Dict(open))?;
        chr_changed = true;
        done.push(format!("{} window{}", changes.windows.len(), if changes.windows.len() == 1 { "" } else { "s" }));
    }

    let mut cleared = Vec::new();
    if !changes.shortcuts.is_empty() {
        let f = acc.as_mut().ok_or("this profile has no account file yet")?;
        let current: Vec<(String, Option<Vec<i64>>)> = match f.value_at(&path("cmd", "customCmds")).map(unstamp) {
            Some(Value::Dict(e)) => e
                .into_iter()
                .filter_map(|(k, v)| {
                    let Value::Text(c) = k else { return None };
                    let keys = match unstamp(v) {
                        Value::Tuple(t) | Value::List(t) => Some(t.iter().filter_map(|x| if let Value::Int(n) = x { Some(*n) } else { None }).collect()),
                        _ => None,
                    };
                    Some((c, keys))
                })
                .collect(),
            _ => Vec::new(),
        };
        let (list, lost) = set_shortcuts(&current, &changes.shortcuts)?;
        put(f, "cmd", "customCmds", &shortcuts_value(&list))?;
        cleared = lost;
        acc_changed = true;
        done.push(format!("{} shortcut{}", changes.shortcuts.len(), if changes.shortcuts.len() == 1 { "" } else { "s" }));
    }

    if done.is_empty() {
        return Err("Nothing changed.".into());
    }
    let mut files: Vec<&Path> = Vec::new();
    if acc_changed {
        files.extend(account.as_ref().map(|(_, p)| p.as_path()));
    }
    if chr_changed {
        files.extend(char_path.as_deref());
    }
    if yaml_changed {
        files.push(&yaml_path);
    }
    let backup = back_up(&profile, &files)?;
    if let (true, Some(f), Some((_, p))) = (acc_changed, acc.as_ref(), account.as_ref()) {
        write_dat(p, f)?;
    }
    if let (true, Some(f), Some(p)) = (chr_changed, chr.as_ref(), char_path.as_ref()) {
        write_dat(p, f)?;
    }
    if let (true, Some(text)) = (yaml_changed, yaml.as_ref()) {
        std::fs::write(&yaml_path, text).map_err(|e| e.to_string())?;
    }
    let mut msg = format!("Written to settings_{profile}: {}. Backup first: “{backup}”.", done.join(", "));
    if !cleared.is_empty() {
        msg.push_str(&format!(" Taken off (their key went to another command): {}.", cleared.join(", ")));
    }
    Ok(msg)
}

// ---- A fresh client --------------------------------------------------------------------------

/// What the EVE launcher writes for a brand-new profile (Test03, 8 Dec), Fullscreen taken out.
const LAUNCHER_YAML: &str = "audio:\n  eveampGain: [1, 0.5]\n  evevoiceGain: [1, 0.9]\n  masterVolume: [1, 0.7]\n  suppressTurret: [1, 0]\n  uiGain: [1, 0.5]\n  useCombatMusic: [1, 1]\n  useOldJukeboxOverride: [1, 0]\n  worldVolume: [1, 0.7]\ndevice:\n  DeviceSettings: [1, null]\n  FixedWindow: [1, 0]\n  FixedWindowSettings: [1, null]\n  FullScreenResolution: [1, null]\n  FullScreenSettings:\n  - 1\n  - {adapter: 0, height: 2160, presentInterval: 1, width: 3840}\n  UIScaleFullscreen: [1, 1.5]\n  UIScaleFullscreenSetAutomatically: [1, true]\n  UIScaleWindowed: [1, 1.0]\n  UIScaleWindowedSetAutomatically: [1, false]\n  WindowMode: [1, 1]\n  WindowedResolution: [1, null]\n  WindowedSettings: [1, null]\n  antiAliasing: [1, 0]\n  aoQuality: [1, 3]\n  brightness: [1, 1.0]\n  charClothSimulation: [1, 1]\n  charTextureQuality: [1, 1]\n  dofEnabled: [1, true]\n  fastCharacterCreation: [1, 0]\n  frameGeneration: [1, false]\n  lodQuality: [1, 3]\n  postProcessingQuality: [1, 2]\n  reflectionQuality: [1, 3]\n  shaderQuality: [1, 3]\n  shadowQuality: [1, 2]\n  textureQuality: [1, 0]\n  upscalingSetting: [1, 1]\n  upscalingTechnique: [1, 0]\n  volumetricQuality: [1, 2]\ngeneric: {}\nui:\n  __migrate_existing_font_size_settings_down_one_size__: [1, true]\n  clientFontSize: [1, 2]\n";

const LAUNCHER_PREFS: &str = "clusterMode=LOCAL\ndebug=0\ndecimal=.\ndigit=,\neulaagreed=0\nhost=0\ninputhost=localhost\nlanguageID=EN\nmachoNet.acceptThreadCount=20\nnewbie=1\nport=26000";

/// The stack's low graphics (settings_2's, LOD 1 and textures Low), and combat music off.
const LOW: &[(&str, &str)] = &[
    ("antiAliasing", "0"), ("aoQuality", "0"), ("charTextureQuality", "2"), ("dofEnabled", "false"), ("fastCharacterCreation", "1"),
    ("lodQuality", "1"), ("postProcessingQuality", "0"), ("reflectionQuality", "0"), ("shaderQuality", "1"), ("shadowQuality", "0"),
    ("textureQuality", "2"), ("volumetricQuality", "0"), ("charClothSimulation", "0"), ("useCombatMusic", "0"),
];

/// The profile file for a fresh client: Window mode at a spot, or a Fixed Window of a size.
pub fn fresh_yaml(fixed: bool, width: i64, height: i64, left: i64, top: i64, ui_scale: f64, low: bool) -> String {
    let stamp = crate::tuning::file_time_now();
    let mut text = LAUNCHER_YAML.replace("[1, ", &format!("[{stamp}, ")).replace("  - 1\n", &format!("  - {stamp}\n"));
    text = if fixed {
        crate::windowfix::set_window_mode(&crate::windowfix::set_block_values(&text, "FixedWindowSettings", &[("adapter", 0), ("width", width), ("height", height), ("presentInterval", 1)], stamp), 2, stamp)
    } else {
        crate::windowfix::set_window_mode(&crate::windowfix::set_block_values(&text, "WindowedSettings", &[("adapter", 0), ("width", width), ("height", height), ("left", left), ("top", top), ("presentInterval", 0), ("showState", 0)], stamp), 1, stamp)
    };
    let scale = format!("{ui_scale}");
    text = text.lines().map(|l| if l.starts_with("  UIScaleWindowed: [") { format!("  UIScaleWindowed: [{stamp}, {scale}]") } else { l.to_string() }).collect::<Vec<_>>().join("\n") + "\n";
    if low {
        for (key, value) in LOW {
            text = text.lines().map(|l| if l.starts_with(&format!("  {key}: [")) { format!("  {key}: [{stamp}, {value}]") } else { l.to_string() }).collect::<Vec<_>>().join("\n") + "\n";
        }
    }
    text
}

/// Make settings_<name> for a fresh client: only the profile file and prefs.ini (EVE writes the
/// account and character files at the first login, from its own defaults).
#[tauri::command]
pub async fn sim_new_profile(name: String, fixed: bool, width: i64, height: i64, left: i64, top: i64, ui_scale: f64, low: bool, ship_names: bool) -> Result<String, String> {
    if !crate::profiles::safe_name(&name) {
        return Err("Profile names are letters, digits, - and _.".into());
    }
    if !(800..=7680).contains(&width) || !(600..=4320).contains(&height) || !(0.5..=3.0).contains(&ui_scale) {
        return Err("That size or UI scale isn't one EVE takes.".into());
    }
    let dir = crate::profiles::root()?.join(format!("settings_{name}"));
    if dir.exists() {
        return Err(format!("settings_{name} already exists."));
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("core_public__.yaml"), fresh_yaml(fixed, width, height, left, top, ui_scale, low)).map_err(|e| e.to_string())?;
    let prefs = if ship_names { format!("bracketsAlwaysShowShipText=1\n{LAUNCHER_PREFS}") } else { LAUNCHER_PREFS.to_string() };
    std::fs::write(dir.join("prefs.ini"), prefs).map_err(|e| e.to_string())?;
    Ok(format!(
        "Made settings_{name}: {} {width}×{height}, UI {ui_scale}{}. Pick it in the EVE launcher (it lists profiles when it starts) and log a character in once: EVE writes its account and character files then.",
        if fixed { "Fixed Window" } else { "Window mode" },
        if low { ", the stack's low graphics" } else { "" }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_belongs_to_one_command() {
        let current = vec![("CmdSendBroadcast_Target".to_string(), Some(vec![66])), ("CmdTagItem_ABCDEFGHI".to_string(), Some(vec![187]))];
        let mut set = BTreeMap::new();
        set.insert("OpenAchievementsWindow".to_string(), Some(vec![66]));
        let (list, cleared) = set_shortcuts(&current, &set).unwrap();
        assert_eq!(cleared, vec!["CmdSendBroadcast_Target".to_string()]);
        assert!(list.contains(&("CmdSendBroadcast_Target".to_string(), None)));
        assert!(list.contains(&("OpenAchievementsWindow".to_string(), Some(vec![66]))));
        // Ctrl-Shift-K and Shift-Ctrl-K are the same combination.
        let current = vec![("CmdGetLocationMenuForNavigation".to_string(), Some(vec![17, 16, 75]))];
        let mut set = BTreeMap::new();
        set.insert("OpenNotepad".to_string(), Some(vec![16, 17, 75]));
        assert_eq!(set_shortcuts(&current, &set).unwrap().1, vec!["CmdGetLocationMenuForNavigation".to_string()]);
    }

    #[test]
    fn no_bare_modifiers() {
        let mut set = BTreeMap::new();
        set.insert("CmdToggleShipSelection".to_string(), Some(vec![17]));
        assert!(set_shortcuts(&[], &set).is_err());
        set.insert("CmdToggleShipSelection".to_string(), Some(vec![17, 16]));
        assert!(set_shortcuts(&[], &set).is_err());
        set.insert("CmdToggleShipSelection".to_string(), None);
        assert!(set_shortcuts(&[], &set).is_ok());
    }

    #[test]
    fn switches_keep_the_type_eve_uses() {
        let l = find_lever("account", "ui", "effectsEnabled").unwrap();
        assert_eq!(typed(l, Some(&Value::Int(1)), &serde_json::json!(false)).unwrap(), Value::Int(0));
        assert_eq!(typed(l, Some(&Value::Bool(true)), &serde_json::json!(false)).unwrap(), Value::Bool(false));
        let t = find_lever("character", "windows", "wndColorThemeID").unwrap();
        assert_eq!(typed(t, None, &serde_json::json!("UI/ColorThemes/Caldari")).unwrap(), Value::Text("UI/ColorThemes/Caldari".into()));
        assert!(typed(t, None, &serde_json::json!("UI/ColorThemes/Nope")).is_err());
        let s = find_lever("account", "ui", "cameraInertia").unwrap();
        assert!(typed(s, None, &serde_json::json!(1.5)).is_err());
    }

    #[test]
    fn warp_to_is_never_a_lever() {
        assert!(DAT_LEVERS.iter().all(|l| !NEVER.contains(&l.key)));
    }

    #[test]
    fn a_fresh_profile_is_never_fullscreen_and_never_lod_0() {
        for fixed in [true, false] {
            for low in [true, false] {
                let y = fresh_yaml(fixed, 1918, 1024, -7, 1056, 0.9, low);
                let mode = crate::setups::device_value(&y, "WindowMode").unwrap();
                assert_eq!(mode, if fixed { "2" } else { "1" });
                assert_ne!(crate::setups::device_value(&y, "lodQuality"), Some("0"));
            }
        }
        let y = fresh_yaml(false, 1918, 1024, -7, 1056, 0.9, true);
        assert!(y.contains("height: 1024, left: -7, presentInterval: 0, showState: 0, top: 1056, width: 1918}"));
        assert_eq!(crate::setups::device_value(&y, "textureQuality"), Some("2"));
        assert_eq!(crate::setups::device_value(&y, "UIScaleWindowed"), Some("0.9"));
        let y = fresh_yaml(true, 3840, 2160, 0, 0, 1.5, false);
        assert!(y.contains("  FixedWindowSettings:\n"));
        assert!(y.contains("height: 2160, presentInterval: 1, width: 3840}"));
    }

    /// Reads a real profile (set DR_SIM_PROFILE to a settings folder) without writing anything.
    #[test]
    #[ignore]
    fn reads_a_real_profile() {
        let Ok(dir) = std::env::var("DR_SIM_PROFILE") else { return };
        let (account, characters) = dat_files(Path::new(&dir));
        let acc = read_dat(&account.unwrap().1).unwrap();
        let chr = read_dat(&characters[0].1).unwrap();
        let windows = windows_of(&chr);
        assert!(!windows.is_empty());
        println!("{} windows, overviews {:?}", windows.len(), overview_tabs(&acc));
        let mut n = 0;
        for l in DAT_LEVERS {
            let f = if l.file == "account" { &acc } else { &chr };
            if f.value_at(&path(l.section, l.key)).is_some() {
                n += 1;
            }
        }
        println!("{n} of {} levers found", DAT_LEVERS.len());
    }
}
