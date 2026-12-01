//! Discover where Mixxx keeps its settings and library on this machine.

use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct MixxxPaths {
    /// e.g. `%LOCALAPPDATA%\Mixxx` or `~/.local/share/mixxx`.
    pub settings_dir: PathBuf,
    /// `<settings_dir>/mixxxdb.sqlite`
    pub db_path: PathBuf,
    /// `<settings_dir>/mixxx.cfg`
    pub config_path: PathBuf,
    /// `<settings_dir>/controllers`
    pub controllers_dir: PathBuf,
}

impl MixxxPaths {
    /// Probe the default locations for the current OS. Returns `None` if
    /// no `mixxxdb.sqlite` was found — the UI should then let the user
    /// pick the directory manually.
    pub fn discover() -> Option<Self> {
        for candidate in Self::candidates() {
            let db = candidate.join("mixxxdb.sqlite");
            if db.exists() {
                return Some(Self {
                    db_path: db,
                    config_path: candidate.join("mixxx.cfg"),
                    controllers_dir: candidate.join("controllers"),
                    settings_dir: candidate,
                });
            }
        }
        None
    }

    /// Build a `MixxxPaths` from a user-chosen settings dir, without
    /// requiring the DB file to exist (yet).
    pub fn from_settings_dir(settings_dir: PathBuf) -> Self {
        Self {
            db_path: settings_dir.join("mixxxdb.sqlite"),
            config_path: settings_dir.join("mixxx.cfg"),
            controllers_dir: settings_dir.join("controllers"),
            settings_dir,
        }
    }

    fn candidates() -> Vec<PathBuf> {
        let mut out = Vec::new();
        #[cfg(target_os = "windows")]
        if let Some(local) = dirs::data_local_dir() {
            out.push(local.join("Mixxx"));
        }
        #[cfg(target_os = "linux")]
        {
            if let Some(data) = dirs::data_dir() {
                out.push(data.join("mixxx"));
            }
            if let Some(home) = dirs::home_dir() {
                out.push(home.join(".mixxx"));
            }
        }
        #[cfg(target_os = "macos")]
        if let Some(home) = dirs::home_dir() {
            out.push(
                home.join(
                    "Library/Containers/org.mixxx.mixxx/Data/Library/Application Support/Mixxx",
                ),
            );
            out.push(home.join("Library/Application Support/Mixxx"));
        }
        out
    }
}
