//! Fetch a Spotify playlist's track list via the public Web API.

use super::client::SpotifyClient;
use crate::{SpotifyPlaylist, SpotifyTrack};

/// Accept any of:
///   - `https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M`
///   - `https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=…`
///   - `spotify:playlist:37i9dQZF1DXcBWIGoYBM5M`
///   - bare id
pub fn parse_playlist_id(input: &str) -> anyhow::Result<String> {
    let input = input.trim();
    if let Some(rest) = input.strip_prefix("spotify:playlist:") {
        return Ok(rest.to_string());
    }
    if let Ok(u) = url::Url::parse(input) {
        if u.host_str() == Some("open.spotify.com") {
            // path is /playlist/<id> or /embed/playlist/<id>
            let segs: Vec<_> = u.path_segments().map(|s| s.collect()).unwrap_or_default();
            let idx = segs.iter().position(|s| *s == "playlist");
            if let Some(i) = idx {
                if let Some(id) = segs.get(i + 1) {
                    return Ok((*id).to_string());
                }
            }
        }
    }
    // Last resort: looks like a bare base-62 id
    if input.chars().all(|c| c.is_ascii_alphanumeric()) && input.len() >= 16 {
        return Ok(input.to_string());
    }
    anyhow::bail!("couldn't parse a Spotify playlist id from {input:?}");
}

pub async fn fetch_playlist(
    client: &SpotifyClient,
    url_or_id: &str,
) -> anyhow::Result<SpotifyPlaylist> {
    let id = parse_playlist_id(url_or_id)?;

    // First request: playlist metadata + first page of items.
    let fields = "name,owner(display_name),tracks(limit,offset,total,next,items(track(id,name,duration_ms,artists(name),album(name))))";
    let path = format!("playlists/{id}?fields={}", urlencode(fields));
    let v = client.get_json(&path).await?;

    let name = v
        .get("name")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let owner = v
        .get("owner")
        .and_then(|o| o.get("display_name"))
        .and_then(|x| x.as_str())
        .map(|s| s.to_string());

    let mut tracks = Vec::<SpotifyTrack>::new();
    let mut page = v.get("tracks").cloned().unwrap_or(serde_json::Value::Null);
    let mut position = 1u32;

    loop {
        let items = page
            .get("items")
            .and_then(|x| x.as_array())
            .cloned()
            .unwrap_or_default();
        for item in items {
            let Some(t) = item.get("track") else { continue };
            // Local tracks and deleted tracks surface with null fields; skip.
            let Some(tid) = t.get("id").and_then(|x| x.as_str()) else {
                continue;
            };
            let title = t
                .get("name")
                .and_then(|x| x.as_str())
                .unwrap_or("Unknown")
                .to_string();
            let duration_ms = t.get("duration_ms").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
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

            tracks.push(SpotifyTrack {
                id: tid.to_string(),
                title,
                artist,
                album,
                duration_ms,
                playlist_position: position,
            });
            position += 1;
        }

        let Some(next) = page.get("next").and_then(|x| x.as_str()) else {
            break;
        };
        if next.is_empty() {
            break;
        }
        page = client.get_json_url(next).await?;
    }

    Ok(SpotifyPlaylist {
        id,
        name,
        owner,
        tracks,
    })
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}
