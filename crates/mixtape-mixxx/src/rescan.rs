//! Make Mixxx rescan its library folders.
//!
//! Two strategies:
//!   1. `Strategy::Midi` — send a CC to our bundled controller script,
//!      which calls `engine.setValue("[Library]","rescan_library",1)`.
//!      Works while Mixxx is running. Requires the user to have enabled
//!      our controller once in Preferences → Controllers.
//!   2. `Strategy::RelaunchOnStartup` — set `[Library]RescanOnStartup=1`
//!      in `mixxx.cfg` and relaunch Mixxx. Works when Mixxx is closed.
//!      We DO NOT kill a running Mixxx — the DJ may be mid-set.
//!
//! The UI should always prefer Midi and fall back to RelaunchOnStartup
//! with explicit user consent.

use crate::paths::MixxxPaths;

#[derive(Debug, Clone, Copy)]
pub enum Strategy {
    Midi,
    RelaunchOnStartup,
}

#[derive(Debug, Clone, Copy)]
pub enum MixxxRunState {
    Running,
    NotRunning,
    Unknown,
}

pub fn detect_run_state() -> MixxxRunState {
    // TODO: enumerate processes — sysinfo crate on all three OSes.
    MixxxRunState::Unknown
}

pub fn trigger(_paths: &MixxxPaths, _strategy: Strategy) -> anyhow::Result<()> {
    anyhow::bail!("not implemented — v0 scaffold")
}
