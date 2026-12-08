//! PI planet scan (ui/piscan.html; 7 Dec: the old scanner and its commands are gone). The scan page (ui/piscan.html) watches one EVE client's planet view while the
//! pilot rotates the planet, and paints the resource colours onto a whole-planet map. The
//! picture comes from capture.rs (the same picture Windows shows; nothing touches the game).
//! These commands talk to SeAT with the app's own sign-in: the pilot's planets with every
//! building's position (the anchors), and the corp's scans to read and add to.

use tauri::AppHandle;

fn client() -> reqwest::Client {
    crate::http_client()
}

async fn get_json(app: &AppHandle, path: &str) -> Result<serde_json::Value, String> {
    let (cookies, _) = crate::launch::seat_session(app)?;
    let response = client()
        .get(format!("{}/devilsrage/{path}", crate::SEAT_URL))
        .header("Accept", "application/json")
        .header("Cookie", cookies)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(serde_json::Value::Null);
    }
    if !status.is_success() {
        return Err(format!("SeAT answered {status} (sign in to SeAT in the app again?)"));
    }
    response.json().await.map_err(|_| "SeAT sent something else (signed out? open the PI tab once)".to_string())
}

/// Your planets, their buildings' positions, and the scans so far.
#[tauri::command]
pub async fn piscan_planets(app: AppHandle) -> Result<serde_json::Value, String> {
    get_json(&app, "pi/scan-planets").await
}
