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
use mixtape_core::search::{self, SearchHit, SearchSource};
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

    let ytdl = resolve_ytdl_options(&c)?;
    tracing::info!(yt_dlp = %ytdl.yt_dlp.display(), "run_pipeline: yt-dlp located");

    let dest_root = c
        .paths
        .dest_dir
        .clone()
        .unwrap_or_else(cfg::default_dest_dir);
    std::fs::create_dir_all(&dest_root).map_err(|e| e.to_string())?;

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

// ---------- Search & single-track download ----------

#[tauri::command]
async fn search_tracks(
    query: String,
    source: String,
    limit: Option<u32>,
) -> Result<Vec<SearchHit>, String> {
    let query = query.trim().to_string();
    if query.is_empty() {
        return Ok(vec![]);
    }
    let limit = limit.unwrap_or(15);
    let c = cfg::load().map_err(|e| e.to_string())?;
    let http = reqwest::Client::builder()
        .user_agent(mixtape_core::spotify::client::USER_AGENT)
        .build()
        .map_err(|e| e.to_string())?;

    match source.as_str() {
        "spotify" => {
            // Prefer credentials over anonymous for search: the anonymous
            // tier hits 429 on `/v1/search` very quickly, while the
            // Client-Credentials tier has a much higher ceiling.
            let client = build_search_client(&c, &http)
                .ok_or_else(|| "Spotify client unavailable".to_string())?;
            search::spotify_search(&client, &query, limit)
                .await
                .map_err(|e| friendly_spotify_err(&c, e))
        }
        "youtube" => {
            let ytdl = resolve_ytdl_options(&c)
                .map_err(|e| format!("yt-dlp not available: {e}"))?;
            search::youtube_search(&ytdl, &query, limit.min(25) as u8)
                .await
                .map_err(|e| e.to_string())
        }
        other => Err(format!("unknown source: {other}")),
    }
}

#[derive(Serialize, Clone)]
struct SingleDone {
    title: String,
    artist: String,
    path: String,
    format: String,
}

/// Download a single track from a `SearchHit`. Emits `single/progress`
/// per yt-dlp step and a final `single/done`. The file lands under
/// `<dest_dir>/Singles/`.
#[tauri::command]
async fn download_single(app: AppHandle, hit: SearchHit) -> Result<(), String> {
    tracing::info!(title = %hit.title, artist = %hit.artist, source = ?hit.source, "download_single invoked");
    tokio::spawn(async move {
        if let Err(e) = run_single(app.clone(), hit).await {
            tracing::error!(error = %e, "download_single failed");
            let _ = app.emit(
                "single/progress",
                serde_json::json!({ "kind": "failed", "reason": e }),
            );
        }
    });
    Ok(())
}

async fn run_single(app: AppHandle, hit: SearchHit) -> Result<(), String> {
    let c = cfg::load().map_err(|e| e.to_string())?;
    let ytdl = resolve_ytdl_options(&c).map_err(|e| e.to_string())?;

    let dest_root = c
        .paths
        .dest_dir
        .clone()
        .unwrap_or_else(cfg::default_dest_dir);
    let singles_dir = dest_root.join("Singles");
    std::fs::create_dir_all(&singles_dir).map_err(|e| e.to_string())?;

    let title = hit.title.clone();
    let artist = if matches!(hit.source, SearchSource::Youtube) {
        // The "artist" we stuffed into a YouTube hit is really the
        // channel name — fine for the filename, but not something we
        // want to lie about. Keep it, just note it.
        hit.artist.clone()
    } else {
        hit.artist.clone()
    };

    let _ = app.emit(
        "single/progress",
        serde_json::json!({
            "kind": "starting",
            "title": title,
            "artist": artist,
        }),
    );

    let req = mixtape_core::ytdl::SingleRequest {
        title: title.clone(),
        artist: artist.clone(),
        youtube_url: hit.youtube_url.clone(),
    };

    let app_cb = app.clone();
    let cb_title = title.clone();
    let cb_artist = artist.clone();
    let on_progress = move |pct: f32| {
        let _ = app_cb.emit(
            "single/progress",
            serde_json::json!({
                "kind": "downloading",
                "title": cb_title,
                "artist": cb_artist,
                "pct": pct,
            }),
        );
    };

    let result = mixtape_core::ytdl::fetch_single(&req, &singles_dir, &ytdl, on_progress)
        .await
        .map_err(|e| e.to_string())?;

    let _ = app.emit(
        "single/done",
        SingleDone {
            title: result.title,
            artist: result.artist,
            path: result.path.display().to_string(),
            format: result.format,
        },
    );
    Ok(())
}

