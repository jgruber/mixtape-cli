//! yt-dlp wrapper.
//!
//! One function: [`fetch_track`]. Given a Spotify track, run the yt-dlp
//! binary with `ytsearch1:artist title` to find a match and download the
//! best audio to a destination directory as `NN - Artist - Title.m4a`.
//!
//! Progress is streamed by reading yt-dlp's stdout line by line with a
//! template that emits JSON-ish `progress` lines.
//!
//! On YouTube PO-token failures, we retry once with
//! `--cookies-from-browser <browser>` for each browser we can detect.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::{DownloadedTrack, SpotifyTrack};

#[derive(Debug, Clone)]
pub struct YtdlOptions {
    pub yt_dlp: PathBuf,
    pub ffmpeg: Option<PathBuf>,
    /// Path to a Deno binary (for yt-dlp's `--js-runtime` option).
    /// When set, enables PoT-token-capable YouTube clients.
    pub deno: Option<PathBuf>,
    /// Container we want. "m4a" is Mixxx-friendly and widely supported.
    pub audio_format: String,
    /// Number of search results to consider. 1 is usually right.
    pub search_depth: u8,
}

impl Default for YtdlOptions {
    fn default() -> Self {
        Self {
            yt_dlp: "yt-dlp".into(),
            ffmpeg: None,
            deno: None,
            audio_format: "m4a".into(),
            search_depth: 1,
        }
    }
}

/// yt-dlp args that avoid PoT-gated player clients when we don't have a
/// JS runtime available. tv_embedded is the most reliable for music
/// content; web_safari is a secondary; default is the final fallback.
pub const PLAYER_CLIENT_FALLBACK: &str = "youtube:player_client=tv_embedded,web_safari,default";

/// Prevent a console window from flashing up when we spawn a headless
/// child process (yt-dlp, ffmpeg, Deno) from a Windows GUI app. The
/// subprocess still inherits our piped stdio — we just hide its window.
/// No-op on Linux/macOS.
#[cfg(windows)]
pub(crate) fn no_console(cmd: &mut Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}
#[cfg(not(windows))]
pub(crate) fn no_console(_cmd: &mut Command) {}

pub async fn fetch_track(
    track: &SpotifyTrack,
    dest_dir: &Path,
    opts: &YtdlOptions,
    mut on_progress: impl FnMut(f32) + Send + 'static,
) -> anyhow::Result<DownloadedTrack> {
    std::fs::create_dir_all(dest_dir)?;
    let search = format!(
        "ytsearch{}:{} {}",
        opts.search_depth, track.artist, track.title
    );
    let outtmpl = dest_dir
        .join(filename_template(track, &opts.audio_format))
        .to_string_lossy()
        .into_owned();

    let attempt = |extra_args: Vec<String>| {
        let yt_dlp = opts.yt_dlp.clone();
        let ffmpeg = opts.ffmpeg.clone();
        let deno = opts.deno.clone();
        let audio_format = opts.audio_format.clone();
        let outtmpl = outtmpl.clone();
        let search = search.clone();
        async move {
            let mut cmd = Command::new(yt_dlp);
            cmd.args([
                "--no-colors",
                "--no-warnings",
                "--quiet",
                "--progress",
                "--newline",
                "--progress-template",
                "PROGRESS %(progress._percent_str)s",
                "-x",
                "--audio-format",
                &audio_format,
                "--audio-quality",
                "0",
                "--embed-metadata",
                "--embed-thumbnail",
                "--no-playlist",
                "--extractor-args",
                PLAYER_CLIENT_FALLBACK,
                "-o",
                &outtmpl,
                &search,
            ]);
            if let Some(ff) = ffmpeg.as_ref() {
                cmd.args(["--ffmpeg-location", &ff.to_string_lossy()]);
            }
            if let Some(d) = deno.as_ref() {
                // yt-dlp accepts `--js-runtimes deno:/path/to/deno` to
                // enable the real JS engine path, which unlocks PoT
                // token generation and HD stream signature deciphering.
                cmd.args(["--js-runtimes".to_string(), format!("deno:{}", d.display())]);
            }
            for a in &extra_args {
                cmd.arg(a);
            }
            cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
            no_console(&mut cmd);
            cmd
        }
    };

    // Attempt 1: bare yt-dlp.
    let out1 = run_with_progress(attempt(vec![]).await, &mut on_progress).await?;
    if out1.ok {
        return Ok(resolved(track, dest_dir, &opts.audio_format, &outtmpl));
    }
    tracing::warn!(
        stderr = %out1.stderr.lines().last().unwrap_or(""),
        "bare yt-dlp failed, trying cookies-from-browser"
    );

    // Attempt 2+: iterate detected browsers.
    for browser in detect_browsers() {
        let out = run_with_progress(
            attempt(vec!["--cookies-from-browser".into(), browser.to_string()]).await,
            &mut on_progress,
        )
        .await?;
        if out.ok {
            return Ok(resolved(track, dest_dir, &opts.audio_format, &outtmpl));
        }
    }

    anyhow::bail!(
        "yt-dlp failed for {} — {}. Tried no-cookies and detected browsers.\nLast stderr: {}",
        track.title,
        pot_hint(&out1.stderr),
        out1.stderr
            .lines()
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .join(" | ")
    )
}

