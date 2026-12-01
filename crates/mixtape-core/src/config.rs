//! User configuration — Spotify credentials, default download dir, vendor
//! binary paths. Lives at `~/.config/mixtape/config.toml` on Linux/macOS
//! and `%APPDATA%\mixtape\config.toml` on Windows.
//!
//! Env vars override the file:
//!   - `SPOTIFY_CLIENT_ID`
//!   - `SPOTIFY_CLIENT_SECRET`
//!   - `MIXTAPE_DEST_DIR`

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    pub spotify: SpotifyConfig,
    pub paths: PathsConfig,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SpotifyConfig {
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PathsConfig {
    pub dest_dir: Option<PathBuf>,
    pub yt_dlp: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
}

pub fn default_config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("mixtape").join("config.toml"))
}

pub fn load() -> anyhow::Result<Config> {
    let mut cfg = match default_config_path() {
        Some(p) if p.exists() => {
            let text = std::fs::read_to_string(&p)?;
            toml::from_str::<Config>(&text)?
        }
        _ => Config::default(),
    };
    // Env overrides
    if let Ok(v) = std::env::var("SPOTIFY_CLIENT_ID") {
        cfg.spotify.client_id = Some(v);
    }
    if let Ok(v) = std::env::var("SPOTIFY_CLIENT_SECRET") {
        cfg.spotify.client_secret = Some(v);
    }
    if let Ok(v) = std::env::var("MIXTAPE_DEST_DIR") {
        cfg.paths.dest_dir = Some(PathBuf::from(v));
    }
    Ok(cfg)
}

pub fn save(cfg: &Config) -> anyhow::Result<PathBuf> {
    let path = default_config_path()
        .ok_or_else(|| anyhow::anyhow!("no config dir on this platform"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = toml::to_string_pretty(cfg)?;
    std::fs::write(&path, text)?;
    Ok(path)
}

/// Pick a reasonable default download destination.
pub fn default_dest_dir() -> PathBuf {
    if let Some(music) = dirs::audio_dir() {
        return music.join("Mixtape");
    }
    if let Some(home) = dirs::home_dir() {
        return home.join("Mixtape");
    }
    Path::new("Mixtape").to_path_buf()
}
