//! Spotify playlist scraping, YouTube resolution via yt-dlp, tag writing,
//! and m3u8 output.
//!
//! This crate knows nothing about Mixxx. Its job is: given a Spotify
//! playlist URL, put the files on disk somewhere with a proper m3u8
//! sitting next to them. A caller that wants Mixxx integration layers
//! on top via the sibling `mixtape-mixxx` crate.

pub mod config;
pub mod m3u;
pub mod pipeline;
pub mod search;
pub mod spotify;
pub mod tag;
pub mod vendor;
pub mod ytdl;

/// A single track as we know it before download.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SpotifyTrack {
    /// Spotify track id (base-62).
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: u32,
    /// Index in the source playlist, 1-based. Becomes the track number on disk.
    pub playlist_position: u32,
}

/// What a Spotify playlist URL resolves to.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SpotifyPlaylist {
    pub id: String,
    pub name: String,
    pub owner: Option<String>,
    pub tracks: Vec<SpotifyTrack>,
}

/// What a download resolves to on disk.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DownloadedTrack {
    pub source: SpotifyTrack,
    /// Absolute path to the audio file on disk.
    pub path: std::path::PathBuf,
    /// Container/codec actually written (e.g. "m4a").
    pub format: String,
}

/// Progress update streamed to the UI (or CLI) during a mixtape run.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Progress {
    ResolvingPlaylist,
    PlaylistResolved {
        track_count: u32,
    },
    DownloadingTrack {
        position: u32,
        title: String,
        pct: f32,
    },
    TrackDone {
        position: u32,
        title: String,
    },
    TrackFailed {
        position: u32,
        title: String,
        reason: String,
    },
    WritingPlaylist {
        path: String,
    },
    AllDone {
        downloaded: u32,
        failed: u32,
    },
}
