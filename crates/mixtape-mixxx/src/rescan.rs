//! Make Mixxx rescan its library folders.
//!
//! Two strategies:
//!   1. [`Strategy::Midi`] — send a CC to our bundled controller script,
//!      which calls `engine.setValue("[Library]","rescan_library",1)`.
//!      Works while Mixxx is running. Requires the user to have enabled
//!      the Mixtape controller once in Preferences → Controllers.
//!   2. [`Strategy::RelaunchOnStartup`] — set `[Library]RescanOnStartup=1`
//!      in `mixxx.cfg` and (optionally) launch Mixxx. Works when Mixxx
//!      is closed. We do NOT kill a running Mixxx.
//!
//! The UI should prefer Midi and fall back to RelaunchOnStartup with
//! explicit user consent.
//!
//! MIDI platform notes:
//! * Linux: ALSA virtual port, created on demand, auto-cleaned.
//! * macOS: CoreMIDI virtual source, same behavior.
//! * Windows: no native virtual-port support; user installs loopMIDI
//!   (or similar) and we connect to the existing port named "Mixtape".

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
            send_rescan_cc()?;
            Ok(TriggerResult {
                strategy,
                config_path: None,
                launched: false,
            })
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

/// The MIDI port name our controller script expects. Keep in sync with
/// `mixxx-controller/Mixtape.midi.xml`.
pub const PORT_NAME: &str = "Mixtape";

/// Send the single CC our controller script listens for:
/// channel 1, control 0x7E, value 0x7F → `rescan_library = 1`.
///
/// On Linux/macOS we create a virtual output port of our own; on
/// Windows we connect to an existing port named [`PORT_NAME`] (user
/// must have set up a loopback like loopMIDI first).
pub fn send_rescan_cc() -> anyhow::Result<()> {
    #[cfg(not(target_os = "windows"))]
    use midir::os::unix::VirtualOutput;
    use midir::MidiOutput;

    let out = MidiOutput::new("mixtape").map_err(|e| anyhow::anyhow!("MIDI init failed: {e}"))?;

    #[cfg(not(target_os = "windows"))]
    let mut conn = out
        .create_virtual(PORT_NAME)
        .map_err(|e| anyhow::anyhow!("could not create virtual MIDI port '{PORT_NAME}': {e}"))?;

    #[cfg(target_os = "windows")]
    let mut conn = {
        let ports = out.ports();
        let found = ports.iter().find(|p| {
            out.port_name(p)
                .map(|n| n.eq_ignore_ascii_case(PORT_NAME) || n.contains(PORT_NAME))
                .unwrap_or(false)
        });
        let port = found.ok_or_else(|| {
            anyhow::anyhow!(
                "no MIDI port named '{PORT_NAME}' — install loopMIDI (or similar), \
             create a port with that name, and try again"
            )
        })?;
        out.connect(port, "mixtape-rescan")
            .map_err(|e| anyhow::anyhow!("could not open MIDI port: {e}"))?
    };

    // CC on channel 1 (status 0xB0), control 0x7E, value 0x7F.
    conn.send(&[0xB0, 0x7E, 0x7F])
        .map_err(|e| anyhow::anyhow!("MIDI send failed: {e}"))?;
    // Explicitly drop the connection so the virtual port is cleaned
    // up on exit — important for ALSA client teardown.
    drop(conn);
    Ok(())
}

/// One installed file plus the bookkeeping the UI needs to show the
/// user exactly what happened.
#[derive(Debug, Clone, serde::Serialize)]
pub struct InstalledFile {
    pub path: PathBuf,
    /// Size on disk after the install, in bytes. Lets the UI prove the
    /// write actually happened — "nothing showed up in Mixxx" is more
    /// legible when we can say "we wrote 1,428 bytes to this path".
    pub bytes: u64,
    /// True when a file with this name was already present at the
    /// destination (we overwrite, but it's worth telling the user).
    pub overwrote_existing: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct InstallReport {
    pub controllers_dir: PathBuf,
    pub files: Vec<InstalledFile>,
    /// True if Mixxx looked like it was running when we installed —
    /// Mixxx only scans `controllers/` at startup, so the user must
    /// restart it before the preset is picked up.
    pub mixxx_was_running: bool,
}

/// Install the Mixtape controller preset into Mixxx's `controllers/`
/// directory so the user can enable it in Preferences. Idempotent;
/// overwrites any previous Mixtape files but leaves other controllers
/// alone. Verifies each file reads back to a non-zero size.
pub fn install_controller_files(
    paths: &MixxxPaths,
    source_dir: &Path,
) -> anyhow::Result<InstallReport> {
    std::fs::create_dir_all(&paths.controllers_dir).map_err(|e| {
        anyhow::anyhow!(
            "could not create {}: {e}",
            paths.controllers_dir.display()
        )
    })?;
    let mut files = Vec::new();
    for name in ["Mixtape.midi.xml", "Mixtape.scripts.js"] {
        let src = source_dir.join(name);
        let dst = paths.controllers_dir.join(name);
        let existed = dst.exists();
        std::fs::copy(&src, &dst)
            .map_err(|e| anyhow::anyhow!("copying {} → {}: {e}", src.display(), dst.display()))?;
        // Verify: file exists and has non-zero bytes. A silent partial
        // write is the kind of bug that makes "nothing shows in Mixxx"
        // hard to diagnose.
        let meta = std::fs::metadata(&dst)
            .map_err(|e| anyhow::anyhow!("post-copy stat failed for {}: {e}", dst.display()))?;
        let bytes = meta.len();
        if bytes == 0 {
            anyhow::bail!(
                "copied {} but size is zero — disk full, antivirus, or permissions?",
                dst.display()
            );
        }
        files.push(InstalledFile {
            path: dst,
            bytes,
            overwrote_existing: existed,
        });
    }
    let mixxx_was_running = matches!(detect_run_state(paths), MixxxRunState::Running);
    Ok(InstallReport {
        controllers_dir: paths.controllers_dir.clone(),
        files,
        mixxx_was_running,
    })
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
        Command::new(bin).creation_flags(DETACHED_PROCESS).spawn()?;
    }
    Ok(())
}

