#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Mixtape — Tauri app shell.
//!
//! The IPC seam between the UI (vanilla JS in ../ui) and the headless
//! crates (mixtape-core + mixtape-mixxx). Keep this file thin: every
//! command either reads config, calls into a crate, or spawns a task
//! that streams progress events back to the window.
//!
//! Event names the UI listens on:
//!   * `vendor/progress` — vendor installer steps
//!   * `pipeline/progress` — one event per `mixtape_core::Progress` variant
//!   * `pipeline/done`     — final `PipelineResult` summary

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use mixtape_core::config::{self as cfg, Config};
use mixtape_core::pipeline::{self, PipelineOptions, PipelineResult};
use mixtape_core::spotify::{AnonymousAuth, ClientCredentialsAuth, HybridAuth, SpotifyClient};
use mixtape_core::vendor;
use mixtape_core::Progress;

// ---------- Status / probes ----------

#[derive(Serialize)]
struct MixxxStatus {
    detected: bool,
    settings_dir: Option<String>,
    db_path: Option<String>,
    mixxx_running: bool,
}

#[tauri::command]
async fn mixxx_status() -> MixxxStatus {
    let Some(paths) = mixtape_mixxx::MixxxPaths::discover() else {
        return MixxxStatus {
            detected: false,
            settings_dir: None,
            db_path: None,
            mixxx_running: false,
        };
    };
    // Lock-file sniff doesn't need an open connection.
    let running = ["mixxxdb.sqlite-journal", "mixxx.lck", "mixxx.lock"]
        .iter()
        .any(|n| paths.settings_dir.join(n).exists());
    MixxxStatus {
        detected: true,
        settings_dir: Some(paths.settings_dir.display().to_string()),
        db_path: Some(paths.db_path.display().to_string()),
        mixxx_running: running,
    }
}

#[derive(Serialize)]
struct VendorStatus {
    vendor_dir: String,
    yt_dlp: bool,
    ffmpeg: bool,
    deno: bool,
    /// True when yt-dlp + ffmpeg are both present; Deno is optional.
    ready: bool,
}

#[tauri::command]
async fn vendor_status() -> Result<VendorStatus, String> {
    let s = vendor::status().map_err(|e| e.to_string())?;
    let yt = s.yt_dlp.is_some();
    let ff = s.ffmpeg.is_some();
    Ok(VendorStatus {
        vendor_dir: s.vendor_dir.display().to_string(),
        yt_dlp: yt,
        ffmpeg: ff,
        deno: s.deno.is_some(),
        ready: yt && ff,
    })
}

#[derive(Serialize, Clone)]
#[serde(tag = "step")]
#[serde(rename_all = "snake_case")]
enum VendorProgress {
    Starting,
    Downloading { tool: String },
    Installed { tool: String, path: String },
    Done { ready: bool },
    Failed { tool: String, reason: String },
}

/// Install any missing vendor binaries. Emits `vendor/progress` events
/// so the UI can draw a wizard.
#[tauri::command]
async fn vendor_install(app: AppHandle, include_deno: bool) -> Result<(), String> {
    let _ = app.emit("vendor/progress", VendorProgress::Starting);
    let http = reqwest::Client::builder()
        .user_agent(mixtape_core::spotify::client::USER_AGENT)
        .build()
        .map_err(|e| e.to_string())?;
    let dir =
        vendor::vendor_dir().ok_or_else(|| "no data directory on this platform".to_string())?;

    async fn do_one<F, Fut>(app: &AppHandle, tool: &str, f: F) -> Result<(), String>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<PathBuf>>,
    {
        let _ = app.emit(
            "vendor/progress",
            VendorProgress::Downloading { tool: tool.into() },
        );
        match f().await {
            Ok(path) => {
                let _ = app.emit(
                    "vendor/progress",
                    VendorProgress::Installed {
                        tool: tool.into(),
                        path: path.display().to_string(),
                    },
                );
                Ok(())
            }
            Err(e) => {
                let _ = app.emit(
                    "vendor/progress",
                    VendorProgress::Failed {
                        tool: tool.into(),
                        reason: e.to_string(),
                    },
                );
                Err(e.to_string())
            }
        }
    }

    do_one(&app, "yt-dlp", || vendor::ytdlp::ensure(&http, &dir)).await?;
    do_one(&app, "ffmpeg", || vendor::ffmpeg::ensure(&http, &dir)).await?;
    if include_deno {
        do_one(&app, "deno", || vendor::deno::ensure(&http, &dir)).await?;
    }

    let _ = app.emit("vendor/progress", VendorProgress::Done { ready: true });
    Ok(())
}

