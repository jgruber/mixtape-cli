//! Track search over Spotify and YouTube.
//!
//! Two independent entry points return the same shape — [`SearchHit`] —
//! so the UI can show results from either source in one list and hand
//! back the whole row to download.
//!
//! - Spotify: official Web API `/search?type=track`. Needs a bearer
//!   token; the shared [`SpotifyClient`] handles that (anonymous auth
//!   is fine).
//! - YouTube: `yt-dlp --flat-playlist --dump-single-json ytsearchN:…`.
//!   Flat mode skips per-video resolution, so results are cheap.

use std::process::Stdio;

use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::spotify::client::SpotifyClient;
use crate::ytdl::YtdlOptions;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SearchSource {
    Spotify,
    Youtube,
}

/// One hit the UI can render. Downloads re-use this payload: the Tauri
/// command accepts a `SearchHit` as-is.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub source: SearchSource,
    /// Spotify track id OR YouTube video id.
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: u32,
    /// Populated for YouTube hits. For Spotify we download via
    /// `ytsearch1:artist title` (same path the playlist pipeline uses)
    /// so this stays empty.
    pub youtube_url: Option<String>,
    /// Channel/uploader for YouTube hits; useful context in the UI.
    pub uploader: Option<String>,
}

pub async fn spotify_search(
    client: &SpotifyClient,
    query: &str,
    limit: u32,
) -> anyhow::Result<Vec<SearchHit>> {
    let q = urlencode(query);
    let limit = limit.clamp(1, 50);
    let path = format!("search?q={q}&type=track&limit={limit}");
    let v = client.get_json(&path).await?;

    let items = v
        .get("tracks")
        .and_then(|t| t.get("items"))
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();

    let mut hits = Vec::<SearchHit>::with_capacity(items.len());
    for t in items {
        let Some(id) = t.get("id").and_then(|x| x.as_str()) else {
            continue;
        };
        let title = t
            .get("name")
            .and_then(|x| x.as_str())
            .unwrap_or("Unknown")
            .to_string();
        let artist = t
            .get("artists")
            .and_then(|x| x.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let album = t
            .get("album")
            .and_then(|a| a.get("name"))
            .and_then(|x| x.as_str())
            .map(|s| s.to_string());
        let duration_ms = t.get("duration_ms").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        hits.push(SearchHit {
            source: SearchSource::Spotify,
            id: id.to_string(),
            title,
            artist,
            album,
            duration_ms,
            youtube_url: None,
            uploader: None,
        });
    }
    Ok(hits)
}

pub async fn youtube_search(
    opts: &YtdlOptions,
    query: &str,
    limit: u8,
) -> anyhow::Result<Vec<SearchHit>> {
    let limit = limit.clamp(1, 25);
    let search_spec = format!("ytsearch{limit}:{query}");
    let mut cmd = Command::new(&opts.yt_dlp);
    cmd.args([
        "--no-colors",
        "--no-warnings",
        "--quiet",
        "--flat-playlist",
        "--skip-download",
        "--dump-single-json",
        "--extractor-args",
        crate::ytdl::PLAYER_CLIENT_FALLBACK,
        &search_spec,
    ]);
    if let Some(d) = opts.deno.as_ref() {
        cmd.args(["--js-runtimes".to_string(), format!("deno:{}", d.display())]);
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    crate::ytdl::no_console(&mut cmd);
    let out = cmd.output().await?;
    if !out.status.success() {
        anyhow::bail!(
            "yt-dlp search failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let entries = v
        .get("entries")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();

    let mut hits = Vec::<SearchHit>::with_capacity(entries.len());
    for e in entries {
        let Some(id) = e.get("id").and_then(|x| x.as_str()) else {
            continue;
        };
        let title = e
            .get("title")
            .and_then(|x| x.as_str())
            .unwrap_or("Unknown")
            .to_string();
        // Flat-playlist mode frequently gives `channel` for the uploader
        // and sometimes only `uploader`. Keep whichever we can find.
        let uploader = e
            .get("channel")
            .and_then(|x| x.as_str())
            .or_else(|| e.get("uploader").and_then(|x| x.as_str()))
            .map(|s| s.to_string());
        let duration_secs = e.get("duration").and_then(|x| x.as_f64()).unwrap_or(0.0);
        let duration_ms = (duration_secs * 1000.0).max(0.0) as u32;
        // `url` in flat mode is sometimes the full watch URL, sometimes
        // just the id. Normalize.
        let raw_url = e.get("url").and_then(|x| x.as_str()).unwrap_or("");
        let youtube_url = if raw_url.starts_with("http") {
            raw_url.to_string()
        } else {
            format!("https://www.youtube.com/watch?v={id}")
        };

        hits.push(SearchHit {
            source: SearchSource::Youtube,
            id: id.to_string(),
            title,
            // "Artist" doesn't really exist on YouTube — we put the
            // uploader there so the UI shows something sensible, and
            // the downloader can still use (uploader, title) as its
            // tag fallback.
            artist: uploader.clone().unwrap_or_default(),
            album: None,
            duration_ms,
            youtube_url: Some(youtube_url),
            uploader,
        });
    }
    Ok(hits)
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}
