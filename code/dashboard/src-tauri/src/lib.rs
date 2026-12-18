//! Heart rate dashboard: the web view talks MQTT (mqtt.js over WebSocket); Rust only
//! saves recordings, to Documents\heart-dashboard.

use std::fs;
use std::path::PathBuf;

/// Folder the recordings go to.
fn record_dir() -> Result<PathBuf, String> {
    let dir = dirs::document_dir()
        .ok_or("no Documents folder")?
        .join("heart-dashboard");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// Write a recording (CSV text) and return its full path.
#[tauri::command]
fn save_csv(name: &str, text: &str) -> Result<String, String> {
    let safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '_' })
        .collect();
    let path = record_dir()?.join(safe);
    fs::write(&path, text).map_err(|e| e.to_string())?;
    Ok(path.display().to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![save_csv])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
