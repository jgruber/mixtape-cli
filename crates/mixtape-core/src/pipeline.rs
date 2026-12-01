//! End-to-end pipeline that stitches the pieces together:
//!   Spotify URL  →  tracks  →  yt-dlp downloads  →  m3u8 on disk.
//!
//! Callers (CLI, Tauri app) construct a [`PipelineOptions`], hand it a
//! progress callback, and get back a [`PipelineResult`] describing what
//! landed where.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::m3u::Playlist;
use crate::spotify::{resolve_playlist, SpotifyClient};
use crate::ytdl::{fetch_track, YtdlOptions};
use crate::{DownloadedTrack, Progress, SpotifyPlaylist};

pub struct PipelineOptions<'a> {
    /// Bare HTTP client for the auth-free embed path.
    pub http: &'a reqwest::Client,
    /// Optional auth-carrying Spotify client for the API fallback.
    /// May be `None` for fully anonymous runs against public playlists.
    pub spotify: Option<&'a SpotifyClient>,
    pub playlist_url: &'a str,
    /// Optional override for the playlist name on disk. Defaults to the
    /// Spotify playlist's own name.
    pub override_name: Option<&'a str>,
    /// Parent directory under which we create `<name>/` and `<name>.m3u8`.
    pub dest_root: &'a Path,
    pub ytdl: YtdlOptions,
}

pub struct PipelineResult {
    pub playlist_name: String,
    pub playlist_dir: PathBuf,
    pub m3u_path: PathBuf,
    pub downloaded: Vec<DownloadedTrack>,
    pub failed: Vec<(u32, String, String)>, // (position, title, reason)
}

pub async fn run(
    opts: PipelineOptions<'_>,
    on_progress: Arc<dyn Fn(Progress) + Send + Sync>,
) -> anyhow::Result<PipelineResult> {
    on_progress(Progress::ResolvingPlaylist);
    let (pl, via): (SpotifyPlaylist, &'static str) =
        resolve_playlist(opts.http, opts.spotify, opts.playlist_url).await?;
    tracing::info!(via, name = %pl.name, tracks = pl.tracks.len(), "playlist resolved");
    on_progress(Progress::PlaylistResolved {
        track_count: pl.tracks.len() as u32,
    });

    let name = opts.override_name.unwrap_or(&pl.name).to_string();
    let safe_name = crate::ytdl::sanitize(&name);
    let dir = opts.dest_root.join(&safe_name);
    std::fs::create_dir_all(&dir)?;

    let mut downloaded = Vec::<DownloadedTrack>::new();
    let mut failed = Vec::<(u32, String, String)>::new();

    for t in &pl.tracks {
        let pos = t.playlist_position;
        let title = t.title.clone();
        on_progress(Progress::DownloadingTrack {
            position: pos,
            title: title.clone(),
            pct: 0.0,
        });
        let cb = on_progress.clone();
        let cb_pos = pos;
        let cb_title = title.clone();
        let res = fetch_track(t, &dir, &opts.ytdl, move |pct| {
            cb(Progress::DownloadingTrack {
                position: cb_pos,
                title: cb_title.clone(),
                pct,
            });
        })
        .await;
        match res {
            Ok(d) => {
                on_progress(Progress::TrackDone {
                    position: pos,
                    title: title.clone(),
                });
                downloaded.push(d);
            }
            Err(e) => {
                let reason = e.to_string();
                on_progress(Progress::TrackFailed {
                    position: pos,
                    title: title.clone(),
                    reason: reason.clone(),
                });
                failed.push((pos, title, reason));
            }
        }
    }

    let m3u_path = crate::m3u::write(
        opts.dest_root,
        Playlist {
            name: &name,
            tracks: &downloaded,
        },
    )?;
    on_progress(Progress::WritingPlaylist {
        path: m3u_path.display().to_string(),
    });
    on_progress(Progress::AllDone {
        downloaded: downloaded.len() as u32,
        failed: failed.len() as u32,
    });

    Ok(PipelineResult {
        playlist_name: name,
        playlist_dir: dir,
        m3u_path,
        downloaded,
        failed,
    })
}
