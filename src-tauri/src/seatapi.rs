//! 7 Dec (Tsa: "We should be able to use the app to access and do the stuff for SeAT"): the
//! Devils app's own key for SeAT. Made once, by the app, while it's signed in to SeAT (the key's
//! hash is all SeAT keeps; revoke it there or forget it here). With it the app reads and changes
//! Your accounts on SeAT without SeAT's page open and without a session that expires.
//!
//! Kept in the Devils app's settings (`seat-app-key.json`), never in a save file, never in
//! Peepshow (Peepshow sends nothing off the PC). What goes up is the allowlist in youraccounts.rs:
//! launch groups, which characters are on which account, Omega and PLEX; never spy characters or
//! EVE login names.

use tauri::AppHandle;

const FILE: &str = "seat-app-key.json";

fn path(app: &AppHandle) -> Option<std::path::PathBuf> {
    crate::shared::app_config(app, FILE)
}

/// The key, when the app has one.
pub fn key(app: &AppHandle) -> Option<String> {
    let text = std::fs::read_to_string(path(app)?).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v["key"].as_str().filter(|k| k.starts_with("drk_")).map(str::to_string)
}

pub fn forget(app: &AppHandle) {
    if let Some(p) = path(app) {
        let _ = std::fs::remove_file(p);
    }
}

/// Make a key (the app's SeAT sign-in) when there's none. Only the Devils app.
pub async fn ensure_key(app: &AppHandle) -> Result<String, String> {
    if crate::clienttools::on() {
        return Err("Peepshow doesn't talk to SeAT".into());
    }
    if let Some(k) = key(app) {
        return Ok(k);
    }
    let (cookies, xsrf) = crate::launch::seat_write_session(app).await?;
    let name = format!("Devils app on {}", std::env::var("COMPUTERNAME").unwrap_or_else(|_| "this PC".into()));
    let response = crate::http_client()
        .post(format!("{}/devilsrage/app-keys", crate::SEAT_URL))
        .header("Accept", "application/json")
        .header("Cookie", cookies)
        .header("X-XSRF-TOKEN", xsrf)
        .header("X-Requested-With", "XMLHttpRequest")
        .json(&serde_json::json!({ "name": name }))
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("SeAT didn't make a key ({})", response.status()));
    }
    let body: serde_json::Value = response.json().await.map_err(|e| e.to_string())?;
    let k = body["key"].as_str().filter(|k| k.starts_with("drk_")).ok_or("SeAT sent no key")?.to_string();
    let p = path(app).ok_or("no settings folder")?;
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(&p, serde_json::to_vec_pretty(&serde_json::json!({ "key": k, "made_at": crate::youraccounts::now(), "name": name })).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    log::info!("SeAT: the app has its own key now ({name})");
    Ok(k)
}

fn url(rest: &str) -> String {
    format!("{}/devilsrage/app/{rest}", crate::SEAT_URL)
}

/// A key SeAT no longer knows is forgotten (the next sign-in makes a new one).
fn check(app: &AppHandle, status: reqwest::StatusCode) -> Result<(), String> {
    if status.as_u16() == 401 {
        forget(app);
        return Err("SeAT doesn't know the app's key any more (a new one is made next time)".into());
    }
    Ok(())
}

pub async fn get_json(app: &AppHandle, rest: &str) -> Result<serde_json::Value, String> {
    let k = key(app).ok_or("no app key")?;
    let response = crate::http_client().get(url(rest)).bearer_auth(k).header("Accept", "application/json").timeout(std::time::Duration::from_secs(30)).send().await.map_err(|e| e.to_string())?;
    check(app, response.status())?;
    if !response.status().is_success() {
        return Err(format!("SeAT answered {}", response.status()));
    }
    response.json().await.map_err(|e| e.to_string())
}

/// A POST; SeAT's answer (status, JSON). Errors only when SeAT couldn't be reached.
pub async fn post_json(app: &AppHandle, rest: &str, body: serde_json::Value) -> Result<(u16, serde_json::Value), String> {
    let k = key(app).ok_or("no app key")?;
    let response = crate::http_client().post(url(rest)).bearer_auth(k).header("Accept", "application/json").json(&body).timeout(std::time::Duration::from_secs(30)).send().await.map_err(|e| e.to_string())?;
    check(app, response.status())?;
    let status = response.status().as_u16();
    Ok((status, response.json().await.unwrap_or_default()))
}

/// Omega (until when) and PLEX of the accounts in Your accounts, by EVE account number: the
/// allowlist. The launcher's other accounts are never mentioned.
pub async fn send_accounts_info(app: &AppHandle) -> Result<u64, String> {
    let store = crate::youraccounts::load();
    let rows: Vec<serde_json::Value> = crate::youraccounts::shared_pc(&store)
        .into_iter()
        .filter(|p| p.omega_until.is_some() || p.plex.is_some())
        .map(|p| serde_json::json!({ "launcher_user_id": p.user_id, "omega_until": p.omega_until.as_deref().filter(|d| d.len() == 10), "plex": p.plex }))
        .collect();
    if rows.is_empty() {
        return Ok(0);
    }
    let (status, body) = post_json(app, "accounts-info", serde_json::json!({ "accounts": rows })).await?;
    if status >= 300 {
        return Err(body["message"].as_str().unwrap_or("SeAT said no").to_string());
    }
    Ok(body["saved"].as_u64().unwrap_or(0))
}

