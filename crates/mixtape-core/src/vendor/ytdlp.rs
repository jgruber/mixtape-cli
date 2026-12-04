//! yt-dlp downloader + self-update.
//!
//! yt-dlp publishes platform-specific single-file builds at a known
//! `latest/download/<asset>` URL on GitHub. On Windows the asset is a
//! PyInstaller .exe (no Python needed); Linux and macOS have their
//! own frozen-zipapp builds under similar names.
//!
//! Once installed, updates are handled by yt-dlp itself: `yt-dlp -U`
//! replaces the binary in place using its built-in self-updater.
//! We expose both an `ensure` (install if missing) and an `update`
//! (poke `-U`) function.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};

use tokio::process::Command;

use super::target::{Arch, Os, Target};

const RELEASE_BASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";

/// How often we trigger `yt-dlp -U` on launch. yt-dlp releases weekly,
/// so once-a-day is a reasonable upper bound on staleness without
/// hammering GitHub on every CLI invocation.
pub const UPDATE_COOLDOWN: Duration = Duration::from_secs(24 * 60 * 60);

pub fn local_path(vendor_dir: &Path) -> Option<PathBuf> {
    let t = super::target::current()?;
    // On Windows use yt-dlp.exe; on Linux/macOS use the plain name
    // (upstream ships yt-dlp_linux and yt-dlp_macos but we rename on
    // install so our launcher doesn't need to know the asset name).
    Some(vendor_dir.join(format!("yt-dlp{}", t.exe_suffix())))
}

pub async fn ensure(http: &reqwest::Client, vendor_dir: &Path) -> anyhow::Result<PathBuf> {
    let target = super::target::current()
        .ok_or_else(|| anyhow::anyhow!("no yt-dlp build available for this platform"))?;
    let path = local_path(vendor_dir)
        .ok_or_else(|| anyhow::anyhow!("no yt-dlp path for this platform"))?;

    if path.exists() {
        return Ok(path);
    }
    std::fs::create_dir_all(vendor_dir)?;

    let asset = release_asset(&target)?;
    let url = format!("{RELEASE_BASE}/{asset}");
    tracing::info!(%url, "downloading yt-dlp");

    let bytes = http
        .get(&url)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;

    let tmp = path.with_extension("partial");
    std::fs::write(&tmp, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perm = std::fs::metadata(&tmp)?.permissions();
        perm.set_mode(0o755);
        std::fs::set_permissions(&tmp, perm)?;
    }
    std::fs::rename(&tmp, &path)?;
    // Fresh install counts as a successful update — stamp it so the
    // cooldown logic doesn't immediately re-fetch.
    let _ = stamp_last_update(vendor_dir);
    Ok(path)
}

fn release_asset(t: &Target) -> anyhow::Result<&'static str> {
    Ok(match (t.os, t.arch) {
        (Os::Windows, Arch::X86_64) => "yt-dlp.exe",
        (Os::Windows, Arch::Aarch64) => "yt-dlp.exe", // same bundle, runs under x64 emulation
        (Os::Linux, Arch::X86_64) => "yt-dlp_linux",
        (Os::Linux, Arch::Aarch64) => "yt-dlp_linux_aarch64",
        (Os::MacOs, Arch::X86_64) => "yt-dlp_macos",
        (Os::MacOs, Arch::Aarch64) => "yt-dlp_macos",
    })
}

/// Run `<yt-dlp> -U` to refresh the binary in place. Takes stdout/stderr
/// as a captured string. Caller decides whether to log success or fail.
pub async fn update(yt_dlp: &Path) -> anyhow::Result<String> {
    let mut cmd = Command::new(yt_dlp);
    cmd.arg("-U")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::ytdl::no_console(&mut cmd);
    let output = cmd.output().await?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        anyhow::bail!("yt-dlp -U failed: {stderr}");
    }
    // Stamp regardless of whether an update actually happened — the
    // point of the stamp is "we recently checked," not "we recently
    // installed a new one."
    if let Some(parent) = yt_dlp.parent() {
        let _ = stamp_last_update(parent);
    }
    Ok(if stdout.trim().is_empty() {
        stderr
    } else {
        stdout
    })
}

/// Have we checked for updates in the last [`UPDATE_COOLDOWN`]?
pub fn update_check_fresh(vendor_dir: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(stamp_path(vendor_dir)) else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    SystemTime::now()
        .duration_since(modified)
        .map(|age| age < UPDATE_COOLDOWN)
        .unwrap_or(true)
}

fn stamp_path(vendor_dir: &Path) -> PathBuf {
    vendor_dir.join(".yt-dlp-last-update")
}

fn stamp_last_update(vendor_dir: &Path) -> anyhow::Result<()> {
    std::fs::write(stamp_path(vendor_dir), chrono::Local::now().to_rfc3339())?;
    Ok(())
}