/// Resolve `YtdlOptions` the same way the playlist pipeline does, so
/// search and single-download behave identically. Fails fast when
/// yt-dlp isn't installed yet.
fn resolve_ytdl_options(c: &Config) -> Result<mixtape_core::ytdl::YtdlOptions, String> {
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
    let ffmpeg = c.paths.ffmpeg.clone().or_else(|| {
        vdir.as_deref()
            .and_then(vendor::ffmpeg::local_path)
            .filter(|p| p.exists())
    });
    let deno = vdir
        .as_deref()
        .and_then(vendor::deno::local_path)
        .filter(|p| p.exists());
    Ok(mixtape_core::ytdl::YtdlOptions {
        yt_dlp,
        ffmpeg,
        deno,
        ..Default::default()
    })
}

fn build_api_client(c: &Config, http: &reqwest::Client) -> Option<SpotifyClient> {
    let anon = AnonymousAuth::new(http.clone());
    let creds = configured_credentials(c, http);
    let auth = Arc::new(HybridAuth::new(anon, creds));
    Some(SpotifyClient::new(http.clone(), auth))
}

/// Like [`build_api_client`] but uses [`CredentialsFirstAuth`] so search
/// hits the higher-limit Client-Credentials tier when the user has
/// configured credentials. Without credentials this is identical to the
/// hybrid client (still anonymous-only).
fn build_search_client(c: &Config, http: &reqwest::Client) -> Option<SpotifyClient> {
    let anon = AnonymousAuth::new(http.clone());
    let creds = configured_credentials(c, http);
    let auth: Arc<dyn mixtape_core::spotify::auth::SpotifyAuth> = match creds {
        Some(c) => Arc::new(CredentialsFirstAuth { creds: c, anon }),
        None => Arc::new(HybridAuth::new(anon, None)),
    };
    Some(SpotifyClient::new(http.clone(), auth))
}

fn configured_credentials(
    c: &Config,
    http: &reqwest::Client,
) -> Option<ClientCredentialsAuth> {
    match (
        c.spotify.client_id.as_deref(),
        c.spotify.client_secret.as_deref(),
    ) {
        (Some(id), Some(secret)) if !id.is_empty() && !secret.is_empty() => {
            Some(ClientCredentialsAuth::new(id, secret, http.clone()))
        }
        _ => None,
    }
}

/// Auth that prefers credentials but falls back to anonymous on error.
/// Used for search specifically — the anonymous `/v1/search` quota is
/// too tight to be usable in practice.
struct CredentialsFirstAuth {
    creds: ClientCredentialsAuth,
    anon: AnonymousAuth,
}

#[async_trait::async_trait]
impl mixtape_core::spotify::auth::SpotifyAuth for CredentialsFirstAuth {
    async fn token(
        &self,
    ) -> Result<
        mixtape_core::spotify::auth::BearerToken,
        mixtape_core::spotify::auth::SpotifyAuthError,
    > {
        match self.creds.token().await {
            Ok(t) => Ok(t),
            Err(e) => {
                tracing::warn!(error = %e, "credentials token failed, falling back to anonymous");
                self.anon.token().await
            }
        }
    }
    fn kind(&self) -> &'static str {
        "credentials-first"
    }
}

