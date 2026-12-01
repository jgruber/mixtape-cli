//! Create or replace a Mixxx playlist and fill it with a specific order
//! of tracks already in the library.
//!
//! "We own a playlist with our name": the upsert finds `(name, hidden=0)`,
//! deletes any existing `PlaylistTracks` for it, and rewrites them in
//! the caller-supplied order. If the user wants to keep their own curation
//! under the same name, they rename ours — we'll create a fresh one on
//! the next sync.

use std::path::{Path, PathBuf};

use chrono::Local;
use rusqlite::{params, Transaction};

use crate::db::Db;

pub struct PlaylistSpec<'a> {
    pub name: &'a str,
    pub ordered_paths: &'a [PathBuf],
}

#[derive(Debug, Clone)]
pub struct UpsertResult {
    pub playlist_id: i64,
    pub tracks_written: usize,
    pub tracks_missing: Vec<PathBuf>,
    pub backup_path: PathBuf,
    /// True when we created the row; false when we found an existing one
    /// and only rewrote its tracks.
    pub created: bool,
}

/// Upsert the playlist and (re)write its tracks in the given order.
pub fn upsert(db: &mut Db, spec: PlaylistSpec<'_>) -> anyhow::Result<UpsertResult> {
    if spec.name.is_empty() {
        anyhow::bail!("playlist name is empty");
    }
    if spec.name.chars().count() > 48 {
        // Mixxx's VARCHAR(48) will truncate silently — refuse up front
        // so the user sees why.
        anyhow::bail!("playlist name is longer than 48 characters, which Mixxx truncates");
    }
    let ordered: Vec<PathBuf> = spec.ordered_paths.to_vec();
    let name = spec.name.to_string();

    let (result, backup) = db.write_tx(move |tx| {
        let now = Local::now().to_rfc3339();

        // 1. Find or create. `locked = 0` so the user can still edit it
        //    in Mixxx; `hidden = 0` so it shows in the normal playlist
        //    list (not History).
        let (playlist_id, created) = match find_playlist(tx, &name)? {
            Some(id) => (id, false),
            None => {
                tx.execute(
                    "INSERT INTO Playlists(name, position, hidden, date_created, date_modified, locked) \
                     SELECT ?, COALESCE(MAX(position), 0) + 1, 0, ?, ?, 0 FROM Playlists",
                    params![name, now, now],
                )?;
                (tx.last_insert_rowid(), true)
            }
        };

        // 2. Wipe existing tracks for this playlist.
        tx.execute(
            "DELETE FROM PlaylistTracks WHERE playlist_id = ?",
            params![playlist_id],
        )?;

        // 3. Resolve each path to a library.id in order; collect misses.
        let mut tracks_written = 0usize;
        let mut tracks_missing = Vec::<PathBuf>::new();
        let mut insert_stmt = tx.prepare(
            "INSERT INTO PlaylistTracks(playlist_id, track_id, position, pl_datetime_added) \
             VALUES (?, ?, ?, ?)",
        )?;
        for (idx, path) in ordered.iter().enumerate() {
            match library_id_for_path_tx(tx, path)? {
                Some(lib_id) => {
                    insert_stmt.execute(params![
                        playlist_id,
                        lib_id,
                        (idx + 1) as i64,
                        now
                    ])?;
                    tracks_written += 1;
                }
                None => tracks_missing.push(path.clone()),
            }
        }
        drop(insert_stmt);

        // 4. Bump date_modified.
        tx.execute(
            "UPDATE Playlists SET date_modified = ? WHERE id = ?",
            params![now, playlist_id],
        )?;

        Ok(UpsertResultInner {
            playlist_id,
            tracks_written,
            tracks_missing,
            created,
        })
    })?;

    Ok(UpsertResult {
        playlist_id: result.playlist_id,
        tracks_written: result.tracks_written,
        tracks_missing: result.tracks_missing,
        backup_path: backup,
        created: result.created,
    })
}

struct UpsertResultInner {
    playlist_id: i64,
    tracks_written: usize,
    tracks_missing: Vec<PathBuf>,
    created: bool,
}

/// Look up `library.id` for a track given its absolute path. Returns
/// `None` if the file hasn't been scanned yet.
pub fn library_id_for_path(db: &Db, path: &Path) -> anyhow::Result<Option<i64>> {
    library_id_for_path_conn(db.conn(), path)
}

fn library_id_for_path_tx(tx: &Transaction<'_>, path: &Path) -> anyhow::Result<Option<i64>> {
    library_id_for_path_conn(tx, path)
}