// ---------- Settings ----------

#[derive(Serialize, Deserialize, Default, Clone)]
struct Settings {
    spotify_client_id: Option<String>,
    spotify_client_secret: Option<String>,
    dest_dir: Option<String>,
}

#[tauri::command]
async fn settings_get() -> Result<Settings, String> {
    let c = cfg::load().map_err(|e| e.to_string())?;
    Ok(Settings {
        spotify_client_id: c.spotify.client_id,
        spotify_client_secret: c.spotify.client_secret,
        dest_dir: c.paths.dest_dir.map(|p| p.display().to_string()),
    })
}

#[tauri::command]
async fn settings_set(s: Settings) -> Result<(), String> {
    let mut c = cfg::load().map_err(|e| e.to_string())?;
    c.spotify.client_id = s.spotify_client_id.filter(|x| !x.is_empty());
    c.spotify.client_secret = s.spotify_client_secret.filter(|x| !x.is_empty());
    c.paths.dest_dir = s.dest_dir.filter(|x| !x.is_empty()).map(PathBuf::from);
    cfg::save(&c).map_err(|e| e.to_string())?;
    Ok(())
}

// ---------- Pipeline ----------

#[derive(Serialize, Clone)]
struct PipelineDone {
    playlist_name: String,
    playlist_dir: String,
    m3u_path: String,
    downloaded: usize,
    failed: Vec<(u32, String, String)>,
}

/// Spawn the full pipeline. Emits `pipeline/progress` per step and one
/// final `pipeline/done`. Returns a short acknowledgement id so the UI
/// can correlate; multiple concurrent runs aren't supported.
#[tauri::command]
async fn start_mixtape(
    app: AppHandle,
    url: String,
    name: Option<String>,
) -> Result<String, String> {
    let name = name.and_then(|n| if n.is_empty() { None } else { Some(n) });
    tracing::info!(%url, ?name, "start_mixtape invoked");
    // Fire an immediate "we got your request" ping so the UI confirms
    // IPC round-trip works before the pipeline itself starts.
    let _ = app.emit(
        "pipeline/progress",
        serde_json::json!({
            "kind": "accepted",
            "message": format!("received url={url}")
        }),
    );
    tokio::spawn(async move {
        if let Err(e) = run_pipeline(app.clone(), url, name).await {
            tracing::error!(error = %e, "run_pipeline failed");
            let _ = app.emit(
                "pipeline/progress",
                serde_json::json!({ "kind": "pipeline_failed", "reason": e }),
            );
        }
    });
    Ok("run".into())
}

/// Round-trip test. Returns immediately and also emits a test event so
/// the UI can verify BOTH directions of the Tauri IPC in one click.
#[tauri::command]
async fn ping(app: AppHandle) -> Result<String, String> {
    tracing::info!("ping invoked");
    let _ = app.emit(
        "pipeline/progress",
        serde_json::json!({
            "kind": "accepted",
            "message": "ping event fired from Rust"
        }),
    );
    Ok("pong".into())
}

