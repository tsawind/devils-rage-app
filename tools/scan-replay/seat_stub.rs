use tauri::AppHandle;
pub fn b64_encode(_: &[u8]) -> String { String::new() }
pub fn b64_decode(_: &str) -> Option<Vec<u8>> { None }
pub async fn get_map(_: &AppHandle, _: u64, _: &str) -> Result<Option<Vec<u8>>, String> { Ok(None) }
pub async fn save_map(_: &AppHandle, _: u64, _: &str, _: &[u8], _: f64, _: &str, _: Option<u64>) -> Result<String, String> { Ok(String::new()) }
pub async fn delete_map(_: &AppHandle, _: u64, _: &str) -> Result<(), String> { Ok(()) }
pub async fn save_scan(_: &AppHandle, _: u64, _: &str, _: Option<u64>, _: &[u8]) -> Result<String, String> { Ok(String::new()) }
