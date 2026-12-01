//! Mixxx library DB access and rescan triggering.
//!
//! All DB operations go through [`db::Db`]; it owns a rusqlite connection
//! opened against the user's `mixxxdb.sqlite`. Every write path takes a
//! backup snapshot first (`db::Db::snapshot`).
//!
//! No HTTP, no downloads, no process spawning for anything but Mixxx
//! itself. This crate is the "glue to the DJ's live rig."

pub mod paths;
pub mod db;
pub mod playlist;
pub mod rescan;
pub mod cleanup;

pub use paths::MixxxPaths;
pub use db::Db;
