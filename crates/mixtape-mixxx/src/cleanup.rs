//! Metadata-cleanup assistant: scan the library for fixable issues,
//! report them to the UI, apply user-approved fixes.
//!
//! v0.1 ships the read-only scan only. `apply` is still stubbed because
//! each fix category wants careful UX design before we start mutating
//! the DB (even behind a snapshot). Having `scan` surface the findings
//! lets the user see what Mixtape *would* fix before committing to it.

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    MissingFile,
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

/// Read-only scan. Returns findings grouped by kind, each finding
/// standing in for a set of affected rows (so one "MissingFile"
/// finding = one broken file).
pub fn scan(db: &Db) -> anyhow::Result<Vec<Finding>> {
    let mut out = Vec::new();
    scan_missing_files(db, &mut out)?;
    scan_duplicate_locations(db, &mut out)?;
    scan_empty_artist_or_title(db, &mut out)?;
    scan_missing_bpm_or_key(db, &mut out)?;
    scan_orphan_playlist_tracks(db, &mut out)?;
    scan_stale_history_playlists(db, &mut out)?;
    Ok(out)
}

fn scan_missing_files(db: &Db, out: &mut Vec<Finding>) -> anyhow::Result<()> {
    let mut stmt = db
        .conn()
        .prepare("SELECT id, location FROM track_locations WHERE fs_deleted = 1")?;
    let rows = stmt.query_map([], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (id, loc) = row?;
        out.push(Finding {
            id: format!("missing-file:{id}"),
            kind: FindingKind::MissingFile,
            severity: Severity::High,
            summary: format!("File missing on disk: {loc}"),
            detail: "Mixxx marked this file as fs_deleted. If you moved it, \
                     the fix will try to re-link it. If it's gone, we can \
                     remove the library entry."
                .into(),
            fixes: vec![
                Fix {
                    id: "unlink".into(),
                    label: "Remove from library".into(),
                    description: "Delete the library and track_locations rows."
                        .into(),
                },
                Fix {
                    id: "clear-fs-deleted".into(),
                    label: "Mark as present again".into(),
                    description: "Set fs_deleted=0; use after you've restored \
                                  the file to its original path."
                        .into(),
                },
            ],
        });
    }
    Ok(())
}

fn scan_duplicate_locations(db: &Db, out: &mut Vec<Finding>) -> anyhow::Result<()> {
    // Two or more library rows pointing at the same track_locations.id.
    // Unusual but possible after a corrupted import.
    let mut stmt = db.conn().prepare(
        "SELECT l.location AS loc_id, COUNT(lib.id) AS n \
         FROM library lib \
         JOIN track_locations l ON l.id = lib.location \
         GROUP BY l.id HAVING n > 1",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
    })?;
    for row in rows {
        let (loc_id, n) = row?;
        out.push(Finding {
            id: format!("dup-loc:{loc_id}"),
            kind: FindingKind::DuplicateLocation,
            severity: Severity::Medium,
            summary: format!("{n} library rows share one location row"),
            detail: "Possible import corruption. Keep the oldest library row \
                     and drop the others."
                .into(),
            fixes: vec![Fix {
                id: "collapse-keep-oldest".into(),
                label: "Keep oldest, drop duplicates".into(),
                description: "Keep the lowest library.id for this location, \
                              delete the rest."
                    .into(),
            }],
        });
    }
    Ok(())
}