/// What to download for a single-track request: either a specific
/// YouTube URL (preferred when the user picked a YouTube search hit)
/// or metadata we can turn into a `ytsearch1:artist title` query (for
/// Spotify hits).
#[derive(Debug, Clone)]
pub struct SingleRequest {
    pub title: String,
    pub artist: String,
    /// When set, download exactly this URL. Otherwise ytsearch is used.
    pub youtube_url: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DownloadedSingle {
    pub title: String,
    pub artist: String,
    pub path: std::path::PathBuf,
    pub format: String,
}

/// Download one track. Not part of a playlist — the file lands as
/// `Artist - Title.<ext>` (no numeric prefix, no m3u).
pub async fn fetch_single(
    req: &SingleRequest,
    dest_dir: &Path,
    opts: &YtdlOptions,
    mut on_progress: impl FnMut(f32) + Send + 'static,
) -> anyhow::Result<DownloadedSingle> {
    std::fs::create_dir_all(dest_dir)?;
    let target = match req.youtube_url.as_deref() {
        Some(url) => url.to_string(),
        None => format!("ytsearch{}:{} {}", opts.search_depth, req.artist, req.title),
    };
    let fname = single_filename(&req.artist, &req.title, &opts.audio_format);
    let outtmpl = dest_dir.join(&fname).to_string_lossy().into_owned();

    let attempt = |extra_args: Vec<String>| {
        let yt_dlp = opts.yt_dlp.clone();
        let ffmpeg = opts.ffmpeg.clone();
        let deno = opts.deno.clone();
        let audio_format = opts.audio_format.clone();
        let outtmpl = outtmpl.clone();
        let target = target.clone();
        async move {
            let mut cmd = Command::new(yt_dlp);
            cmd.args([
                "--no-colors",
                "--no-warnings",
                "--quiet",
                "--progress",
                "--newline",
                "--progress-template",
                "PROGRESS %(progress._percent_str)s",
                "-x",
                "--audio-format",
                &audio_format,
                "--audio-quality",
                "0",
                "--embed-metadata",
                "--embed-thumbnail",
                "--no-playlist",
                "--extractor-args",
                PLAYER_CLIENT_FALLBACK,
                "-o",
                &outtmpl,
                &target,
            ]);
            if let Some(ff) = ffmpeg.as_ref() {
                cmd.args(["--ffmpeg-location", &ff.to_string_lossy()]);
            }
            if let Some(d) = deno.as_ref() {
                cmd.args(["--js-runtimes".to_string(), format!("deno:{}", d.display())]);
            }
            for a in &extra_args {
                cmd.arg(a);
            }
            cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
            no_console(&mut cmd);
            cmd
        }
    };

    let out1 = run_with_progress(attempt(vec![]).await, &mut on_progress).await?;
    if out1.ok {
        return Ok(DownloadedSingle {
            title: req.title.clone(),
            artist: req.artist.clone(),
            path: dest_dir.join(&fname),
            format: opts.audio_format.clone(),
        });
    }
    for browser in detect_browsers() {
        let out = run_with_progress(
            attempt(vec!["--cookies-from-browser".into(), browser.to_string()]).await,
            &mut on_progress,
        )
        .await?;
        if out.ok {
            return Ok(DownloadedSingle {
                title: req.title.clone(),
                artist: req.artist.clone(),
                path: dest_dir.join(&fname),
                format: opts.audio_format.clone(),
            });
        }
    }

    anyhow::bail!(
        "yt-dlp failed for {} — {}. Tried no-cookies and detected browsers.\nLast stderr: {}",
        req.title,
        pot_hint(&out1.stderr),
        out1.stderr
            .lines()
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .join(" | ")
    )
}

fn single_filename(artist: &str, title: &str, ext: &str) -> String {
    let a = sanitize(artist);
    let t = sanitize(title);
    if a.is_empty() || a == "Unknown" {
        format!("{t}.{ext}")
    } else {
        format!("{a} - {t}.{ext}")
    }
}

fn pot_hint(stderr: &str) -> &'static str {
    let s = stderr.to_ascii_lowercase();
    if s.contains("sig")
        || s.contains("pot")
        || s.contains("proof of origin")
        || s.contains("sign in to confirm")
    {
        "looks like YouTube is requiring a PO token / sign-in"
    } else if s.contains("http error 403") {
        "HTTP 403 from YouTube"
    } else {
        "unknown yt-dlp error"
    }
}

