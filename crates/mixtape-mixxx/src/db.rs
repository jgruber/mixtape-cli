//! Owned connection to `mixxxdb.sqlite` with a snapshot-first write
//! discipline.
//!
//! Safety invariants (enforced by convention + a few runtime checks):
//!   * Every write path MUST call [`Db::snapshot`] first, or run through
//!     [`Db::write_tx`] which does it implicitly.
//!   * Mixxx reserves the right to hold exclusive write locks while it's
//!     running. We only ever write to `Playlists` and `PlaylistTracks`;
//!     SQLite handles concurrent reads/writes via WAL and these two
//!     tables aren't part of the hot path. For any other mutation we
//!     check [`Db::is_mixxx_running`] first.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Local;
use rusqlite::{Connection, OpenFlags};

/// Name of the per-session lock file Mixxx creates in its settings dir.
/// Observed on Mixxx 2.4+ on Linux and Windows. We only use it as a
/// *hint* — SQLite's own busy-timeout handles the actual contention.
const MIXXX_LOCK_FILENAMES: &[&str] = &["mixxxdb.sqlite-journal", "mixxx.lck", "mixxx.lock"];

pub struct Db {
    pub(crate) conn: Connection,
    pub(crate) db_path: PathBuf,
}

impl Db {
    /// Open the DB in read-write mode. Enables WAL journal (Mixxx uses
    /// WAL in recent versions; this is a no-op if already set) and a
    /// 5-second busy timeout so we yield to Mixxx on brief lock holds.
    pub fn open(db_path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = db_path.as_ref().to_path_buf();
        let conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_URI,
        )?;
        conn.busy_timeout(Duration::from_secs(5))?;
        // Don't force WAL — Mixxx owns the journal mode; respect theirs.
        Ok(Self {
            conn,
            db_path: path,
        })
    }

    /// Read-only variant for the scan/report path.
    pub fn open_readonly(db_path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = db_path.as_ref().to_path_buf();
        let conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        )?;
        conn.busy_timeout(Duration::from_secs(5))?;
        Ok(Self {
            conn,
            db_path: path,
        })
    }

    /// Where the DB file lives — handy for siblings like `mixxx.cfg`.
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Hint: does Mixxx look like it's currently running against this
    /// DB? We check for the presence of any known lock-file sibling.
    /// False negatives are possible; callers should treat this as
    /// advisory, not authoritative.
    pub fn is_mixxx_running(&self) -> bool {
        let Some(parent) = self.db_path.parent() else {
            return false;
        };
        MIXXX_LOCK_FILENAMES.iter().any(|f| parent.join(f).exists())
    }

    /// Copy the live DB to `mixxxdb.sqlite.mixtape-backup-<timestamp>`
    /// next to the original. Uses SQLite's online backup API, so safe
    /// to call while Mixxx is running.
    pub fn snapshot(&self) -> anyhow::Result<PathBuf> {
        let ts = Local::now().format("%Y%m%d-%H%M%S");
        // `.with_extension` replaces the entire extension; we want to
        // *append*. Build it explicitly.
        let backup_path = {
            let mut p = self.db_path.clone().into_os_string();
            p.push(format!(".mixtape-backup-{}", ts));
            PathBuf::from(p)
        };
        let mut dst = Connection::open(&backup_path)?;
        let backup = rusqlite::backup::Backup::new(&self.conn, &mut dst)?;
        backup.run_to_completion(1024, Duration::from_millis(0), None)?;
        Ok(backup_path)
    }

    /// Run a closure inside a backup-first transaction. If the closure
    /// returns Err, the transaction rolls back; the backup stays on
    /// disk either way (it's a pre-change snapshot).
    pub fn write_tx<R>(
        &mut self,
        f: impl FnOnce(&rusqlite::Transaction<'_>) -> anyhow::Result<R>,
    ) -> anyhow::Result<(R, PathBuf)> {
        let backup = self.snapshot()?;
        let tx = self.conn.transaction()?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok((out, backup))
    }

    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }
}

#[cfg(test)]
pub(crate) mod test_fixture {
    //! A minimal Mixxx schema we can build an in-memory DB with. Only
    //! the tables and columns we touch — enough to exercise our writes
    //! and reads without carrying all of Mixxx's ~40-table schema.

    use rusqlite::Connection;

    pub const CREATE_TABLES: &str = r#"
        CREATE TABLE track_locations (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            location VARCHAR(512) UNIQUE,
            filename VARCHAR(512),
            directory VARCHAR(512),
            filesize INTEGER,
            fs_deleted INTEGER DEFAULT 0,
            needs_verification INTEGER DEFAULT 0
        );
        CREATE TABLE library (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            artist TEXT,
            title TEXT,
            album TEXT,
            genre TEXT,
            bpm REAL,
            key TEXT,
            location INTEGER REFERENCES track_locations(id)
        );
        CREATE TABLE Playlists (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name VARCHAR(48),
            position INTEGER,
            hidden INTEGER NOT NULL DEFAULT 0,
            date_created DATETIME,
            date_modified DATETIME,
            locked INTEGER DEFAULT 0
        );
        CREATE TABLE PlaylistTracks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            playlist_id INTEGER REFERENCES Playlists(id),
            track_id INTEGER REFERENCES library(id),
            position INTEGER,
            pl_datetime_added
        );
    "#;

    pub fn fresh_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        // Match real Mixxx behavior: FKs declared in the schema but
        // not enforced, so orphan PlaylistTracks (etc.) can exist and
        // be cleaned up.
        conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        conn.execute_batch(CREATE_TABLES).unwrap();
        conn
    }

    /// Seed a few tracks: inserts both `track_locations` and `library`
    /// rows. Returns their library ids, in input order.
    pub fn seed_tracks(conn: &Connection, paths: &[&str]) -> Vec<i64> {
        let mut ids = Vec::new();
        for (i, p) in paths.iter().enumerate() {
            conn.execute(
                "INSERT INTO track_locations(location, filename, directory) VALUES (?, ?, ?)",
                rusqlite::params![p, p, p],
            )
            .unwrap();
            let loc_id: i64 = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO library(artist, title, bpm, key, location) VALUES (?, ?, ?, ?, ?)",
                rusqlite::params![
                    format!("Artist{i}"),
                    format!("Title{i}"),
                    if i % 2 == 0 { Some(120.0f64) } else { None },
                    if i % 2 == 0 { Some("Am") } else { None },
                    loc_id
                ],
            )
            .unwrap();
            ids.push(conn.last_insert_rowid());
        }
        ids
    }
}
