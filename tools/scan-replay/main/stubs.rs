//! What the planet scan asks of the rest of the app, as the replay rig answers it.
pub mod clipboard {
    pub fn open_clients() -> Vec<(String, isize)> { Vec::new() }
    pub fn open_eve_windows() -> Vec<(String, isize)> { Vec::new() }
}
pub mod capture {
    pub struct Picture { pub width: u32, pub height: u32, pub bgra: Vec<u8> }
    pub fn minimized_handle(_: isize) -> bool { false }
    pub fn window_picture(_: isize, _: u32) -> Result<Picture, String> { Err("replay".into()) }
}
pub mod devrec {
    pub fn recordings(_: &tauri::AppHandle) -> Result<std::path::PathBuf, String> { Ok(std::env::temp_dir()) }
}
pub mod startline {
    pub fn settings_folder_of_window(_: isize) -> Option<String> { None }
}
pub mod profiles {
    pub fn root() -> Result<std::path::PathBuf, String> { Err("replay".into()) }
}
pub mod tuning {
    pub struct Lever { pub label: &'static str }
    pub fn lever(_: &str) -> Option<&'static Lever> { None }
    pub fn read_values(_: &str) -> std::collections::BTreeMap<String, String> { Default::default() }
}