async fn run_pipeline(
    app: AppHandle,
    url: String,
    override_name: Option<String>,
) -> Result<(), String> {
    tracing::info!("run_pipeline: entered");
    let c = cfg::load().map_err(|e| {
        tracing::error!(error = %e, "run_pipeline: config load failed");
        e.to_string()
    })?;
    tracing::info!("run_pipeline: config loaded");
    let http = reqwest::Client::builder()
        .user_agent(mixtape_core::spotify::client::USER_AGENT)
        .build()
        .map_err(|e| e.to_string())?;

    // Always safe: embed path needs no auth, API path only engages if
    // the user set credentials in settings.
    let spotify = build_api_client(&c, &http);
    tracing::info!(have_api = spotify.is_some(), "run_pipeline: auth built");

    // Resolve vendor paths; refuse to start if yt-dlp/ffmpeg aren't ready.
    let vdir = vendor::vendor_dir();
    let yt_dlp = c
        .paths
        .yt_dlp
        .clone()
        .or_else(|| {
            vdir.as_deref()
                .and_then(vendor::ytdlp::local_path)
                .filter(|p| p.exists())
        })
        .ok_or_else(|| "yt-dlp not installed — run the first-launch setup".to_string())?;
    tracing::info!(yt_dlp = %yt_dlp.display(), "run_pipeline: yt-dlp located");
    let ffmpeg = c.paths.ffmpeg.clone().or_else(|| {
        vdir.as_deref()
            .and_then(vendor::ffmpeg::local_path)
            .filter(|p| p.exists())
    });
    let deno = vdir
        .as_deref()
        .and_then(vendor::deno::local_path)
        .filter(|p| p.exists());

    let dest_root = c
        .paths
        .dest_dir
        .clone()
        .unwrap_or_else(cfg::default_dest_dir);
    std::fs::create_dir_all(&dest_root).map_err(|e| e.to_string())?;

    let ytdl = mixtape_core::ytdl::YtdlOptions {
        yt_dlp,
        ffmpeg,
        deno,
        ..Default::default()
    };

    let app_for_cb = app.clone();
    let on_progress: Arc<dyn Fn(Progress) + Send + Sync> = Arc::new(move |p| {
        tracing::debug!(?p, "pipeline progress event");
        if let Err(e) = app_for_cb.emit("pipeline/progress", &p) {
            tracing::error!(error = %e, "emit pipeline/progress failed");
        }
    });
    tracing::info!("run_pipeline: entering pipeline::run");

    let result: PipelineResult = pipeline::run(
        PipelineOptions {
            http: &http,
            spotify: spotify.as_ref(),
            playlist_url: &url,
            override_name: override_name.as_deref(),
            dest_root: &dest_root,
            ytdl,
        },
        on_progress,
    )
    .await
    .map_err(|e| e.to_string())?;

    let _ = app.emit(
        "pipeline/done",
        PipelineDone {
            playlist_name: result.playlist_name,
            playlist_dir: result.playlist_dir.display().to_string(),
            m3u_path: result.m3u_path.display().to_string(),
            downloaded: result.downloaded.len(),
            failed: result.failed,
        },
    );
    Ok(())
}

fn build_api_client(c: &Config, http: &reqwest::Client) -> Option<SpotifyClient> {
    let anon = AnonymousAuth::new(http.clone());
    let creds = match (
        c.spotify.client_id.as_deref(),
        c.spotify.client_secret.as_deref(),
    ) {
        (Some(id), Some(secret)) if !id.is_empty() && !secret.is_empty() => {
            Some(ClientCredentialsAuth::new(id, secret, http.clone()))
        }
        _ => None,
    };
    let auth = Arc::new(HybridAuth::new(anon, creds));
    Some(SpotifyClient::new(http.clone(), auth))
}

// ---------- Mixxx ----------

#[tauri::command]
async fn mixxx_push(name: String, dir: String) -> Result<serde_json::Value, String> {
    let dir = PathBuf::from(dir);
    let mut audio: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| {
            matches!(
                p.extension().and_then(|e| e.to_str()),
                Some("m4a" | "mp3" | "flac" | "wav" | "ogg" | "opus" | "aiff")
            )
        })
        .collect();
    audio.sort();
    if audio.is_empty() {
        return Err(format!("no audio files in {}", dir.display()));
    }

    let paths = mixtape_mixxx::MixxxPaths::discover()
        .ok_or_else(|| "no Mixxx install found".to_string())?;
    let mut db = mixtape_mixxx::Db::open(&paths.db_path).map_err(|e| e.to_string())?;
    let r = mixtape_mixxx::playlist::upsert(
        &mut db,
        mixtape_mixxx::playlist::PlaylistSpec {
            name: &name,
            ordered_paths: &audio,
        },
    )
    .map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "created": r.created,
        "playlist_id": r.playlist_id,
        "tracks_written": r.tracks_written,
        "tracks_missing": r.tracks_missing.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "backup_path": r.backup_path.display().to_string(),
    }))
}