// ---- Files kept on SeAT (private save files; setups shared only when shared) ----

pub async fn upload(app: &AppHandle, kind: &str, name: &str, bytes: &[u8]) -> Result<u64, String> {
    let (status, body) = post_json(app, "files", serde_json::json!({ "kind": kind, "name": name, "bytes": bytes.len() })).await?;
    if status >= 300 {
        return Err(body["message"].as_str().unwrap_or("SeAT said no").to_string());
    }
    let id = body["id"].as_u64().ok_or("SeAT gave no file id")?;
    let chunk = body["chunk"].as_u64().unwrap_or(4 << 20) as usize;
    let k = key(app).ok_or("no app key")?;
    for (i, piece) in bytes.chunks(chunk.max(1)).enumerate() {
        let response = crate::http_client()
            .post(url(&format!("files/{id}/chunk/{i}")))
            .bearer_auth(&k)
            .header("Accept", "application/json")
            .header("Content-Type", "application/octet-stream")
            .body(piece.to_vec())
            .timeout(std::time::Duration::from_secs(120))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        check(app, response.status())?;
        if !response.status().is_success() {
            return Err(format!("SeAT stopped the upload at piece {} ({})", i + 1, response.status()));
        }
    }
    let (status, body) = post_json(app, &format!("files/{id}/done"), serde_json::json!({})).await?;
    if status >= 300 {
        return Err(body["message"].as_str().unwrap_or("SeAT didn't take it").to_string());
    }
    Ok(id)
}

pub async fn download(app: &AppHandle, id: u64) -> Result<Vec<u8>, String> {
    let k = key(app).ok_or("no app key")?;
    let mut out: Vec<u8> = Vec::new();
    for i in 0..1000u32 {
        let response = crate::http_client().get(url(&format!("files/{id}/chunk/{i}"))).bearer_auth(&k).timeout(std::time::Duration::from_secs(120)).send().await.map_err(|e| e.to_string())?;
        check(app, response.status())?;
        if !response.status().is_success() {
            return Err(format!("SeAT answered {}", response.status()));
        }
        let total: usize = response.headers().get("X-Total").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(0);
        let piece = response.bytes().await.map_err(|e| e.to_string())?;
        if piece.is_empty() {
            break;
        }
        out.extend_from_slice(&piece);
        if out.len() >= total {
            break;
        }
    }
    Ok(out)
}

// ---- Commands (the Your accounts page) ----

#[tauri::command]
pub async fn seat_key_state(app: AppHandle) -> serde_json::Value {
    let made = path(&app).and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    serde_json::json!({ "has": key(&app).is_some(), "madeAt": made.as_ref().and_then(|m| m["made_at"].as_i64()), "name": made.as_ref().and_then(|m| m["name"].as_str().map(str::to_string)), "peepshow": crate::clienttools::on() })
}

#[tauri::command]
pub async fn seat_key_make(app: AppHandle) -> Result<String, String> {
    forget(&app);
    ensure_key(&app).await.map(|_| "The app has its own key for SeAT now.".to_string())
}

#[tauri::command]
pub fn seat_key_forget(app: AppHandle) -> String {
    forget(&app);
    "Forgotten on this PC (revoke it on SeAT too if this PC isn't yours any more).".into()
}

/// A save file (from the Saves folder) kept on SeAT, privately.
#[tauri::command]
pub async fn save_file_upload(app: AppHandle, name: String) -> Result<String, String> {
    if name.contains("..") || name.contains('/') || name.contains('\\') {
        return Err("not a save file".into());
    }
    ensure_key(&app).await?;
    let path = std::path::PathBuf::from(crate::savefile::save_file_folder()?).join(&name);
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    upload(&app, "save", &name, &bytes).await.map(|_| format!("{name} kept on SeAT (only you can see it; the newest 5 are kept)."))
}

#[tauri::command]
pub async fn save_file_remote(app: AppHandle) -> Result<serde_json::Value, String> {
    ensure_key(&app).await?;
    get_json(&app, "files").await
}

/// A save file from SeAT into this PC's Saves folder (then Load it there).
#[tauri::command]
pub async fn save_file_fetch(app: AppHandle, id: u64, name: String) -> Result<String, String> {
    if name.contains("..") || name.contains('/') || name.contains('\\') || !name.to_lowercase().ends_with(".zip") {
        return Err("not a save file".into());
    }
    let bytes = download(&app, id).await?;
    let path = std::path::PathBuf::from(crate::savefile::save_file_folder()?).join(&name);
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    Ok(format!("{name} is in the Saves folder: Load it from the list."))
}
