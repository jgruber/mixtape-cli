//! Metadata-cleanup assistant: scan the library for fixable issues,
//! report them to the UI, apply user-approved fixes.
//!
//! `scan` is read-only and safe to run while Mixxx is open.
//! `apply` mutates — it goes through [`Db::write_tx`], which takes a
//! `mixxxdb.sqlite.mixtape-backup-<ts>` snapshot before every change,
//! so rolling back is as simple as moving the backup over the live
//! file. All fixes are single transactions; a failure half-way leaves
//! the DB untouched.

use std::path::PathBuf;

use rusqlite::params;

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
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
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
                    description: "Delete the library and track_locations rows.".into(),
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
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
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
                description: "DELETE FROM PlaylistTracks where the track is gone.".into(),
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
                description: "DELETE Playlists rows with hidden=2 and ≤1 track.".into(),
            }],
        });
    }
    Ok(())
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ApplyResult {
    pub finding_id: String,
    pub fix_id: String,
    pub rows_affected: usize,
    pub backup_path: PathBuf,
    /// Per-row context when useful — e.g. what artist/title we parsed
    /// from a filename, or the ids of rows deleted.
    pub notes: Vec<String>,
}

/// Dispatch a user-approved fix. `finding_id` must match one returned
/// by [`scan`]; `fix_id` must be one of the `fixes` listed on that
/// finding. Every mutation runs behind [`Db::write_tx`].
pub fn apply(db: &mut Db, finding_id: &str, fix_id: &str) -> anyhow::Result<ApplyResult> {
    let (prefix, row_id_opt) = parse_finding_id(finding_id);

    let ((rows_affected, notes), backup) = db.write_tx(|tx| {
        match (prefix, fix_id) {
            // ---------- MissingFile ----------
            ("missing-file", "unlink") => {
                let loc_id = row_id_opt.ok_or_else(||
                    anyhow::anyhow!("missing-file:unlink needs a location id"))?;
                // Collect library ids pointing at this location — we
                // need them to drop their PlaylistTracks too.
                let lib_ids: Vec<i64> = tx
                    .prepare("SELECT id FROM library WHERE location = ?")?
                    .query_map(params![loc_id], |r| r.get::<_, i64>(0))?
                    .collect::<Result<_, _>>()?;
                let mut affected = 0usize;
                for lib_id in &lib_ids {
                    affected += tx.execute(
                        "DELETE FROM PlaylistTracks WHERE track_id = ?",
                        params![lib_id],
                    )?;
                }
                for lib_id in &lib_ids {
                    affected += tx.execute(
                        "DELETE FROM library WHERE id = ?",
                        params![lib_id],
                    )?;
                }
                affected += tx.execute(
                    "DELETE FROM track_locations WHERE id = ?",
                    params![loc_id],
                )?;
                Ok((affected, vec![format!("removed {} library row(s)", lib_ids.len())]))
            }
            ("missing-file", "clear-fs-deleted") => {
                let loc_id = row_id_opt.ok_or_else(||
                    anyhow::anyhow!("missing-file:clear-fs-deleted needs a location id"))?;
                let n = tx.execute(
                    "UPDATE track_locations SET fs_deleted = 0 WHERE id = ?",
                    params![loc_id],
                )?;
                Ok((n, vec![]))
            }

            // ---------- DuplicateLocation ----------
            ("dup-loc", "collapse-keep-oldest") => {
                let loc_id = row_id_opt.ok_or_else(||
                    anyhow::anyhow!("dup-loc:collapse-keep-oldest needs a location id"))?;
                let ids: Vec<i64> = tx
                    .prepare("SELECT id FROM library WHERE location = ? ORDER BY id ASC")?
                    .query_map(params![loc_id], |r| r.get::<_, i64>(0))?
                    .collect::<Result<_, _>>()?;
                if ids.len() < 2 {
                    return Ok((0, vec!["no duplicates present".into()]));
                }
                let keeper = ids[0];
                let drops = &ids[1..];
                let mut affected = 0usize;
                for &drop_id in drops {
                    // Re-point playlist refs to the keeper first.
                    affected += tx.execute(
                        "UPDATE PlaylistTracks SET track_id = ? WHERE track_id = ?",
                        params![keeper, drop_id],
                    )?;
                    affected += tx.execute(
                        "DELETE FROM library WHERE id = ?",
                        params![drop_id],
                    )?;
                }
                Ok((affected, vec![format!("kept library id {keeper}, dropped {}", drops.len())]))
            }

            // ---------- EmptyArtistOrTitle ----------
            ("empty-tag", "guess-from-filename") => {
                let lib_id = row_id_opt.ok_or_else(||
                    anyhow::anyhow!("empty-tag:guess-from-filename needs a library id"))?;
                // Pull the filename + current artist/title so we only
                // fill blanks, never overwrite real data.
                let row: Option<(String, Option<String>, Option<String>)> = tx
                    .query_row(
                        "SELECT tl.filename, lib.artist, lib.title \
                         FROM library lib JOIN track_locations tl ON tl.id = lib.location \
                         WHERE lib.id = ?",
                        params![lib_id],
                        |r| Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, Option<String>>(2)?,
                        )),
                    )
                    .ok();
                let Some((filename, artist, title)) = row else {
                    return Ok((0, vec!["row disappeared between scan and apply".into()]));
                };
                let Some((guess_artist, guess_title)) = parse_artist_title(&filename) else {
                    return Ok((0, vec![format!("could not parse '{filename}' as Artist - Title")]));
                };
                // Blank = None-or-trimmed-empty.
                let blank = |v: &Option<String>| v.as_deref().map(|s| s.trim().is_empty()).unwrap_or(true);
                let new_artist = if blank(&artist) { Some(guess_artist.clone()) } else { artist };
                let new_title  = if blank(&title)  { Some(guess_title.clone())  } else { title  };
                let n = tx.execute(
                    "UPDATE library SET artist = ?, title = ? WHERE id = ?",
                    params![new_artist, new_title, lib_id],
                )?;
                Ok((n, vec![format!("parsed: artist='{guess_artist}' title='{guess_title}'")]))
            }

            // ---------- MissingBpmOrKey ----------
            ("missing-bpm-key", "queue-analysis") => {
                // Flip needs_verification=1 on the matching
                // track_locations so Mixxx re-runs its analyzer.
                let n = tx.execute(
                    "UPDATE track_locations SET needs_verification = 1 \
                     WHERE id IN ( \
                         SELECT location FROM library \
                         WHERE (bpm IS NULL OR bpm = 0) \
                            OR (key IS NULL OR key = '') \
                     )",
                    [],
                )?;
                Ok((n, vec![format!("queued {n} tracks for Mixxx analysis")]))
            }

            // ---------- OrphanPlaylistTrack ----------
            ("orphan-pl-tracks", "drop-orphans") => {
                let n = tx.execute(
                    "DELETE FROM PlaylistTracks \
                     WHERE NOT EXISTS (SELECT 1 FROM library l WHERE l.id = PlaylistTracks.track_id)",
                    [],
                )?;
                Ok((n, vec![]))
            }

            // ---------- StaleHistoryPlaylist ----------
            ("stale-history", "prune-empty-history") => {
                // Delete PlaylistTracks first (we might have 0 or 1
                // entries), then the Playlists rows themselves.
                let ids: Vec<i64> = tx
                    .prepare(
                        "SELECT p.id FROM Playlists p \
                         WHERE p.hidden = 2 \
                           AND (SELECT COUNT(*) FROM PlaylistTracks pt WHERE pt.playlist_id = p.id) <= 1"
                    )?
                    .query_map([], |r| r.get::<_, i64>(0))?
                    .collect::<Result<_, _>>()?;
                let mut affected = 0usize;
                for &pl_id in &ids {
                    affected += tx.execute(
                        "DELETE FROM PlaylistTracks WHERE playlist_id = ?",
                        params![pl_id],
                    )?;
                    affected += tx.execute(
                        "DELETE FROM Playlists WHERE id = ?",
                        params![pl_id],
                    )?;
                }
                Ok((affected, vec![format!("pruned {} history playlist(s)", ids.len())]))
            }

            _ => anyhow::bail!("unknown finding/fix combination: {prefix}:{fix_id}"),
        }
    })?;

    Ok(ApplyResult {
        finding_id: finding_id.to_string(),
        fix_id: fix_id.to_string(),
        rows_affected,
        backup_path: backup,
        notes,
    })
}

