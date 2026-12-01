//! Bundled tool management: yt-dlp, ffmpeg, Deno.
//!
//! Mixtape ships with a Windows installer and Linux AppImage/deb that
//! bundle these binaries directly. On a fresh development checkout, or
//! on a user machine where `mixtape doctor` is invoked explicitly,
//! this module downloads them from their upstream release channels
//! into a per-user vendor directory.
//!
//! The distribution strategy mirrors spotDL
//! (`spotdl/spotify-downloader`): single static binaries from known
//! upstream sources, cached under the platform data dir, kept current
//! by cheap version-check requests.
//!
//! Layout on disk:
//!   - Linux:   `~/.local/share/mixtape/vendor/`
//!   - macOS:   `~/Library/Application Support/mixtape/vendor/`
//!   - Windows: `%LOCALAPPDATA%\mixtape\vendor\`

use std::path::PathBuf;

pub mod target;
pub mod deno;
pub mod ffmpeg;
pub mod ytdlp;

/// Directory where we cache downloaded vendor binaries.
///
/// Note this is a *data* directory, not a *config* directory — these
/// are reproducible downloads, not user settings.
pub fn vendor_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("mixtape").join("vendor"))
}

/// A one-shot "is everything ready?" summary for the `doctor` CLI.
#[derive(Debug, Clone, serde::Serialize)]
pub struct VendorStatus {
    pub vendor_dir: PathBuf,
    pub yt_dlp: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
    pub deno: Option<PathBuf>,
}

pub fn status() -> anyhow::Result<VendorStatus> {
    let dir = vendor_dir()
        .ok_or_else(|| anyhow::anyhow!("no data directory on this platform"))?;
    Ok(VendorStatus {
        yt_dlp: ytdlp::local_path(&dir).filter(|p| p.exists()),
        ffmpeg: ffmpeg::local_path(&dir).filter(|p| p.exists()),
        deno: deno::local_path(&dir).filter(|p| p.exists()),
        vendor_dir: dir,
    })
}
