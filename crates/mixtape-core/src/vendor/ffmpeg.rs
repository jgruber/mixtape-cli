//! Static ffmpeg downloader.
//!
//! Source: `eugeneware/ffmpeg-static` GitHub releases, tag `b4.4`. Same
//! upstream spotDL uses. Each asset is a single pre-built ffmpeg
//! binary (no archive), served directly from the GitHub release page.
//! Download, chmod +x on unix, done.

use std::path::{Path, PathBuf};

use super::target::{Arch, Os, Target};

const RELEASE_BASE: &str =
    "https://github.com/eugeneware/ffmpeg-static/releases/download/b4.4";

pub fn local_path(vendor_dir: &Path) -> Option<PathBuf> {
    let t = super::target::current()?;
    Some(vendor_dir.join(format!("ffmpeg{}", t.exe_suffix())))
}

pub async fn ensure(
    http: &reqwest::Client,
    vendor_dir: &Path,
) -> anyhow::Result<PathBuf> {
    let target = super::target::current()
        .ok_or_else(|| anyhow::anyhow!("no ffmpeg binary available for this platform"))?;
    let path = local_path(vendor_dir)
        .ok_or_else(|| anyhow::anyhow!("no ffmpeg path for this platform"))?;

    if path.exists() {
        return Ok(path);
    }
    std::fs::create_dir_all(vendor_dir)?;

    let asset = release_asset(&target)?;
    let url = format!("{RELEASE_BASE}/{asset}");
    tracing::info!(%url, "downloading ffmpeg");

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
    Ok(path)
}

fn release_asset(t: &Target) -> anyhow::Result<&'static str> {
    Ok(match (t.os, t.arch) {
        (Os::Windows, Arch::X86_64) => "win32-x64",
        (Os::Linux, Arch::X86_64) => "linux-x64",
        (Os::Linux, Arch::Aarch64) => "linux-arm64",
        (Os::MacOs, Arch::X86_64) => "darwin-x64",
        (Os::MacOs, Arch::Aarch64) => "darwin-arm64",
        // eugeneware/ffmpeg-static ships no Windows-arm64 asset at b4.4.
        (Os::Windows, Arch::Aarch64) => anyhow::bail!(
            "no prebuilt ffmpeg for Windows on aarch64 — install ffmpeg manually and \
             set paths.ffmpeg in config"
        ),
    })
}