/// Split `"missing-file:123"` → (`"missing-file"`, Some(123)). For
/// aggregate findings like `"missing-bpm-key"` the id part is absent.
fn parse_finding_id(id: &str) -> (&str, Option<i64>) {
    match id.split_once(':') {
        Some((prefix, rest)) => (prefix, rest.parse().ok()),
        None => (id, None),
    }
}

/// Parse `"Artist - Title.ext"` style filenames. Picks the LAST
/// `" - "` separator, so artist names containing " - " survive. The
/// extension is stripped. Returns `None` if the shape doesn't match.
fn parse_artist_title(filename: &str) -> Option<(String, String)> {
    // Strip the extension.
    let stem = filename
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(filename);
    // Also strip a leading track number like "01 - " or "01. ".
    let stem = {
        let bytes = stem.as_bytes();
        let num_end = bytes
            .iter()
            .position(|b| !b.is_ascii_digit() && *b != b' ')
            .unwrap_or(0);
        let rest = &stem[num_end..];
        rest.trim_start_matches([' ', '-', '.', '_']).trim()
    };
    let (artist, title) = stem.rsplit_once(" - ")?;
    let artist = artist.trim();
    let title = title.trim();
    if artist.is_empty() || title.is_empty() {
        return None;
    }
    Some((artist.to_string(), title.to_string()))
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
        conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        conn.execute_batch(CREATE_TABLES).unwrap();
        std::mem::forget(dir);
        Db {
            conn,
            db_path: path,
        }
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
        db.conn
            .execute(
                "INSERT INTO track_locations(location, fs_deleted) VALUES ('/gone.m4a', 1)",
                [],
            )
            .unwrap();
        let findings = scan(&db).unwrap();
        assert!(
            findings.iter().any(|f| f.kind == FindingKind::MissingFile),
            "expected a MissingFile finding; got {findings:?}"
        );
    }

    #[test]
    fn scan_surfaces_empty_tag() {
        let db = db_with_fixture();
        db.conn
            .execute(
                "INSERT INTO track_locations(location) VALUES ('/x.m4a')",
                [],
            )
            .unwrap();
        let loc_id: i64 = db.conn.last_insert_rowid();
        db.conn
            .execute(
                "INSERT INTO library(artist, title, location) VALUES ('', 'Title', ?)",
                params![loc_id],
            )
            .unwrap();
        let findings = scan(&db).unwrap();
        assert!(findings
            .iter()
            .any(|f| f.kind == FindingKind::EmptyArtistOrTitle));
    }

    // ---------- parse_artist_title ----------

    #[test]
    fn parse_simple_artist_title() {
        let (a, t) = parse_artist_title("Jamie Miller - Babydoll.m4a").unwrap();
        assert_eq!(a, "Jamie Miller");
        assert_eq!(t, "Babydoll");
    }

    #[test]
    fn parse_strips_track_number_prefix() {
        let (a, t) = parse_artist_title("01 - Beatles - Let It Be.mp3").unwrap();
        assert_eq!(a, "Beatles");
        assert_eq!(t, "Let It Be");
    }

    #[test]
    fn parse_picks_last_separator_so_dashed_artists_survive() {
        let (a, t) = parse_artist_title("Earth-Wind-and-Fire - September.flac").unwrap();
        assert_eq!(a, "Earth-Wind-and-Fire");
        assert_eq!(t, "September");
    }

    #[test]
    fn parse_returns_none_when_no_separator() {
        assert!(parse_artist_title("mysteriously_untitled.m4a").is_none());
    }

    // ---------- apply paths ----------

    #[test]
    fn apply_empty_tag_from_filename() {
        let mut db = db_with_fixture();
        db.conn.execute(
            "INSERT INTO track_locations(location, filename) VALUES ('/x.m4a', 'Dua Lipa - Levitating.m4a')",
            [],
        ).unwrap();
        let loc_id = db.conn.last_insert_rowid();
        db.conn
            .execute(
                "INSERT INTO library(artist, title, location) VALUES ('', NULL, ?)",
                params![loc_id],
            )
            .unwrap();
        let lib_id = db.conn.last_insert_rowid();

        let r = apply(
            &mut db,
            &format!("empty-tag:{lib_id}"),
            "guess-from-filename",
        )
        .unwrap();
        assert_eq!(r.rows_affected, 1);
        assert!(r.backup_path.exists());

        let (artist, title): (String, String) = db
            .conn
            .query_row(
                "SELECT artist, title FROM library WHERE id = ?",
                params![lib_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(artist, "Dua Lipa");
        assert_eq!(title, "Levitating");
    }

    #[test]
    fn apply_empty_tag_doesnt_overwrite_existing_values() {
        let mut db = db_with_fixture();
        db.conn.execute(
            "INSERT INTO track_locations(location, filename) VALUES ('/y.m4a', 'Bad Guess - Whatever.m4a')",
            [],
        ).unwrap();
        let loc_id = db.conn.last_insert_rowid();
        // Artist is already set — we should ONLY fill the empty title.
        db.conn
            .execute(
                "INSERT INTO library(artist, title, location) VALUES ('Real Artist', '', ?)",
                params![loc_id],
            )
            .unwrap();
        let lib_id = db.conn.last_insert_rowid();

        apply(
            &mut db,
            &format!("empty-tag:{lib_id}"),
            "guess-from-filename",
        )
        .unwrap();

        let (artist, title): (String, String) = db
            .conn
            .query_row(
                "SELECT artist, title FROM library WHERE id = ?",
                params![lib_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(artist, "Real Artist");
        assert_eq!(title, "Whatever");
    }

    #[test]
    fn apply_missing_file_unlink_cascades_to_playlists() {
        let mut db = db_with_fixture();
        db.conn
            .execute(
                "INSERT INTO track_locations(location, fs_deleted) VALUES ('/gone.m4a', 1)",
                [],
            )
            .unwrap();
        let loc_id = db.conn.last_insert_rowid();
        db.conn
            .execute(
                "INSERT INTO library(artist, title, location) VALUES ('A', 'T', ?)",
                params![loc_id],
            )
            .unwrap();
        let lib_id = db.conn.last_insert_rowid();
        db.conn
            .execute(
                "INSERT INTO Playlists(name, position, hidden) VALUES ('p', 1, 0)",
                [],
            )
            .unwrap();
        let pl_id = db.conn.last_insert_rowid();
        db.conn
            .execute(
                "INSERT INTO PlaylistTracks(playlist_id, track_id, position) VALUES (?, ?, 1)",
                params![pl_id, lib_id],
            )
            .unwrap();

        apply(&mut db, &format!("missing-file:{loc_id}"), "unlink").unwrap();

        // All three row sets should be gone.
        let counts: (i64, i64, i64) = db
            .conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM track_locations), \
                    (SELECT COUNT(*) FROM library), \
                    (SELECT COUNT(*) FROM PlaylistTracks)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(counts, (0, 0, 0), "cascaded delete should wipe all three");
    }

    #[test]
    fn apply_bpm_queue_flags_needs_verification() {
        let mut db = db_with_fixture();
        db.conn
            .execute(
                "INSERT INTO track_locations(location, filename, needs_verification) \
             VALUES ('/a.m4a', 'a.m4a', 0)",
                [],
            )
            .unwrap();
        let loc_id = db.conn.last_insert_rowid();
        db.conn
            .execute(
                "INSERT INTO library(artist, title, bpm, key, location) VALUES ('A','T',0,'',?)",
                params![loc_id],
            )
            .unwrap();

        let r = apply(&mut db, "missing-bpm-key", "queue-analysis").unwrap();
        assert_eq!(r.rows_affected, 1);

        let nv: i64 = db
            .conn
            .query_row(
                "SELECT needs_verification FROM track_locations WHERE id = ?",
                params![loc_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(nv, 1);
    }

    #[test]
    fn apply_orphan_pl_tracks() {
        let mut db = db_with_fixture();
        db.conn
            .execute(
                "INSERT INTO Playlists(name, position, hidden) VALUES ('p', 1, 0)",
                [],
            )
            .unwrap();
        let pl_id = db.conn.last_insert_rowid();
        // Orphan: track_id 999 doesn't exist in library.
        db.conn
            .execute(
                "INSERT INTO PlaylistTracks(playlist_id, track_id, position) VALUES (?, 999, 1)",
                params![pl_id],
            )
            .unwrap();

        let r = apply(&mut db, "orphan-pl-tracks", "drop-orphans").unwrap();
        assert_eq!(r.rows_affected, 1);
        let count: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM PlaylistTracks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
}