fn filename_template(track: &SpotifyTrack, ext: &str) -> String {
    format!(
        "{:02} - {} - {}.{}",
        track.playlist_position,
        sanitize(&track.artist),
        sanitize(&track.title),
        ext
    )
}

/// Filename-safe form. Strict: strip anything that commonly breaks
/// Windows or Mixxx scanning.
pub fn sanitize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => out.push('-'),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    let trimmed = out.trim_matches(|c: char| c.is_whitespace() || c == '.');
    let mut s = trimmed.to_string();
    if s.is_empty() {
        s = "Unknown".into();
    }
    // Windows path components cap at 255, leave margin for the template.
    if s.len() > 180 {
        s.truncate(180);
    }
    s
}

fn resolved(track: &SpotifyTrack, dest_dir: &Path, fmt: &str, _outtmpl: &str) -> DownloadedTrack {
    DownloadedTrack {
        source: track.clone(),
        path: dest_dir.join(filename_template(track, fmt)),
        format: fmt.to_string(),
    }
}

struct RunOutput {
    ok: bool,
    #[allow(dead_code)]
    stdout: String,
    stderr: String,
}

async fn run_with_progress(
    mut cmd: Command,
    on_progress: &mut (impl FnMut(f32) + Send),
) -> anyhow::Result<RunOutput> {
    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take().expect("stdout");
    let stderr = child.stderr.take().expect("stderr");

    let stdout_task = tokio::spawn(async move {
        let mut acc = String::new();
        let mut lines = BufReader::new(stdout).lines();
        let mut last = 0.0f32;
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(rest) = line.strip_prefix("PROGRESS ") {
                if let Some(pct) = parse_percent(rest.trim()) {
                    if pct > last + 1.0 || pct >= 100.0 {
                        last = pct;
                    }
                }
            }
            acc.push_str(&line);
            acc.push('\n');
        }
        (acc, last)
    });

    let stderr_task = tokio::spawn(async move {
        let mut acc = String::new();
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            acc.push_str(&line);
            acc.push('\n');
        }
        acc
    });

    // Progress emission happens inline in the stdout task's accumulator;
    // we observe the last value after the process ends to give the UI a
    // final nudge.
    let status = child.wait().await?;
    let (stdout_text, last_pct) = stdout_task.await.unwrap_or_default();
    let stderr_text = stderr_task.await.unwrap_or_default();
    on_progress(last_pct.max(if status.success() { 100.0 } else { 0.0 }));
    Ok(RunOutput {
        ok: status.success(),
        stdout: stdout_text,
        stderr: stderr_text,
    })
}

fn parse_percent(s: &str) -> Option<f32> {
    let t = s.trim().trim_end_matches('%');
    t.parse::<f32>().ok()
}

#[derive(Debug, Clone, Copy)]
pub enum Browser {
    Chrome,
    Firefox,
    Edge,
    Brave,
    Chromium,
    Safari,
}

impl std::fmt::Display for Browser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Browser::Chrome => "chrome",
            Browser::Firefox => "firefox",
            Browser::Edge => "edge",
            Browser::Brave => "brave",
            Browser::Chromium => "chromium",
            Browser::Safari => "safari",
        };
        f.write_str(name)
    }
}

fn detect_browsers() -> Vec<Browser> {
    // Platform-specific profile locations. We only test for existence;
    // yt-dlp will do its own validation when we actually invoke it.
    let mut found = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = dirs::data_local_dir() {
            if local.join(r"Google\Chrome\User Data").exists() {
                found.push(Browser::Chrome);
            }
            if local.join(r"Microsoft\Edge\User Data").exists() {
                found.push(Browser::Edge);
            }
            if local
                .join(r"BraveSoftware\Brave-Browser\User Data")
                .exists()
            {
                found.push(Browser::Brave);
            }
        }
        if let Some(roaming) = dirs::data_dir() {
            if roaming.join(r"Mozilla\Firefox\Profiles").exists() {
                found.push(Browser::Firefox);
            }
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(home) = dirs::home_dir() {
        if home.join(".config/google-chrome").exists() {
            found.push(Browser::Chrome);
        }
        if home.join(".config/chromium").exists() {
            found.push(Browser::Chromium);
        }
        if home.join(".config/BraveSoftware/Brave-Browser").exists() {
            found.push(Browser::Brave);
        }
        if home.join(".mozilla/firefox").exists() {
            found.push(Browser::Firefox);
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = dirs::home_dir() {
        if home
            .join("Library/Application Support/Google/Chrome")
            .exists()
        {
            found.push(Browser::Chrome);
        }
        if home.join("Library/Application Support/Firefox").exists() {
            found.push(Browser::Firefox);
        }
        if home.join("Library/Safari").exists() {
            found.push(Browser::Safari);
        }
    }
    found
}
