//! Metadata-cleanup assistant: scan the library for fixable issues,
//! report them to the UI, apply user-approved fixes.
//!
//! Each finding is a self-contained unit that:
//!   - describes the problem in DJ-friendly language,
//!   - offers one or more fix actions,
//!   - knows how to apply its fix inside a transaction.
//!
//! The UI never writes SQL — it calls [`apply`] with a Finding id.

use crate::db::Db;

#[derive(Debug, Clone, serde::Serialize)]
pub struct Finding {
    pub id: String,
    pub kind: FindingKind,
    pub severity: Severity,
    pub summary: String,
    pub detail: String,
    pub fixes: Vec<Fix>,
}

#[derive(Debug, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity { High, Medium, Low }

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    MissingFile,         // track_locations.fs_deleted=1
    DuplicateLocation,
    EmptyArtistOrTitle,
    MissingBpmOrKey,
    OrphanPlaylistTrack,
    StaleHistoryPlaylist,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Fix {
    pub id: String,
    pub label: String,
    pub description: String,
}

pub fn scan(_db: &Db) -> anyhow::Result<Vec<Finding>> {
    anyhow::bail!("not implemented — v0 scaffold")
}

pub fn apply(_db: &mut Db, _finding_id: &str, _fix_id: &str) -> anyhow::Result<()> {
    anyhow::bail!("not implemented — v0 scaffold")
}
