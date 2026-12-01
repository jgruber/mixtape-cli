//! Owned connection to `mixxxdb.sqlite` with a snapshot-first write
//! discipline. Every function that mutates must call [`Db::snapshot`]
//! first (or the caller must — enforced by convention, not the type
//! system, sorry).

use std::path::{Path, PathBuf};
use chrono::Local;
use rusqlite::Connection;

pub struct Db {
    pub(crate) conn: Connection,
    pub(crate) db_path: PathBuf,
}

impl Db {
    pub fn open(db_path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = db_path.as_ref().to_path_buf();
        let conn = Connection::open(&path)?;
        Ok(Self { conn, db_path: path })
    }

    /// Copy the live DB to `mixxxdb.sqlite.mixtape-backup-<timestamp>`
    /// next to the original. Returns the backup path. Safe to call while
    /// Mixxx is running (we use SQLite's online backup API).
    pub fn snapshot(&self) -> anyhow::Result<PathBuf> {
        let ts = Local::now().format("%Y%m%d-%H%M%S");
        let backup_path = self.db_path.with_extension(
            format!("sqlite.mixtape-backup-{}", ts),
        );
        let mut dst = Connection::open(&backup_path)?;
        let backup = rusqlite::backup::Backup::new(&self.conn, &mut dst)?;
        backup.run_to_completion(1024, std::time::Duration::from_millis(0), None)?;
        Ok(backup_path)
    }

    pub(crate) fn conn(&self) -> &Connection { &self.conn }
    pub(crate) fn conn_mut(&mut self) -> &mut Connection { &mut self.conn }
}
