//! 1 Jan 2027: EVE's in-game settings by part. Window layout, overview, shortcuts, neocom… each can be
//! read from one client's files and given to another's without dragging the rest along
//! (claude/settings-writer-levers.md: what's in the files, and how each was tested).
//!
//! Three things use this: a new launch group ("In-game setup from…"), Same setup (keep clients
//! identical) and sharing a setup with the corp. Nothing here touches a file on disk.
//!
//! Never part of anything: the default warp-to distance (0 km, always), channel passwords, module
//! layouts, auto-repeat, bookmarks, market and inventory.

use serde::Serialize;

use crate::blueraw::{Body, File, Key, Node, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum In {
    /// core_user: shared by every character of the account.
    Account,
    /// core_char: that character's own.
    Character,
}

enum Pick {
    All(&'static str),
    Key(&'static str, &'static str),
    Starts(&'static str, &'static str),
}
use Pick::{All, Key as One, Starts};

pub struct Part {
    pub id: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub file: In,
    /// Ticked when the page opens.
    pub usual: bool,
    /// May go to other people: nothing in it says who you are, who you talk to or where you live.
    pub share: bool,
    picks: &'static [Pick],
    not: &'static [&'static str],
}

pub const PARTS: &[Part] = &[
    Part { id: "windows", label: "Window layout", hint: "Every window's spot and size, which are open, stacked, locked and compact", file: In::Character, usual: true, share: true,
        picks: &[All("windows"), Starts("ui", "damageMessages_config"), Starts("ui", "generalMessages_config"), One("ui", "fightersDetachedPosition"), One("notifications", "notification_badge_offset"), All("dockPanels")],
        not: &["wndColorThemeID", "shiptheme", "baseColorTemp", "hiliteColorTemp", "OmegaUpsellWindow"] },
    Part { id: "overview", label: "Overview", hint: "Presets, tabs and windows, columns, colours, tags and blinking", file: In::Account, usual: true, share: true,
        picks: &[All("overview"), One("ui", "overviewProfileName"), One("ui", "overviewProfileNameInExport"), One("ui", "shiplabels"), Starts("tabgroups", "overviewTabs")],
        not: &["restoreData", "presetHistoryKeys", "overviewProfilePresets_notSaved", "tabsettings"] },
    Part { id: "columns", label: "Overview column widths", hint: "And the sorting of each tab", file: In::Character, usual: true, share: true,
        picks: &[One("ui", "SortHeadersSizes"), One("ui", "SortHeadersSettings2")], not: &[] },
    Part { id: "keys", label: "Shortcuts", hint: "Every key you changed from EVE's own", file: In::Account, usual: true, share: true, picks: &[One("cmd", "customCmds")], not: &[] },
    Part { id: "neocom", label: "Neocom", hint: "Its buttons, their order and its width", file: In::Character, usual: true, share: true, picks: &[One("ui", "neocomButtonRawData"), One("ui", "neocomWidth")], not: &[] },
    Part { id: "panels", label: "Info panels", hint: "The panels at the top left, in space, docked and on the map", file: In::Character, usual: true, share: true, picks: &[Starts("ui", "InfoPanelModes_")], not: &[] },
    Part { id: "theme", label: "Colours and transparency", hint: "The colour theme, window transparency and blur", file: In::Character, usual: true, share: true,
        picks: &[One("windows", "wndColorThemeID"), One("ui", "shiptheme"), Starts("ui", "windowTransparency"), One("ui", "enableWindowBlur"), One("ui", "only_tint_active_window"), One("ui", "global_font_shadow_enabled"), One("ui", "window_compact_mode_default")],
        not: &[] },
    Part { id: "themes", label: "Your own colour themes", hint: "The themes made in EVE's settings", file: In::Account, usual: true, share: true, picks: &[One("ui", "custom_color_themes")], not: &[] },
    Part { id: "drones", label: "Drone settings", hint: "Auto attack, focus fire and the drone window's view", file: In::Character, usual: true, share: true, picks: &[One("ui", "droneAggression"), One("ui", "droneFocusFire"), One("ui", "dronesViewMode")], not: &[] },
    Part { id: "distances", label: "Default orbit and range", hint: "Orbit and keep at range. Warp to stays 0 km.", file: In::Character, usual: false, share: false, picks: &[One("ui", "defaultTypeOrbitDist"), One("ui", "defaultTypeKeepAtRangeDist")], not: &["defaultTypeWarpToDist"] },
    Part { id: "dscan", label: "D-scan and probes", hint: "Range, angle, cone, filters and your own probe formations", file: In::Account, usual: true, share: true,
        picks: &[One("ui", "dir_scanrange"), One("ui", "scan_angleSlider"), One("ui", "scannerShowAnomalies"), One("ui", "scanner_presetInUse"), One("ui", "scanner_rangeEditMode"), Starts("ui", "probescanning.")], not: &[] },
    Part { id: "scanwindow", label: "D-scan window", hint: "Its mode, and whether the cone shows", file: In::Character, usual: true, share: true, picks: &[Starts("ui", "directionalScan")], not: &[] },
    Part { id: "fleet", label: "Fleet and broadcasts", hint: "Which broadcasts you hear, their colours, and the flat member list", file: In::Account, usual: true, share: true,
        picks: &[Starts("ui", "listenBroadcast_"), Starts("ui", "fleet_broadcastcolor_"), One("ui", "fleetBroadcastScope"), One("ui", "flatFleetView"), One("ui", "fleetHistoryFilter")], not: &[] },
    Part { id: "combat", label: "Combat messages", hint: "Damage numbers and which messages show", file: In::Account, usual: true, share: true,
        picks: &[Starts("ui", "damageMessages"), One("ui", "dmgnotifictions_fontsize"), Starts("ui", "energyWarfare"), Starts("ui", "remoteAssistance"), One("notifications", "shieldThreshold"), One("notifications", "armourThreshold")], not: &[] },
    Part { id: "sound", label: "Sound mix", hint: "The advanced levels, and what's muted on a client that isn't in front", file: In::Account, usual: true, share: true, picks: &[All("audio")], not: &[] },
    Part { id: "visuals", label: "Space visuals", hint: "Turrets, effects, missiles, trails, drones, asteroid fog", file: In::Account, usual: true, share: true,
        picks: &[One("ui", "turretsEnabled"), One("ui", "effectsEnabled"), One("ui", "disabledGuids"), One("ui", "missilesEnabled"), One("ui", "explosionEffectsEnabled"), One("ui", "droneModelsEnabled"), One("ui", "trailsEnabled"), One("ui", "gpuParticlesEnabled"), One("ui", "modelSkinsInSpaceEnabled"), Starts("ui", "UI_ASTEROID_")],
        not: &[] },
    Part { id: "camera", label: "Camera", hint: "Speed, inertia, shake and zoom", file: In::Account, usual: true, share: true,
        picks: &[Starts("ui", "camera"), One("ui", "invertCameraZoom"), One("ui", "offsetUIwithCamera"), One("ui", "advancedCamera")], not: &[] },
    Part { id: "behaviour", label: "Window behaviour and tooltips", hint: "Stacking on Shift, margins, tooltips, locked module buttons, bracket lists", file: In::Account, usual: true, share: true,
        picks: &[One("ui", "stackwndsonshift"), One("ui", "window_margin_mode"), One("ui", "useexistinginfownd"), One("ui", "lockModules"), One("ui", "bracketmenu_docked"), One("ui", "bracketmenu_floating"), Starts("ui", "tooltipDelay"), One("ui", "actionmenuBtn"), One("ui", "actionMenuExpandTime"), One("ui", "autoTargetBack"), One("ui", "targetOrigin"), One("ui", "shipuialigntop")],
        not: &[] },
    Part { id: "chat", label: "Chat look", hint: "Text size, timestamps and the member list. Not your channels.", file: In::Account, usual: true, share: true,
        picks: &[One("ui", "timestampchat"), One("ui", "chat_font_size_default"), One("ui", "chat_message_mode_default"), One("ui", "chat_compact_member_entries"), One("ui", "chat_light_background_default"), One("ui", "chat_show_member_list_default"), One("ui", "logchat"), One("ui", "logmessageamount"), One("ui", "dblClickUser")],
        not: &[] },
    Part { id: "answers", label: "“Don't ask again” answers", hint: "The questions EVE no longer asks: quit, strip ship, jump into a structure…", file: In::Account, usual: true, share: false, picks: &[All("suppress")], not: &[] },
    Part { id: "map", label: "Map and route", hint: "Shortest or safest route, and the map's colours", file: In::Character, usual: true, share: true, picks: &[One("ui", "pfRouteType"), Starts("ui", "mapview2_")], not: &[] },
    Part { id: "channels", label: "Open chat channels", hint: "Which channels this character has open. Never any password.", file: In::Character, usual: false, share: false, picks: &[One("ui", "chatchannels")], not: &[] },
];

/// Never written by a part, whatever it says.
const NEVER: &[&str] = &["defaultTypeWarpToDist", "slotOrder", "autorepeat"];

pub fn part(id: &str) -> Option<&'static Part> {
    PARTS.iter().find(|p| p.id == id)
}

