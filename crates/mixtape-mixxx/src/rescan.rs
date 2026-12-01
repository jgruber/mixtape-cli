//! Make Mixxx rescan its library folders.
//!
//! Two strategies:
//!   1. [`Strategy::Midi`] — send a CC to our bundled controller script,
//!      which calls `engine.setValue("[Library]","rescan_library",1)`.
//!      Works while Mixxx is running. Not implemented in v0.1; stubbed
//!      so the API shape exists for the UI to call.
//!   2. [`Strategy::RelaunchOnStartup`] — set `[Library]RescanOnStartup=1`
//!      in `mixxx.cfg` and (optionally) launch Mixxx. Works when Mixxx
//!      is closed. We do NOT kill a running Mixxx.
//!
//! The UI should always prefer Midi and fall back to RelaunchOnStartup
//! with explicit user consent.

use std::path::{Path, PathBuf};

use crate::paths::MixxxPaths;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

/// Best-effort check for Mixxx running against this settings dir. Uses
/// lock-file sniffing (same approach as [`crate::Db::is_mixxx_running`]).
pub fn detect_run_state(paths: &MixxxPaths) -> MixxxRunState {
    for name in ["mixxxdb.sqlite-journal", "mixxx.lck", "mixxx.lock"] {
        if paths.settings_dir.join(name).exists() {
            return MixxxRunState::Running;
        }
    }
    // Absence of a lock file is a strong (but not absolute) signal
    // Mixxx isn't running, so report NotRunning.
    MixxxRunState::NotRunning
}

#[derive(Debug, Clone)]
pub struct TriggerResult {
    pub strategy: Strategy,
    /// For [`Strategy::RelaunchOnStartup`], the path to the `mixxx.cfg`
    /// we edited.
    pub config_path: Option<PathBuf>,
    /// For [`Strategy::RelaunchOnStartup`], whether we launched Mixxx
    /// ourselves. If `launch_binary` was `None` we only stage the flag
    /// and leave launching to the user.
    pub launched: bool,
}

pub fn trigger(
    paths: &MixxxPaths,
    strategy: Strategy,
    launch_binary: Option<&Path>,
) -> anyhow::Result<TriggerResult> {
    match strategy {
        Strategy::Midi => {
            anyhow::bail!(
                "MIDI rescan is not implemented in v0.1 — use \
                 Strategy::RelaunchOnStartup with Mixxx closed"
            )
        }
        Strategy::RelaunchOnStartup => {
            if matches!(detect_run_state(paths), MixxxRunState::Running) {
                anyhow::bail!(
                    "Mixxx appears to be running — close it first before \
                     relaunching with rescan-on-startup"
                );
            }
            set_rescan_on_startup(&paths.config_path)?;
            let launched = if let Some(bin) = launch_binary {
                spawn_mixxx(bin)?;
                true
            } else {
                false
            };
            Ok(TriggerResult {
                strategy,
                config_path: Some(paths.config_path.clone()),
                launched,
            })
        }
    }
}

/// Patch `mixxx.cfg` so `[Library] RescanOnStartup=1` is set. Preserves
/// every other section, key, and comment. Creates the file if it's
/// missing.
fn set_rescan_on_startup(config_path: &Path) -> anyhow::Result<()> {
    let text = if config_path.exists() {
        std::fs::read_to_string(config_path)?
    } else {
        String::new()
    };
    let patched = patch_cfg(&text, "[Library]", "RescanOnStartup", "1");
    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Atomic write: tmp + rename, so a crash mid-write doesn't corrupt
    // mixxx.cfg.
    let tmp = config_path.with_extension("cfg.mixtape.partial");
    std::fs::write(&tmp, patched)?;
    std::fs::rename(&tmp, config_path)?;
    Ok(())
}

/// Minimal `mixxx.cfg` INI patcher. Mixxx uses Qt's QSettings format,
/// which on Linux is a near-vanilla INI — `[Section]` headers plus
/// `key=value` lines. Comments use `#`. We:
///   * find the named section, or append it;
///   * within it, find the named key and overwrite its value, or
///     append the key at the end of the section.
pub(crate) fn patch_cfg(input: &str, section: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = input.lines().map(String::from).collect();
    let header = section.to_string();
    let section_start = lines.iter().position(|l| l.trim() == header);

    let Some(start) = section_start else {
        // Append a fresh section at the end.
        if !lines.is_empty() && !lines.last().unwrap().trim().is_empty() {
            lines.push(String::new());
        }
        lines.push(header);
        lines.push(format!("{key}={value}"));
        return lines.join("\n") + "\n";
    };

    // End = index of the next section header, or end of file.
    let end = lines
        .iter()
        .enumerate()
        .skip(start + 1)
        .find(|(_, l)| l.trim().starts_with('[') && l.trim().ends_with(']'))
        .map(|(i, _)| i)
        .unwrap_or(lines.len());

    let prefix = format!("{key}=");
    let key_line = lines[start + 1..end]
        .iter()
        .position(|l| l.trim_start().starts_with(&prefix))
        .map(|p| start + 1 + p);

    match key_line {
        Some(idx) => lines[idx] = format!("{key}={value}"),
        None => lines.insert(end, format!("{key}={value}")),
    }
    lines.join("\n") + "\n"
}

fn spawn_mixxx(bin: &Path) -> anyhow::Result<()> {
    // Detach so our process doesn't block on Mixxx's lifetime. We also
    // don't try to capture its stdout — Mixxx is a GUI app.
    use std::process::Command;
    #[cfg(unix)]
    {
        Command::new(bin).spawn()?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS so no console gets attached.
        const DETACHED_PROCESS: u32 = 0x00000008;
        Command::new(bin)
            .creation_flags(DETACHED_PROCESS)
            .spawn()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_cfg_appends_section_when_missing() {
        let out = patch_cfg("[General]\nName=Foo\n", "[Library]", "RescanOnStartup", "1");
        assert!(out.contains("[Library]"));
        assert!(out.contains("RescanOnStartup=1"));
        // Didn't clobber the pre-existing section.
        assert!(out.contains("[General]"));
        assert!(out.contains("Name=Foo"));
    }

    #[test]
    fn patch_cfg_overwrites_existing_key_in_section() {
        let input = "[Library]\nRescanOnStartup=0\nSupportedFileExtensions=mp3\n";
        let out = patch_cfg(input, "[Library]", "RescanOnStartup", "1");
        assert!(out.contains("RescanOnStartup=1"));
        assert!(!out.contains("RescanOnStartup=0"));
        // Preserves sibling keys.
        assert!(out.contains("SupportedFileExtensions=mp3"));
    }

    #[test]
    fn patch_cfg_adds_key_inside_existing_section() {
        let input = "[Library]\nSomeOther=value\n[Controls]\nWhatever=1\n";
        let out = patch_cfg(input, "[Library]", "RescanOnStartup", "1");
        // RescanOnStartup should be inside [Library], before [Controls].
        let r = out.find("RescanOnStartup").unwrap();
        let c = out.find("[Controls]").unwrap();
        assert!(r < c, "key must be inside its section, got:\n{out}");
    }
}
