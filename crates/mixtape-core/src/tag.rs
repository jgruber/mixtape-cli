//! Write canonical tags to a downloaded audio file.
//!
//! yt-dlp writes its own metadata. We overwrite with what Spotify told us,
//! because that's what the DJ expects to see when Mixxx scans the file.
//! Fields we set: title, artist, album, track number, year (if known),
//! and the `comment` field gets a `mixtape:<spotify-track-id>` marker so
//! the cleanup assistant can recognize files we created.

use std::path::Path;
use crate::SpotifyTrack;

pub fn write(_path: &Path, _track: &SpotifyTrack) -> anyhow::Result<()> {
    anyhow::bail!("not implemented — v0 scaffold")
}

/// The marker string we embed in the `comment` tag.
pub fn mixtape_marker(spotify_track_id: &str) -> String {
    format!("mixtape:{}", spotify_track_id)
}