// ---------- Diagnostics ----------

/// Snapshot of everything relevant to "why isn't the Mixtape controller
/// showing up in Mixxx?". Returned by [`diagnose`] so the UI can lay it
/// out as a checklist the user actually understands.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ControllerDiagnosis {
    /// Mixxx settings dir we're writing to.
    pub settings_dir: PathBuf,
    /// Every path `MixxxPaths::discover` probed, so the user can see
    /// what we considered — especially useful when the Microsoft-Store
    /// build is what they're actually running.
    pub candidate_dirs: Vec<CandidateDir>,
    /// `<settings_dir>/controllers/Mixtape.midi.xml` + `.scripts.js`.
    /// Each entry says whether the file is present and its size.
    pub preset_files: Vec<PresetFile>,
    /// Every MIDI output port the OS currently exposes. On Windows the
    /// Mixtape controller cannot appear in Mixxx unless one of these is
    /// a virtual port named "Mixtape" (typically via loopMIDI).
    pub midi_ports: Vec<String>,
    /// True if any `midi_ports` entry case-insensitively contains
    /// "mixtape" — our required-port shortcut.
    pub mixtape_midi_port_found: bool,
    /// True if Mixxx's lock file is present. Mixxx scans controllers
    /// only on startup, so when this is true the preset won't be seen
    /// until Mixxx is restarted.
    pub mixxx_running: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CandidateDir {
    pub path: PathBuf,
    /// True if the directory itself exists.
    pub exists: bool,
    /// True if `mixxxdb.sqlite` is in it (what `discover` keys on).
    pub has_db: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PresetFile {
    pub path: PathBuf,
    pub present: bool,
    pub bytes: u64,
}

/// Scan the environment and return a [`ControllerDiagnosis`]. Never
/// fails — every probe is best-effort; missing data becomes `false` or
/// `0`, not an error.
pub fn diagnose(paths: &MixxxPaths) -> ControllerDiagnosis {
    let candidate_dirs: Vec<CandidateDir> = MixxxPaths::candidates()
        .into_iter()
        .map(|p| {
            let has_db = p.join("mixxxdb.sqlite").exists();
            let exists = p.exists();
            CandidateDir {
                path: p,
                exists,
                has_db,
            }
        })
        .collect();

    let preset_files: Vec<PresetFile> = ["Mixtape.midi.xml", "Mixtape.scripts.js"]
        .iter()
        .map(|name| {
            let p = paths.controllers_dir.join(name);
            let bytes = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            PresetFile {
                present: p.exists(),
                path: p,
                bytes,
            }
        })
        .collect();

    let midi_ports = list_midi_output_ports();
    let mixtape_midi_port_found = midi_ports
        .iter()
        .any(|n| n.to_ascii_lowercase().contains("mixtape"));

    ControllerDiagnosis {
        settings_dir: paths.settings_dir.clone(),
        candidate_dirs,
        preset_files,
        midi_ports,
        mixtape_midi_port_found,
        mixxx_running: matches!(detect_run_state(paths), MixxxRunState::Running),
    }
}

fn list_midi_output_ports() -> Vec<String> {
    use midir::MidiOutput;
    let Ok(out) = MidiOutput::new("mixtape-diagnose") else {
        return vec![];
    };
    out.ports()
        .iter()
        .filter_map(|p| out.port_name(p).ok())
        .collect()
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

    /// End-to-end MIDI send: on Linux this spins up a virtual ALSA
    /// client, sends one CC, tears down. On macOS, same via CoreMIDI.
    /// Marked `ignore` on Windows (no native virtual-port support).
    #[cfg(not(target_os = "windows"))]
    #[test]
    fn send_rescan_cc_creates_and_sends() {
        // Just has to not panic; a successful send is proof the virtual
        // port + MIDI bytes made it to the OS. There's no listener to
        // confirm receipt, which is fine — this tests OUR side.
        send_rescan_cc().expect("MIDI send should succeed on *nix");
    }
}
