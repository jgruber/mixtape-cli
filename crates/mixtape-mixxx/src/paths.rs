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

    /// All directories we probe, in priority order. Public so diagnostics
    /// can show the user what we considered — "Mixxx not detected" is
    /// much easier to debug when the user can see every path we tried.
    pub fn candidates() -> Vec<PathBuf> {
        let mut out = Vec::new();
        #[cfg(target_os = "windows")]
        if let Some(local) = dirs::data_local_dir() {
            // Default installer / portable: %LOCALAPPDATA%\Mixxx\
            out.push(local.join("Mixxx"));
            // Microsoft Store (MSIX-sandboxed) build: the publisher id
            // suffix is a per-install hash so we glob through Packages\
            // looking for anything whose folder name starts with
            // "MixxxDJSoftware.Mixxx_". Each match stores its data at
            // <pkg>\LocalCache\Local\Mixxx\.
            let packages = local.join("Packages");
            if let Ok(entries) = std::fs::read_dir(&packages) {
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    let Some(name) = name.to_str() else { continue };
                    if name.starts_with("MixxxDJSoftware.Mixxx_")
                        || name.starts_with("Mixxx_")
                    {
                        out.push(entry.path().join("LocalCache").join("Local").join("Mixxx"));
                    }
                }
            }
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
