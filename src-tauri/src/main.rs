#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Mixtape — Tauri app shell.
//!
//! The commands exposed to the UI are intentionally small. Heavy lifting
//! stays in `mixtape-core` / `mixtape-mixxx`; this file is the IPC seam.

use serde::Serialize;
use tauri::Manager;

#[derive(Serialize)]
struct MixxxStatus {
    detected: bool,
    settings_dir: Option<String>,
    db_path: Option<String>,
}

#[tauri::command]
async fn mixxx_status() -> MixxxStatus {
    match mixtape_mixxx::MixxxPaths::discover() {
        Some(p) => MixxxStatus {
            detected: true,
            settings_dir: Some(p.settings_dir.display().to_string()),
            db_path: Some(p.db_path.display().to_string()),
        },
        None => MixxxStatus {
            detected: false,
            settings_dir: None,
            db_path: None,
        },
    }
}

#[tauri::command]
async fn start_mixtape(_url: String, _name: Option<String>) -> Result<String, String> {
    // TODO: spawn the pipeline, stream progress events via the
    // AppHandle. For v0 scaffold, acknowledge and return a run id.
    Ok("run-stub".into())
}

#[tauri::command]
async fn doctor_scan() -> Result<Vec<serde_json::Value>, String> {
    // TODO: open DB, call mixtape_mixxx::cleanup::scan.
    Ok(vec![])
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .init();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .invoke_handler(tauri::generate_handler![
            mixxx_status,
            start_mixtape,
            doctor_scan,
        ])
        .setup(|app| {
            tracing::info!("mixtape app starting");
            let _ = app.handle();
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
