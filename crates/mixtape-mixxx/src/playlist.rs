//! Create or replace a Mixxx playlist and fill it with a specific order
//! of tracks already in the library.

use std::path::Path;
use crate::db::Db;

/// Set of tracks to put into a playlist, in order. The paths must already
/// exist in `track_locations` (i.e. Mixxx has scanned them).
pub struct PlaylistSpec<'a> {
    pub name: &'a str,
    pub ordered_paths: &'a [std::path::PathBuf],
}

pub struct UpsertResult {
    pub playlist_id: i64,
    pub tracks_written: usize,
    pub tracks_missing: Vec<std::path::PathBuf>,
    pub backup_path: std::path::PathBuf,
}

/// Upsert the playlist and (re)write its tracks in the given order.
///
/// Semantics:
///   - A playlist is identified by `(name, hidden=0)`. If none exists,
///     we create one at the end of the user's playlist list.
///   - If one exists, its tracks are DELETEd and rewritten. We "own" any
///     playlist with our name. If the DJ wants to merge, they rename it.
///   - Paths not found in `track_locations` are returned in
///     `tracks_missing` — caller should trigger a rescan and retry.
pub fn upsert(_db: &mut Db, _spec: PlaylistSpec<'_>) -> anyhow::Result<UpsertResult> {
    anyhow::bail!("not implemented — v0 scaffold")
}

/// Look up `library.id` for a track given its absolute path. Returns
/// `None` if the file hasn't been scanned yet.
pub fn library_id_for_path(_db: &Db, _path: &Path) -> anyhow::Result<Option<i64>> {
    anyhow::bail!("not implemented — v0 scaffold")
}