#[tauri::command]
async fn mixxx_rescan(
    strategy: Option<String>,
    mixxx_bin: Option<String>,
) -> Result<serde_json::Value, String> {
    let paths = mixtape_mixxx::MixxxPaths::discover()
        .ok_or_else(|| "no Mixxx install found".to_string())?;
    let strategy = match strategy.as_deref().unwrap_or("midi") {
        "midi" => mixtape_mixxx::rescan::Strategy::Midi,
        "relaunch" => mixtape_mixxx::rescan::Strategy::RelaunchOnStartup,
        other => return Err(format!("unknown rescan strategy: {other}")),
    };
    let bin = mixxx_bin.map(PathBuf::from);
    let r = mixtape_mixxx::rescan::trigger(&paths, strategy, bin.as_deref())
        .map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "strategy": match r.strategy {
            mixtape_mixxx::rescan::Strategy::Midi => "midi",
            mixtape_mixxx::rescan::Strategy::RelaunchOnStartup => "relaunch",
        },
        "config_path": r.config_path.map(|p| p.display().to_string()),
        "launched": r.launched,
    }))
}

/// Install the Mixtape MIDI controller preset into Mixxx's controllers
/// directory. The source dir contains Mixtape.midi.xml +
/// Mixtape.scripts.js; the app bundles these alongside the binary so
/// the installer is self-contained at runtime.
#[tauri::command]
async fn mixxx_install_controller(app: AppHandle) -> Result<Vec<String>, String> {
    use tauri::Manager;
    let paths = mixtape_mixxx::MixxxPaths::discover()
        .ok_or_else(|| "no Mixxx install found".to_string())?;
    // Resolve the bundled controller dir relative to the installed app
    // binary. In dev builds, fall back to the repo layout.
    let resource_dir = app.path().resource_dir().map_err(|e| e.to_string())?;
    let candidates = [
        resource_dir.join("mixxx-controller"),
        // dev run from cargo
        PathBuf::from("mixxx-controller"),
        PathBuf::from("../mixxx-controller"),
    ];
    let src = candidates.iter().find(|p| p.exists()).ok_or_else(|| {
        format!(
            "could not find bundled mixxx-controller/ (looked in {:?})",
            candidates
        )
    })?;
    let installed =
        mixtape_mixxx::rescan::install_controller_files(&paths, src).map_err(|e| e.to_string())?;
    Ok(installed
        .into_iter()
        .map(|p| p.display().to_string())
        .collect())
}

#[tauri::command]
async fn doctor_scan() -> Result<Vec<mixtape_mixxx::cleanup::Finding>, String> {
    let paths = mixtape_mixxx::MixxxPaths::discover()
        .ok_or_else(|| "no Mixxx install found".to_string())?;
    let db = mixtape_mixxx::Db::open_readonly(&paths.db_path).map_err(|e| e.to_string())?;
    mixtape_mixxx::cleanup::scan(&db).map_err(|e| e.to_string())
}

#[tauri::command]
async fn doctor_apply(
    finding_id: String,
    fix_id: String,
) -> Result<mixtape_mixxx::cleanup::ApplyResult, String> {
    let paths = mixtape_mixxx::MixxxPaths::discover()
        .ok_or_else(|| "no Mixxx install found".to_string())?;
    let mut db = mixtape_mixxx::Db::open(&paths.db_path).map_err(|e| e.to_string())?;
    mixtape_mixxx::cleanup::apply(&mut db, &finding_id, &fix_id).map_err(|e| e.to_string())
}

// ---------- Entry ----------

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .invoke_handler(tauri::generate_handler![
            mixxx_status,
            vendor_status,
            vendor_install,
            settings_get,
            settings_set,
            start_mixtape,
            mixxx_push,
            mixxx_rescan,
            mixxx_install_controller,
            doctor_scan,
            doctor_apply,
            ping,
        ])
        .setup(|app| {
            tracing::info!("mixtape app starting");
            let _ = app.handle();
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