fn library_id_for_path_conn(
    conn: &rusqlite::Connection,
    path: &Path,
) -> anyhow::Result<Option<i64>> {
    // Mixxx historically stored paths with the OS-native separator on
    // Linux/macOS and forward slashes on Windows. We try the path as
    // given first, then its forward-slash form as a fallback.
    let as_given = path.to_string_lossy().into_owned();
    let as_fwd = as_given.replace('\\', "/");

    let mut stmt = conn.prepare_cached(
        "SELECT l.id FROM library l \
         JOIN track_locations tl ON tl.id = l.location \
         WHERE tl.location = ? LIMIT 1",
    )?;
    if let Some(id) = stmt
        .query_row(params![as_given], |r| r.get::<_, i64>(0))
        .optional()?
    {
        return Ok(Some(id));
    }
    if as_fwd != as_given {
        if let Some(id) = stmt
            .query_row(params![as_fwd], |r| r.get::<_, i64>(0))
            .optional()?
        {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

fn find_playlist(tx: &Transaction<'_>, name: &str) -> anyhow::Result<Option<i64>> {
    let id = tx
        .query_row(
            "SELECT id FROM Playlists WHERE name = ? AND hidden = 0 LIMIT 1",
            params![name],
            |r| r.get::<_, i64>(0),
        )
        .optional()?;
    Ok(id)
}

use rusqlite::OptionalExtension;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_fixture::*;
    use tempfile::TempDir;

    /// Build a Db whose `db_path` points inside a tempdir, so `snapshot`
    /// writes somewhere real. The actual connection is in-memory.
    fn db_with_fixture() -> (Db, TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mixxxdb.sqlite");
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(CREATE_TABLES).unwrap();
        let db = Db {
            conn,
            db_path: path,
        };
        (db, dir)
    }

    #[test]
    fn upsert_creates_and_fills_in_order() {
        let (mut db, _dir) = db_with_fixture();
        let ids = seed_tracks(&db.conn, &["/music/a.m4a", "/music/b.m4a", "/music/c.m4a"]);
        assert_eq!(ids.len(), 3);

        let paths = vec![
            PathBuf::from("/music/c.m4a"),
            PathBuf::from("/music/a.m4a"),
            PathBuf::from("/music/b.m4a"),
        ];
        let result = upsert(
            &mut db,
            PlaylistSpec {
                name: "Set Friday",
                ordered_paths: &paths,
            },
        )
        .unwrap();

        assert!(result.created);
        assert_eq!(result.tracks_written, 3);
        assert!(result.tracks_missing.is_empty());
        assert!(result.backup_path.exists());

        // Verify order was preserved.
        let order: Vec<(i64, i64)> = db
            .conn
            .prepare("SELECT position, track_id FROM PlaylistTracks WHERE playlist_id = ? ORDER BY position")
            .unwrap()
            .query_map(params![result.playlist_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(order.len(), 3);
        assert_eq!(order[0].0, 1);
        assert_eq!(order[1].0, 2);
        assert_eq!(order[2].0, 3);
        // positions map c, a, b -> ids[2], ids[0], ids[1]
        assert_eq!(order[0].1, ids[2]);
        assert_eq!(order[1].1, ids[0]);
        assert_eq!(order[2].1, ids[1]);
    }

    #[test]
    fn upsert_wipes_and_rewrites_on_second_call() {
        let (mut db, _dir) = db_with_fixture();
        let _ids = seed_tracks(&db.conn, &["/a.m4a", "/b.m4a"]);
        let name = "Rewrite";
        let first = upsert(
            &mut db,
            PlaylistSpec {
                name,
                ordered_paths: &[PathBuf::from("/a.m4a"), PathBuf::from("/b.m4a")],
            },
        )
        .unwrap();
        assert!(first.created);

        let second = upsert(
            &mut db,
            PlaylistSpec {
                name,
                ordered_paths: &[PathBuf::from("/b.m4a")],
            },
        )
        .unwrap();
        assert!(!second.created);
        assert_eq!(second.playlist_id, first.playlist_id);
        assert_eq!(second.tracks_written, 1);

        let count: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM PlaylistTracks WHERE playlist_id = ?",
                params![second.playlist_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn upsert_reports_missing_paths_but_still_writes_the_rest() {
        let (mut db, _dir) = db_with_fixture();
        let _ = seed_tracks(&db.conn, &["/known.m4a"]);
        let paths = vec![PathBuf::from("/known.m4a"), PathBuf::from("/unknown.m4a")];
        let r = upsert(
            &mut db,
            PlaylistSpec {
                name: "Partial",
                ordered_paths: &paths,
            },
        )
        .unwrap();
        assert_eq!(r.tracks_written, 1);
        assert_eq!(r.tracks_missing, vec![PathBuf::from("/unknown.m4a")]);
    }

    #[test]
    fn upsert_rejects_too_long_name() {
        let (mut db, _dir) = db_with_fixture();
        let long = "x".repeat(49);
        let err = upsert(
            &mut db,
            PlaylistSpec {
                name: &long,
                ordered_paths: &[],
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("48"));
    }
}
