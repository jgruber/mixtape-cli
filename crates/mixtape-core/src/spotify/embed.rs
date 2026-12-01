//! Auth-free playlist resolver that scrapes the public embed page.
//!
//! `https://open.spotify.com/embed/playlist/<id>` is a Next.js page whose
//! `<script id="__NEXT_DATA__" type="application/json">` carries the full
//! tracklist for public playlists — no auth, no TOTP, no Client
//! Credentials. This is what services like song.link and various
//! playlist-mirroring tools use. It is unofficial but has been stable
//! for years.
//!
//! Important limits:
//!   * only public playlists resolve — private/unlisted ones return a
//!     page whose payload has `status: 404`.
//!   * `trackList` is capped at 50 entries in the embed response. For
//!     longer playlists we detect truncation via the entity `duration`
//!     (total runtime, in ms) versus the sum of track durations, and
//!     surface a clear error instructing the caller to fall through to
//!     the auth path.

use regex::Regex;
use serde_json::Value;

use crate::{SpotifyPlaylist, SpotifyTrack};

use super::client::USER_AGENT;
use super::playlist::parse_playlist_id;

/// Max number of tracks the embed page ever returns, regardless of
/// playlist length.
pub const EMBED_TRACKLIST_CAP: usize = 50;

#[derive(Debug, thiserror::Error)]
pub enum EmbedError {
    #[error("playlist is not public (embed returned 404 — private, unlisted, or deleted)")]
    NotPublic,
    #[error("embed response was not a playlist (got type {0:?})")]
    WrongType(String),
    #[error("embed-page shape changed: {0}")]
    ShapeChanged(&'static str),
    #[error(
        "playlist has more than {cap} tracks ({actual} visible in embed, \
         total runtime suggests more) — need auth path for full fetch"
    )]
    Truncated { cap: usize, actual: usize },
    #[error("http: {0}")]
    Http(#[from] reqwest::Error),
    #[error("parse: {0}")]
    Parse(#[from] serde_json::Error),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// Fetch a Spotify playlist's track list via the embed page. No auth.
///
/// Returns up to 50 tracks for public playlists. On any other outcome
/// (private playlist, >50 tracks, parse failure) returns a typed error
/// so the caller can decide whether to fall back to the API path.
pub async fn fetch_playlist(
    http: &reqwest::Client,
    url_or_id: &str,
) -> Result<SpotifyPlaylist, EmbedError> {
    let id = parse_playlist_id(url_or_id).map_err(EmbedError::Other)?;
    let url = format!("https://open.spotify.com/embed/playlist/{id}");

    let body = http
        .get(&url)
        .header("User-Agent", USER_AGENT)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;

    parse_embed_html(&body, &id)
}

fn parse_embed_html(html: &str, id: &str) -> Result<SpotifyPlaylist, EmbedError> {
    let json = extract_next_data(html).ok_or(EmbedError::ShapeChanged(
        "no __NEXT_DATA__ script tag",
    ))?;
    let data: Value = serde_json::from_str(json)?;

    let page_props = data
        .pointer("/props/pageProps")
        .ok_or(EmbedError::ShapeChanged("missing props.pageProps"))?;

    // 404 shape has a `status: 404` at pageProps top level and no `state`.
    if page_props.get("status").and_then(|s| s.as_u64()) == Some(404) {
        return Err(EmbedError::NotPublic);
    }

    let entity = page_props
        .pointer("/state/data/entity")
        .ok_or(EmbedError::ShapeChanged("missing state.data.entity"))?;

    let entity_type = entity
        .get("type")
        .and_then(|t| t.as_str())
        .unwrap_or("");
    if entity_type != "playlist" {
        return Err(EmbedError::WrongType(entity_type.to_string()));
    }

    let name = entity
        .get("name")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    // Owner lives in `subtitle` — e.g. "Spotify", "John", or "By John".
    let owner = entity
        .get("subtitle")
        .and_then(|x| x.as_str())
        .map(|s| s.strip_prefix("By ").unwrap_or(s).to_string())
        .filter(|s| !s.is_empty());

    let track_list = entity
        .get("trackList")
        .and_then(|x| x.as_array())
        .ok_or(EmbedError::ShapeChanged("missing entity.trackList"))?;

    let mut tracks = Vec::<SpotifyTrack>::with_capacity(track_list.len());
    for (idx, t) in track_list.iter().enumerate() {
        let uri = t.get("uri").and_then(|x| x.as_str()).unwrap_or("");
        let tid = uri.strip_prefix("spotify:track:").unwrap_or("");
        if tid.is_empty() {
            // Local files / unavailable tracks surface with empty URIs;
            // skip rather than inflate playlist_position with holes.
            continue;
        }
        let title = t
            .get("title")
            .and_then(|x| x.as_str())
            .unwrap_or("Unknown")
            .to_string();
        let artist = t
            .get("subtitle")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let duration_ms = t
            .get("duration")
            .and_then(|x| x.as_u64())
            .unwrap_or(0) as u32;
        tracks.push(SpotifyTrack {
            id: tid.to_string(),
            title,
            artist,
            album: None, // embed doesn't carry album metadata
            duration_ms,
            playlist_position: (idx + 1) as u32,
        });
    }

    // Truncation check: if we got exactly the cap AND the entity's total
    // duration is noticeably larger than the sum of visible tracks, the
    // playlist is longer than 50 and we're silently dropping tracks.
    if tracks.len() >= EMBED_TRACKLIST_CAP {
        let total_runtime_ms = entity
            .get("duration")
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        let visible_runtime_ms: u64 =
            tracks.iter().map(|t| t.duration_ms as u64).sum();
        // Allow 1% slack — the entity duration sometimes rounds.
        if total_runtime_ms > visible_runtime_ms + visible_runtime_ms / 100 {
            return Err(EmbedError::Truncated {
                cap: EMBED_TRACKLIST_CAP,
                actual: tracks.len(),
            });
        }
    }

    Ok(SpotifyPlaylist {
        id: id.to_string(),
        name,
        owner,
        tracks,
    })
}

fn extract_next_data(html: &str) -> Option<&str> {
    // The tag is well-formed JSON between the attrs and the closing </script>.
    // Anchoring on the exact id+type keeps us from matching any other
    // <script> tag the page might include.
    let re = Regex::new(
        r#"<script id="__NEXT_DATA__" type="application/json">([\s\S]*?)</script>"#,
    )
    .ok()?;
    re.captures(html)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = r#"<!doctype html><html><body>
<script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"state":{"data":{"entity":{"type":"playlist","name":"Mix","uri":"spotify:playlist:abc","id":"abc","subtitle":"By Jamie","duration":480000,"trackList":[{"uri":"spotify:track:t1","title":"One","subtitle":"Artist A","duration":240000},{"uri":"spotify:track:t2","title":"Two","subtitle":"Artist B, Artist C","duration":240000}]}}}}}}</script>
</body></html>"#;

    const FIXTURE_404: &str = r#"<script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"status":404,"title":"Page not found"}}}</script>"#;

    #[test]
    fn parses_public_playlist() {
        let pl = parse_embed_html(FIXTURE, "abc").unwrap();
        assert_eq!(pl.name, "Mix");
        assert_eq!(pl.owner.as_deref(), Some("Jamie"));
        assert_eq!(pl.tracks.len(), 2);
        assert_eq!(pl.tracks[0].id, "t1");
        assert_eq!(pl.tracks[0].title, "One");
        assert_eq!(pl.tracks[0].artist, "Artist A");
        assert_eq!(pl.tracks[0].duration_ms, 240_000);
        assert_eq!(pl.tracks[0].playlist_position, 1);
        assert_eq!(pl.tracks[1].artist, "Artist B, Artist C");
    }

    #[test]
    fn surfaces_404_as_not_public() {
        let err = parse_embed_html(FIXTURE_404, "xyz").unwrap_err();
        assert!(matches!(err, EmbedError::NotPublic), "got {err:?}");
    }
}
