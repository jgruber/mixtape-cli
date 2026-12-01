//! Deno downloader for YouTube PoT-token support in yt-dlp.
//!
//! Deno is a single-binary JS runtime with browser-matching APIs
//! (fetch, crypto.subtle, WebAssembly) and a sandbox — exactly what
//! yt-dlp needs to run YouTube's botguard JS for Proof-of-Origin
//! token generation. yt-dlp accepts `--js-runtime deno:/path/to/deno`.
//!
//! Upstream: dl.deno.land serves `release-latest.txt` (plain text
//! version string) and `release/{version}/deno-{target}.zip` per
//! platform. Archives contain a single `deno[.exe]` binary.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use super::target::{Arch, Os, Target};

const RELEASE_LATEST_URL: &str = "https://dl.deno.land/release-latest.txt";

/// Where Deno ends up if installed into the vendor dir.
pub fn local_path(vendor_dir: &Path) -> Option<PathBuf> {
    let t = super::target::current()?;
    Some(vendor_dir.join(format!("deno{}", t.exe_suffix())))
}

/// Download and unpack Deno if it isn't already present. Returns the
/// absolute path to the extracted binary.
pub async fn ensure(
    http: &reqwest::Client,
    vendor_dir: &Path,
) -> anyhow::Result<PathBuf> {
    let target = super::target::current()
        .ok_or_else(|| anyhow::anyhow!("no Deno binary available for this platform"))?;
    let path = local_path(vendor_dir)
        .ok_or_else(|| anyhow::anyhow!("no Deno path for this platform"))?;

    if path.exists() {
        return Ok(path);
    }
    std::fs::create_dir_all(vendor_dir)?;

    let version = latest_version(http).await?;
    let triple = release_triple(&target)?;
    let url = format!("https://dl.deno.land/release/{version}/deno-{triple}.zip");
    tracing::info!(%url, "downloading Deno");

    let bytes = http
        .get(&url)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;

    extract_single(&bytes, &path, &target)?;
    Ok(path)
}

async fn latest_version(http: &reqwest::Client) -> anyhow::Result<String> {
    let s = http
        .get(RELEASE_LATEST_URL)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    // "v1.40.3\n" → "v1.40.3"
    Ok(s.trim().to_owned())
}

fn release_triple(t: &Target) -> anyhow::Result<&'static str> {
    Ok(match (t.os, t.arch) {
        (Os::Windows, Arch::X86_64) => "x86_64-pc-windows-msvc",
        (Os::Windows, Arch::Aarch64) => "aarch64-pc-windows-msvc",
        (Os::Linux, Arch::X86_64) => "x86_64-unknown-linux-gnu",
        (Os::Linux, Arch::Aarch64) => "aarch64-unknown-linux-gnu",
        (Os::MacOs, Arch::X86_64) => "x86_64-apple-darwin",
        (Os::MacOs, Arch::Aarch64) => "aarch64-apple-darwin",
    })
}

/// Deno archives contain exactly one entry — the deno binary. Extract
/// atomically: write to a temp file alongside the final destination,
/// then rename (which is atomic on the same filesystem).
fn extract_single(bytes: &[u8], dest: &Path, target: &Target) -> anyhow::Result<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| anyhow::anyhow!("deno zip not readable: {e}"))?;
    let binary_name = format!("deno{}", target.exe_suffix());
    let mut entry = archive
        .by_name(&binary_name)
        .map_err(|e| anyhow::anyhow!("deno binary not in archive: {e}"))?;

    let tmp = dest.with_extension("partial");
    {
        let mut out = std::fs::File::create(&tmp)?;
        std::io::copy(&mut entry, &mut out)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perm = std::fs::metadata(&tmp)?.permissions();
        perm.set_mode(0o755);
        std::fs::set_permissions(&tmp, perm)?;
    }
    std::fs::rename(&tmp, dest)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triple_table_is_populated() {
        // All six combinations are covered — no panics.
        for os in [Os::Windows, Os::Linux, Os::MacOs] {
            for arch in [Arch::X86_64, Arch::Aarch64] {
                let t = Target { os, arch };
                let triple = release_triple(&t).unwrap();
                assert!(triple.contains('-'), "bad triple: {triple}");
            }
        }
    }
}