impl Part {
    fn sections(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = self.picks.iter().map(|p| match p { All(s) | One(s, _) | Starts(s, _) => *s }).collect();
        out.dedup();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether this entry of this section is the part's.
    pub fn owns(&self, section: &str, key: &Value) -> bool {
        // Only windows and the overview have other kinds of keys, and there everything is one dict deeper.
        let Value::Text(key) = key else { return false };
        if NEVER.contains(&key.as_str()) || key.ends_with("Password") || self.not.contains(&key.as_str()) || (section == "windows" && key.starts_with("__")) {
            return false;
        }
        self.picks.iter().any(|p| match p {
            All(s) => *s == section,
            One(s, k) => *s == section && k == key,
            Starts(s, k) => *s == section && key.starts_with(k),
        })
    }
}

/// `(file time, value)` → value.
fn bare(v: Value) -> Value {
    match v {
        Value::Tuple(mut t) if t.len() == 2 && matches!(t[0], Value::Int(n) if n > 100_000_000_000_000_000) => t.pop().expect("two"),
        v => v,
    }
}

/// The client size (in EVE's own units) most of a character's windows were placed at.
pub fn size_of(file: &File) -> Option<(i64, i64)> {
    let Value::Dict(spots) = bare(file.value_at(&["windows".into(), "windowSizesAndPositions_1".into()])?) else { return None };
    let open = match file.value_at(&["windows".into(), "openWindows".into()]).map(bare) {
        Some(Value::Dict(o)) => o,
        _ => vec![],
    };
    let mut count: std::collections::HashMap<(i64, i64), usize> = Default::default();
    for (name, spot) in &spots {
        let Value::Tuple(s) = bare(spot.clone()) else { continue };
        if let (Some(Value::Int(w)), Some(Value::Int(h))) = (s.get(4), s.get(5)) {
            // Open windows say more than one closed years ago.
            let weight = if open.iter().any(|(n, o)| n == name && bare(o.clone()) == Value::Bool(true)) { 50 } else { 1 };
            *count.entry((*w, *h)).or_default() += weight;
        }
    }
    count.into_iter().max_by_key(|(size, n)| (*n, *size)).map(|(size, _)| size)
}

/// Window spots from a client of one size, for a client of another: everything keeps its share of
/// the screen (so what sat side by side still does).
fn fitted(spots: &mut Node, to: (i64, i64)) {
    each_entry(spots, &mut |_, spot| {
        let plain = bare(spot.value(&Default::default()));
        let Value::Tuple(s) = &plain else { return };
        let num = |i: usize| match s.get(i) {
            Some(Value::Int(n)) => Some(*n as f64),
            Some(Value::Float(f)) => Some(*f),
            _ => None,
        };
        let (Some(x), Some(y), Some(w), Some(h), Some(cw), Some(ch)) = (num(0), num(1), num(2), num(3), num(4), num(5)) else { return };
        if s.len() != 6 || cw < 1.0 || ch < 1.0 {
            return;
        }
        let (kx, ky) = (to.0 as f64 / cw, to.1 as f64 / ch);
        // Edges, not sizes: neighbours stay neighbours after rounding.
        let (l, t, r, b) = ((x * kx).round(), (y * ky).round(), ((x + w) * kx).round(), ((y + h) * ky).round());
        let new = Value::Tuple([l, t, r - l, b - t, to.0 as f64, to.1 as f64].iter().map(|n| Value::Int(*n as i64)).collect());
        if let Ok(new) = Node::from_value(&new) {
            match spot.stamped_value_mut() {
                Some(v) if matches!(v.value(&Default::default()), Value::Tuple(_)) => *v = new,
                _ => *spot = new,
            }
        }
    });
}

/// Every entry of a (stamped or bare) dict node.
fn each_entry(dict: &mut Node, f: &mut dyn FnMut(&Value, &mut Node)) {
    let dict = if dict.stamped_value_mut().is_some() { dict.stamped_value_mut().expect("checked") } else { dict };
    if let Body::Dict(entries) = &mut dict.body {
        for (v, k) in entries {
            f(&k.value(&Default::default()), v);
        }
    }
}

fn keep_entries(dict: &mut Node, keep: &dyn Fn(&Value, &Value) -> bool) -> usize {
    let dict = if dict.stamped_value_mut().is_some() { dict.stamped_value_mut().expect("checked") } else { dict };
    let Body::Dict(entries) = &mut dict.body else { return 0 };
    let n = entries.len();
    entries.retain(|(v, k)| keep(&k.value(&Default::default()), &v.value(&Default::default())));
    let kept = entries.len();
    dict.set_dict_size(kept);
    n - kept
}

/// A shortcut that is only Shift, Ctrl or Alt takes them off EVE's own "hold Ctrl and click" commands.
fn bare_modifier(keys: &Value) -> bool {
    matches!(bare(keys.clone()), Value::Tuple(k) | Value::List(k) if !k.is_empty() && k.iter().all(|n| matches!(n, Value::Int(16..=18))))
}

/// A part's entries, ready to put into another file: (section, key, value).
pub type Taken = Vec<(&'static str, Node, Node)>;

/// Read a part. `fit`: make the window layout for a client of this size.
pub fn take(from: &File, part: &Part, fit: Option<(i64, i64)>) -> Taken {
    let mut out = Taken::new();
    for section in part.sections() {
        for (key, mut value) in from.take_many(section, &|k| part.owns(section, k)) {
            let Value::Text(name) = key.value(&Default::default()) else { continue };
            match (part.id, name.as_str()) {
                ("keys", "customCmds") => {
                    keep_entries(&mut value, &|_, keys| !bare_modifier(keys));
                }
                ("windows", "windowSizesAndPositions_1") => {
                    if let Some(size) = fit {
                        fitted(&mut value, size);
                    }
                }
                _ => {}
            }
            out.push((section, key, value));
        }
    }
    out
}

/// Give a file this part: afterwards it's the same as where it came from, also where that was left
/// at EVE's own default.
pub fn put(into: &mut File, part: &Part, taken: &Taken) -> Result<(), String> {
    for section in part.sections() {
        let new: Vec<(Node, Node)> = taken.iter().filter(|(s, k, _)| *s == section && part.owns(section, &k.value(&Default::default()))).map(|(_, k, v)| (k.clone(), v.clone())).collect();
        into.set_many(section, &|k| part.owns(section, k), new)?;
    }
    Ok(())
}

/// What a part holds, in a form two files can be compared by: no times, no order in dicts.
pub fn plain(taken: &Taken) -> Value {
    fn tidy(v: Value) -> Value {
        match bare(v) {
            Value::Dict(mut e) => {
                e = e.into_iter().map(|(k, v)| (k, tidy(v))).collect();
                e.sort_by_cached_key(|(k, _)| format!("{k:?}"));
                Value::Dict(e)
            }
            Value::Tuple(t) => Value::Tuple(t.into_iter().map(tidy).collect()),
            Value::List(t) => Value::List(t.into_iter().map(tidy).collect()),
            v => v,
        }
    }
    let none = Default::default();
    tidy(Value::Dict(taken.iter().map(|(s, k, v)| (Value::Tuple(vec![Value::Text(s.to_string()), k.value(&none)]), v.value(&none))).collect()))
}

/// How many of a part's settings differ between two files (0: the same).
pub fn differs(part: &Part, a: &Taken, b: &Taken) -> usize {
    let (Value::Dict(a), Value::Dict(b)) = (plain(a), plain(b)) else { return 0 };
    // EVE rewrites these by itself while you play; they say nothing about the setup.
    let noise = |k: &Value| matches!(k, Value::Tuple(t) if matches!(t.get(1), Some(Value::Text(n)) if ["preferredIdxInStack3", "overviewTabs", "scanner_presetInUse", "activeOverviewPreset"].contains(&n.as_str())));
    let _ = part;
    let same = a.iter().filter(|(k, v)| !noise(k) && b.iter().any(|(k2, v2)| k == k2 && v == v2)).count();
    let count = |x: &[(Value, Value)]| x.iter().filter(|(k, _)| !noise(k)).count();
    count(&a).max(count(&b)) - same
}

// ------------------------------------------------------------------ for other people

/// Window names anyone has. Left out: chat channels, folders, info windows of things you looked at.
fn anyones_window(name: &str) -> bool {
    !name.starts_with("chatchannel_") && name.len() < 60 && !name.chars().any(|c| c.is_control()) && {
        // "overview_3" and a stack's number ("1008") yes, "InventoryStation_1041234567890" no.
        let digits = name.chars().filter(|c| c.is_ascii_digit()).count();
        digits <= 2 || (digits <= 6 && digits == name.len())
    }
}

/// A part made ready to share: nothing that says who you are, who you talk to or what you own.
pub fn for_others(part: &Part, taken: Taken) -> Option<Taken> {
    if !part.share {
        return None;
    }
    let keep = |key: &Value, value: &Value| match key {
        Value::Text(name) => anyones_window(name) && !matches!(bare(value.clone()), Value::Text(t) if !anyones_window(&t)),
        _ => false,
    };
    let mut out = taken;
    for (section, key, value) in &mut out {
        let Value::Text(name) = key.value(&Default::default()) else { continue };
        if *section == "windows" && name != "wndColorThemeID" && matches!(bare(value.value(&Default::default())), Value::Dict(_)) {
            keep_entries(value, &keep);
            // Which tab of a stack was where: a dict per stack, by window.
            each_entry(value, &mut |_, inner| {
                keep_entries(inner, &|k, _| matches!(k, Value::Text(n) if anyones_window(n)));
            });
        }
        if *section == "ui" && name == "probescanning.customFormations" {
            // The formation you were dragging about last.
            keep_entries(value, &|k, _| !matches!(k, Value::Int(n) if *n < 0));
        }
    }
    // The name of somebody's overview is theirs.
    out.retain(|(_, k, _)| !matches!(k.value(&Default::default()), Value::Text(n) if n == "overviewProfileNameInExport"));
    Some(out)
}

/// Objects EVE may be handed by somebody else's setup. EVE builds whatever a settings file names, so
/// a file from another person may only hold plain values and these two.
const KNOWN_OBJECTS: &[&str] = &["utillib.KeyVal", "__builtin__.set"];

fn harmless(node: &Node) -> bool {
    match node.op & 0x3f {
        // Names of Python things.
        0x02 => node.text_lossy().is_some_and(|t| KNOWN_OBJECTS.contains(&t.as_str())),
        0x01 | 0x03..=0x0b | 0x0e..=0x16 | 0x1f | 0x20 | 0x24..=0x29 | 0x2c | 0x2e | 0x2f => kids(node).iter().all(|n| harmless(n)),
        0x17 => match &node.body {
            // (its name, what's in it): the name must be one of ours.
            Body::Items(two) => two.first().is_some_and(|n| n.text_lossy().is_some_and(|t| KNOWN_OBJECTS.contains(&t.as_str()))) && two.iter().skip(1).all(harmless),
            _ => false,
        },
        0x22 | 0x23 => kids(node).iter().all(|n| harmless(n)),
        _ => false,
    }
}

fn kids(node: &Node) -> Vec<&Node> {
    match &node.body {
        Body::Raw(_) => vec![],
        Body::Items(i) => i.iter().collect(),
        Body::Dict(e) => e.iter().flat_map(|(v, k)| [v, k]).collect(),
        Body::Ext(a, b) => a.iter().chain(b).collect(),
    }
}

/// Parts as a small settings file, to keep or send.
pub fn pack(parts: &[(&'static Part, Taken)]) -> Result<Vec<u8>, String> {
    let mut file = File::empty();
    for (part, taken) in parts {
        put(&mut file, part, taken)?;
    }
    let bytes = file.write();
    crate::blueraw::parse(&bytes)?;
    Ok(bytes)
}

/// A small settings file somebody sent: only parts that may be shared, cleaned again here, and only
/// plain values.
pub fn unpack(bytes: &[u8], of: In) -> Result<Vec<(&'static Part, Taken)>, String> {
    if bytes.len() > 4_000_000 {
        return Err("too big to be a setup".into());
    }
    let file = crate::blueraw::parse(bytes)?;
    let mut out = Vec::new();
    for part in PARTS.iter().filter(|p| p.file == of && p.share) {
        let Some(taken) = for_others(part, take(&file, part, None)) else { continue };
        if taken.is_empty() {
            continue;
        }
        if !taken.iter().all(|(_, k, v)| harmless(k) && harmless(v)) {
            return Err(format!("{}: this setup holds something that isn't a setting. It wasn't opened.", part.label));
        }
        out.push((part, taken));
    }
    Ok(out)
}

/// Whether the default warp-to distance is what it was.
pub fn warp_to(file: &File) -> Option<Value> {
    file.value_at(&["ui".into(), Key::Text("defaultTypeWarpToDist".into())]).map(bare)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAMP: i64 = 134_394_328_018_117_906;

    fn t(s: &str) -> Value {
        Value::Text(s.into())
    }

    fn dict(entries: Vec<(&str, Value)>) -> Value {
        Value::Dict(entries.into_iter().map(|(k, v)| (t(k), v)).collect())
    }

    fn file(sections: Vec<(&str, Vec<(&str, Value)>)>) -> File {
        let mut f = File::empty();
        for (section, entries) in sections {
            let new = entries.into_iter().map(|(k, v)| (Node::from_value(&t(k)).unwrap(), Node::stamped(STAMP, Node::from_value(&v).unwrap()))).collect();
            f.set_many(section, &|_| false, new).unwrap();
        }
        // As EVE would read it.
        crate::blue::read(&f.write()).unwrap();
        f
    }

    fn spot(n: [i64; 6]) -> Value {
        Value::Tuple(n.iter().map(|n| Value::Int(*n)).collect())
    }

    fn a_character() -> File {
        file(vec![
            ("windows", vec![
                ("windowSizesAndPositions_1", dict(vec![("overview", spot([1600, 0, 318, 1024, 1918, 1024])), ("fleetwindow", spot([0, 500, 300, 524, 1918, 1024])), ("chatchannel_private_abc", spot([1, 2, 3, 4, 1918, 1024])), ("InventoryStation_1041234567890", spot([1, 2, 3, 4, 1918, 1024]))])),
                ("openWindows", dict(vec![("overview", Value::Bool(true)), ("fleetwindow", Value::Bool(true)), ("chatchannel_private_abc", Value::Bool(true))])),
                ("preferredIdxInStack3", dict(vec![("1008", dict(vec![("chatchannel_private_abc", Value::Int(0)), ("market", Value::Int(1))]))])),
                ("__version__", Value::Int(1)),
                ("wndColorThemeID", t("UI/ColorThemes/Amarr")),
            ]),
            ("ui", vec![
                ("defaultTypeWarpToDist", Value::Dict(vec![(Value::Int(0), Value::Int(30_000))])),
                ("defaultTypeOrbitDist", Value::Dict(vec![(Value::Int(0), Value::Int(25_000))])),
                ("bookmarkSubfolderDefaultFolder", Value::Int(5_804_562)),
                ("neocomWidth", Value::Int(48)),
            ]),
        ])
    }

    #[test]
    fn a_part_goes_over_and_nothing_else_does() {
        let from = a_character();
        let mut to = file(vec![("windows", vec![("wndColorThemeID", t("UI/ColorThemes/Minmatar")), ("lockedWindows", dict(vec![("overview", Value::Bool(true))]))]), ("ui", vec![("defaultTypeWarpToDist", Value::Dict(vec![(Value::Int(0), Value::Int(0))])), ("neocomWidth", Value::Int(32))]), ("autorepeat", vec![("1", Value::Int(1000))])]);
        let part = part("windows").unwrap();
        put(&mut to, part, &take(&from, part, None)).unwrap();
        let back = crate::blueraw::parse(&to.write()).unwrap();
        assert_eq!(differs(part, &take(&from, part, None), &take(&back, part, None)), 0);
        // What the other one had and this one doesn't is gone: the same, not a mix.
        assert!(back.value_at(&["windows".into(), "lockedWindows".into()]).is_none());
        // Its own colours, neocom, warp-to and auto-repeat stay.
        let at = |s: &str, k: &str| back.value_at(&[s.into(), k.into()]).map(bare);
        assert_eq!(at("windows", "wndColorThemeID"), Some(t("UI/ColorThemes/Minmatar")));
        assert_eq!(at("ui", "neocomWidth"), Some(Value::Int(32)));
        assert_eq!(warp_to(&back), Some(Value::Dict(vec![(Value::Int(0), Value::Int(0))])));
        assert_eq!(at("autorepeat", "1"), Some(Value::Int(1000)));
        assert!(back.value_at(&["windows".into(), "__version__".into()]).is_none());
    }

    #[test]
    fn warp_to_is_in_no_part() {
        for p in PARTS {
            for section in ["ui", "windows", "suppress", "cmd"] {
                assert!(!p.owns(section, &t("defaultTypeWarpToDist")), "{}", p.id);
                assert!(!p.owns(section, &t("player_abcPassword")), "{}", p.id);
            }
            assert!(!p.owns("ui", &t("slotOrder")) && !p.owns("ui", &t("chatPlayerChannelsJoined")), "{}", p.id);
        }
        let ids: std::collections::BTreeSet<_> = PARTS.iter().map(|p| p.id).collect();
        assert_eq!(ids.len(), PARTS.len());
    }

    #[test]
    fn every_setting_is_in_one_part_only() {
        for (section, key) in [("windows", "openWindows"), ("windows", "wndColorThemeID"), ("ui", "windowTransparency"), ("ui", "damageMessagesShowWeapon"), ("ui", "damageMessages_config"), ("tabgroups", "overviewTabs_names"), ("ui", "cameraShakeEnabled"), ("ui", "directionalScannerMode"), ("ui", "shiptheme")] {
            for of in [In::Account, In::Character] {
                let owners: Vec<&str> = PARTS.iter().filter(|p| p.file == of && p.owns(section, &t(key))).map(|p| p.id).collect();
                assert!(owners.len() <= 1, "{section}.{key}: {owners:?}");
            }
        }
    }

    #[test]
    fn a_layout_fits_another_size_edge_to_edge() {
        let from = a_character();
        let part = part("windows").unwrap();
        let taken = take(&from, part, Some((3840, 2160)));
        let mut to = File::empty();
        put(&mut to, part, &taken).unwrap();
        let Some(Value::Dict(spots)) = to.value_at(&["windows".into(), "windowSizesAndPositions_1".into()]).map(bare) else { panic!() };
        let of = |n: &str| spots.iter().find(|(k, _)| *k == t(n)).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(of("overview"), spot([3203, 0, 637, 2160, 3840, 2160]));
        assert_eq!(size_of(&to), Some((3840, 2160)));
        assert_eq!(size_of(&from), Some((1918, 1024)));
    }

    #[test]
    fn shortcuts_of_only_ctrl_stay_home() {
        let from = file(vec![("cmd", vec![("customCmds", dict(vec![("CmdA", Value::Tuple(vec![Value::Int(17)])), ("CmdB", Value::Tuple(vec![Value::Int(17), Value::Int(75)])), ("CmdC", Value::None)]))])]);
        let p = part("keys").unwrap();
        let mut to = File::empty();
        put(&mut to, p, &take(&from, p, None)).unwrap();
        let Some(Value::Dict(keys)) = to.value_at(&["cmd".into(), "customCmds".into()]).map(bare) else { panic!() };
        assert_eq!(keys.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>(), vec![t("CmdB"), t("CmdC")]);
    }

    #[test]
    fn what_is_shared_says_nothing_about_you() {
        let from = a_character();
        let windows = part("windows").unwrap();
        let shared = for_others(windows, take(&from, windows, None)).unwrap();
        let bytes = pack(&[(windows, shared)]).unwrap();
        let text = String::from_utf8_lossy(&bytes).to_string();
        assert!(text.contains("overview") && text.contains("fleetwindow") && text.contains("market"));
        for no in ["chatchannel_private", "1041234567890", "bookmark"] {
            assert!(!text.contains(no), "{no}");
        }
        assert!(for_others(part("channels").unwrap(), vec![]).is_none());
        assert!(for_others(part("distances").unwrap(), vec![]).is_none());
        let back = unpack(&bytes, In::Character).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].0.id, "windows");
    }

    /// EVE makes whatever object a settings file names: nobody else's file may name one.
    #[test]
    fn a_setup_cannot_bring_code() {
        let evil = |name: &str| {
            let call = Node { op: 0x22, head: vec![], body: Body::Ext(vec![Node { op: 0x2c, head: vec![], body: Body::Items(vec![Node { op: 0x02, head: vec![name.len() as u8], body: Body::Raw(name.as_bytes().to_vec()), slot: None }, Node::from_value(&Value::Tuple(vec![t("x")])).unwrap()]), slot: None }], vec![]), slot: None };
            let mut f = File::empty();
            f.set_many("ui", &|_| false, vec![(Node::from_value(&t("neocomButtonRawData")).unwrap(), Node::stamped(STAMP, call))]).unwrap();
            f.write()
        };
        assert!(unpack(&evil("os.system"), In::Character).is_err());
        assert!(unpack(&evil("__builtin__.eval"), In::Character).is_err());
        assert!(unpack(&evil("__builtin__.set"), In::Character).is_ok());
        assert!(unpack(b"nonsense", In::Character).is_err());
    }
}