/// Decorate a Spotify error with a hint when the 429 is likely driven by
/// anonymous rate limits.
fn friendly_spotify_err(c: &Config, e: anyhow::Error) -> String {
    let msg = e.to_string();
    let is_429 = msg.contains("429");
    let has_creds = c.spotify.client_id.as_deref().filter(|s| !s.is_empty()).is_some()
        && c.spotify.client_secret.as_deref().filter(|s| !s.is_empty()).is_some();
    if is_429 && !has_creds {
        format!(
            "Spotify rate-limited this request (HTTP 429). The anonymous \
             tier is tight — add a Spotify Client ID + Secret in Settings \
             for a much higher search limit."
        )
    } else {
        msg
    }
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

#[derive(Serialize)]
struct ControllerInstallResult {
    controllers_dir: String,
    files: Vec<ControllerInstalledFile>,
    mixxx_was_running: bool,
    platform: &'static str,
}

#[derive(Serialize)]
struct ControllerInstalledFile {
    path: String,
    bytes: u64,
    overwrote_existing: bool,
}

/// Install the Mixtape MIDI controller preset into Mixxx's controllers
/// directory. The source dir contains Mixtape.midi.xml +
/// Mixtape.scripts.js; the app bundles these alongside the binary so
/// the installer is self-contained at runtime. Returns the full install
/// report so the UI can show the user where the files really landed —
/// "nothing appeared in Mixxx" has two separate common causes (Mixxx
/// needs restart; Windows needs a virtual MIDI port) that we spell out
/// up-front.
#[tauri::command]
async fn mixxx_install_controller(app: AppHandle) -> Result<ControllerInstallResult, String> {
    use tauri::Manager;
    let paths = mixtape_mixxx::MixxxPaths::discover()
        .ok_or_else(|| "no Mixxx install found".to_string())?;
    // Resolve the bundled controller dir relative to the installed app
    // binary. In dev builds, fall back to the repo layout. On Windows
    // Tauri places resources under <install_dir>\resources\, which is
    // what resource_dir() returns.
    let resource_dir = app.path().resource_dir().map_err(|e| e.to_string())?;
    let candidates = [
        resource_dir.join("mixxx-controller"),
        // dev run from cargo
        PathBuf::from("mixxx-controller"),
        PathBuf::from("../mixxx-controller"),
    ];
    let src = candidates.iter().find(|p| p.exists()).ok_or_else(|| {
        format!(
            "could not find bundled mixxx-controller/ (looked in: {})",
            candidates
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )
    })?;
    let report = mixtape_mixxx::rescan::install_controller_files(&paths, src)
        .map_err(|e| e.to_string())?;
    Ok(ControllerInstallResult {
        controllers_dir: report.controllers_dir.display().to_string(),
        files: report
            .files
            .into_iter()
            .map(|f| ControllerInstalledFile {
                path: f.path.display().to_string(),
                bytes: f.bytes,
                overwrote_existing: f.overwrote_existing,
            })
            .collect(),
        mixxx_was_running: report.mixxx_was_running,
        platform: std::env::consts::OS,
    })
}

/// Full diagnostic of why the Mixtape controller may or may not be
/// visible in Mixxx. Returned as structured JSON for the UI to render
/// as a checklist.
#[tauri::command]
async fn mixxx_diagnose_controller() -> Result<mixtape_mixxx::rescan::ControllerDiagnosis, String> {
    let paths = mixtape_mixxx::MixxxPaths::discover()
        .ok_or_else(|| "no Mixxx install found".to_string())?;
    Ok(mixtape_mixxx::rescan::diagnose(&paths))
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
            search_tracks,
            download_single,
            mixxx_push,
            mixxx_rescan,
            mixxx_install_controller,
            mixxx_diagnose_controller,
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