fn scan_empty_artist_or_title(db: &Db, out: &mut Vec<Finding>) -> anyhow::Result<()> {
    let mut stmt = db.conn().prepare(
        "SELECT lib.id, COALESCE(tl.location,''), \
                COALESCE(lib.artist,''), COALESCE(lib.title,'') \
         FROM library lib LEFT JOIN track_locations tl ON tl.id = lib.location \
         WHERE COALESCE(TRIM(lib.artist),'') = '' \
            OR COALESCE(TRIM(lib.title),'') = ''",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    for row in rows {
        let (id, loc, artist, title) = row?;
        out.push(Finding {
            id: format!("empty-tag:{id}"),
            kind: FindingKind::EmptyArtistOrTitle,
            severity: Severity::Medium,
            summary: format!("Missing artist/title: {loc}"),
            detail: format!(
                "artist={artist:?}, title={title:?}. Rename-from-filename \
                 is the typical fix."
            ),
            fixes: vec![Fix {
                id: "guess-from-filename".into(),
                label: "Guess from filename".into(),
                description: "Parse 'Artist - Title.ext' out of the file name \
                              and fill in whichever field is empty."
                    .into(),
            }],
        });
    }
    Ok(())
}

fn scan_missing_bpm_or_key(db: &Db, out: &mut Vec<Finding>) -> anyhow::Result<()> {
    let count: i64 = db.conn().query_row(
        "SELECT COUNT(*) FROM library \
         WHERE (bpm IS NULL OR bpm = 0) OR (key IS NULL OR key = '')",
        [],
        |r| r.get(0),
    )?;
    if count > 0 {
        out.push(Finding {
            id: "missing-bpm-key".into(),
            kind: FindingKind::MissingBpmOrKey,
            severity: Severity::Low,
            summary: format!("{count} tracks missing BPM or key"),
            detail: "Analyze-and-save in Mixxx fills these in. Mixtape can \
                     queue them for analysis on next launch."
                .into(),
            fixes: vec![Fix {
                id: "queue-analysis".into(),
                label: "Mark for analysis".into(),
                description: "Set needs_verification=1 on the matching \
                              track_locations rows."
                    .into(),
            }],
        });
    }
    Ok(())
}

fn scan_orphan_playlist_tracks(db: &Db, out: &mut Vec<Finding>) -> anyhow::Result<()> {
    let count: i64 = db.conn().query_row(
        "SELECT COUNT(*) FROM PlaylistTracks pt \
         WHERE NOT EXISTS (SELECT 1 FROM library l WHERE l.id = pt.track_id)",
        [],
        |r| r.get(0),
    )?;
    if count > 0 {
        out.push(Finding {
            id: "orphan-pl-tracks".into(),
            kind: FindingKind::OrphanPlaylistTrack,
            severity: Severity::Medium,
            summary: format!("{count} playlist entries point at missing tracks"),
            detail: "Happens after you delete tracks from the library while \
                     they're still in playlists. Safe to drop these rows."
                .into(),
            fixes: vec![Fix {
                id: "drop-orphans".into(),
                label: "Drop orphan playlist rows".into(),
                description: "DELETE FROM PlaylistTracks where the track is gone."
                    .into(),
            }],
        });
    }
    Ok(())
}

fn scan_stale_history_playlists(db: &Db, out: &mut Vec<Finding>) -> anyhow::Result<()> {
    // Mixxx reserves hidden=2 for session-history playlists. Over years
    // these accumulate hundreds of empty / near-empty ones.
    let count: i64 = db.conn().query_row(
        "SELECT COUNT(*) FROM Playlists p \
         WHERE p.hidden = 2 \
           AND (SELECT COUNT(*) FROM PlaylistTracks pt WHERE pt.playlist_id = p.id) <= 1",
        [],
        |r| r.get(0),
    )?;
    if count > 10 {
        // Only surface this when it's actually clutter.
        out.push(Finding {
            id: "stale-history".into(),
            kind: FindingKind::StaleHistoryPlaylist,
            severity: Severity::Low,
            summary: format!("{count} near-empty history playlists"),
            detail: "History playlists with 0 or 1 track that are safe to \
                     prune. We keep your real sets."
                .into(),
            fixes: vec![Fix {
                id: "prune-empty-history".into(),
                label: "Prune empty history".into(),
                description: "DELETE Playlists rows with hidden=2 and ≤1 track."
                    .into(),
            }],
        });
    }
    Ok(())
}

/// Not implemented in v0.1 — the scan surfaces findings; the apply path
/// gets its own design pass.
pub fn apply(_db: &mut Db, _finding_id: &str, _fix_id: &str) -> anyhow::Result<()> {
    anyhow::bail!("apply() not implemented in v0.1 — use the UI to review findings; \
                   apply path lands in v0.2 with explicit undo")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_fixture::*;
    use rusqlite::params;

    fn db_with_fixture() -> Db {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mixxxdb.sqlite");
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(CREATE_TABLES).unwrap();
        // Leak the tempdir so the path survives — tests throw away the Db
        // anyway. The unit test is single-shot.
        std::mem::forget(dir);
        Db { conn, db_path: path }
    }

    #[test]
    fn scan_empty_on_empty_db() {
        let db = db_with_fixture();
        let findings = scan(&db).unwrap();
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn scan_surfaces_missing_file() {
        let db = db_with_fixture();
        db.conn.execute(
            "INSERT INTO track_locations(location, fs_deleted) VALUES ('/gone.m4a', 1)",
            [],
        ).unwrap();
        let findings = scan(&db).unwrap();
        assert!(
            findings.iter().any(|f| f.kind == FindingKind::MissingFile),
            "expected a MissingFile finding; got {findings:?}"
        );
    }

    #[test]
    fn scan_surfaces_empty_tag() {
        let db = db_with_fixture();
        db.conn.execute(
            "INSERT INTO track_locations(location) VALUES ('/x.m4a')",
            [],
        ).unwrap();
        let loc_id: i64 = db.conn.last_insert_rowid();
        db.conn.execute(
            "INSERT INTO library(artist, title, location) VALUES ('', 'Title', ?)",
            params![loc_id],
        ).unwrap();
        let findings = scan(&db).unwrap();
        assert!(findings.iter().any(|f| f.kind == FindingKind::EmptyArtistOrTitle));
    }
}
