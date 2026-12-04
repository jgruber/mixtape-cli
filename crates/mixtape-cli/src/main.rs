//! `mixtape` — CLI over the same crates the GUI uses. Handy for
//! scripting, scheduled jobs, and our own testing.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use clap::{Parser, Subcommand};

use mixtape_core::config::{self, Config};
use mixtape_core::pipeline::{self, PipelineOptions};
use mixtape_core::spotify::{AnonymousAuth, ClientCredentialsAuth, HybridAuth, SpotifyClient};
use mixtape_core::Progress;

#[derive(Parser)]
#[command(
    name = "mixtape",
    version,
    about = "Spotify playlist → audio files + m3u"
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Download a Spotify playlist to disk and write an m3u8 next to it.
    Add {
        /// Spotify playlist URL or URI.
        url: String,
        /// Playlist name on disk. Defaults to the Spotify playlist name.
        #[arg(long)]
        name: Option<String>,
        /// Destination directory. Defaults to ~/Music/Mixtape (or the
        /// configured dest_dir).
        #[arg(long)]
        dest: Option<PathBuf>,
    },
    /// Print resolved config and environment.
    Config,
    /// Where would this binary save files by default?
    Where,
    /// Save Spotify Client Credentials to the config file.
    Login {
        #[arg(long)]
        client_id: String,
        #[arg(long)]
        client_secret: String,
    },
    /// Resolve a Spotify playlist and print its tracks. No downloads.
    Peek {
        /// Spotify playlist URL or URI.
        url: String,
    },
    /// Search Spotify or YouTube for individual tracks.
    Search {
        /// Query string. Artist + title usually works best.
        query: Vec<String>,
        /// Which source to search: spotify (default) or youtube.
        #[arg(long, default_value = "spotify")]
        source: String,
        /// Max results to return (1–25 for youtube, 1–50 for spotify).
        #[arg(long, default_value_t = 15)]
        limit: u32,
        /// Print results as a JSON array for piping into scripts or
        /// into `mixtape get`.
        #[arg(long)]
        json: bool,
    },
    /// Download one track picked from a prior `mixtape search` result.
    /// Pass the hit as JSON on stdin or with --hit '{json}'.
    Get {
        /// JSON of a single search hit. Omit to read from stdin.
        #[arg(long)]
        hit: Option<String>,
        /// Destination override. Defaults to `<dest_dir>/Singles/`.
        #[arg(long)]
        dest: Option<PathBuf>,
    },
    /// Fetch the current Spotify web-player bundle, extract the live
    /// TOTP secret table, and save it. Updates the anonymous-auth path
    /// without rebuilding the binary.
    RefreshSecrets {
        /// Where to write. Defaults to `<config_dir>/mixtape/spotify-secrets.toml`.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Install (or re-check) the bundled yt-dlp, ffmpeg, and Deno
    /// binaries. Downloads only what's missing. Safe to re-run.
    Doctor {
        /// Also run `yt-dlp -U` to refresh to the latest release.
        #[arg(long)]
        update: bool,
    },
    /// Run `yt-dlp -U` against the bundled yt-dlp to pull the latest
    /// upstream release in-place.
    UpdateYtdlp,
    /// Mixxx library operations (DB inspection, playlist upsert, rescan).
    #[command(subcommand)]
    Mixxx(MixxxCmd),
}

#[derive(Subcommand)]
enum MixxxCmd {
    /// Show the discovered Mixxx settings/DB paths.
    Where,
    /// Make a backup of mixxxdb.sqlite. Safe to run while Mixxx is open.
    Snapshot,
    /// Upsert a playlist named NAME containing every audio file in DIR,
    /// in filesystem-sorted order. Tracks must already be in Mixxx's
    /// library (`mixtape mixxx rescan` first if you just downloaded).
    Push {
        /// Playlist name as it will appear in Mixxx (≤48 chars).
        name: String,
        /// Directory containing the audio files to add.
        dir: PathBuf,
    },
    /// Trigger a library rescan. Default: MIDI (Mixxx keeps running).
    /// Pass --relaunch to instead patch `mixxx.cfg` and relaunch Mixxx
    /// (Mixxx must be closed first).
    Rescan {
        /// Set [Library]RescanOnStartup=1 and relaunch Mixxx.
        #[arg(long)]
        relaunch: bool,
        /// With --relaunch: path to the Mixxx executable. Defaults to
        /// `mixxx` on PATH.
        #[arg(long)]
        mixxx_bin: Option<PathBuf>,
    },
    /// Install the Mixtape MIDI controller preset into Mixxx's
    /// controllers dir so the MIDI rescan path works. You still need
    /// to enable it once in Mixxx → Preferences → Controllers.
    InstallController {
        /// Source dir containing Mixtape.midi.xml + Mixtape.scripts.js.
        /// Defaults to the repo's mixxx-controller/ dir.
        #[arg(long)]
        from: Option<PathBuf>,
    },
    /// Diagnose why the Mixtape controller may not be showing up in
    /// Mixxx — settings dir, preset files on disk, visible MIDI ports.
    DiagnoseController,
    /// Read-only scan of the Mixxx library for cleanup opportunities.
    Scan,
    /// Apply a specific fix from a scan finding. Writes to the DB —
    /// a snapshot is taken first (see `mixtape mixxx snapshot`).
    Apply {
        /// Finding id from `mixtape mixxx scan` (e.g. `missing-file:42`).
        finding_id: String,
        /// Which fix on that finding to run (e.g. `unlink`).
        #[arg(long)]
        fix: String,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let cli = Cli::parse();
    match cli.command {
        Cmd::Add { url, name, dest } => cmd_add(url, name, dest).await,
        Cmd::Config => cmd_config(),
        Cmd::Where => {
            println!("default dest: {}", config::default_dest_dir().display());
            if let Some(p) = config::default_config_path() {
                println!("config:       {}", p.display());
            }
            Ok(())
        }
        Cmd::Login {
            client_id,
            client_secret,
        } => cmd_login(client_id, client_secret),
        Cmd::Peek { url } => cmd_peek(url).await,
        Cmd::Search {
            query,
            source,
            limit,
            json,
        } => cmd_search(query.join(" "), source, limit, json).await,
        Cmd::Get { hit, dest } => cmd_get(hit, dest).await,
        Cmd::RefreshSecrets { out } => cmd_refresh_secrets(out).await,
        Cmd::Doctor { update } => cmd_doctor(update).await,
        Cmd::UpdateYtdlp => cmd_update_ytdlp().await,
        Cmd::Mixxx(sub) => cmd_mixxx(sub),
    }
}

fn cmd_mixxx(sub: MixxxCmd) -> anyhow::Result<()> {
    use mixtape_mixxx::{paths::MixxxPaths, Db};

    let paths = MixxxPaths::discover().ok_or_else(|| {
        anyhow::anyhow!(
            "no Mixxx install discovered — set the settings dir with \
             the UI or create a mixtape-cli config entry"
        )
    })?;

    match sub {
        MixxxCmd::Where => {
            println!("settings dir: {}", paths.settings_dir.display());
            println!("db:           {}", paths.db_path.display());
            println!("config:       {}", paths.config_path.display());
            println!("controllers:  {}", paths.controllers_dir.display());
        }
        MixxxCmd::Snapshot => {
            let db = Db::open(&paths.db_path)?;
            let backup = db.snapshot()?;
            println!("wrote {}", backup.display());
            if db.is_mixxx_running() {
                println!(
                    "(Mixxx looked like it was running — snapshot is \
                          still coherent; SQLite online backup handles that)"
                );
            }
        }
        MixxxCmd::Push { name, dir } => {
            let paths_ordered = collect_audio_files(&dir)?;
            if paths_ordered.is_empty() {
                anyhow::bail!("no audio files in {}", dir.display());
            }
            let mut db = Db::open(&paths.db_path)?;
            let result = mixtape_mixxx::playlist::upsert(
                &mut db,
                mixtape_mixxx::playlist::PlaylistSpec {
                    name: &name,
                    ordered_paths: &paths_ordered,
                },
            )?;
            println!(
                "{} playlist id={} — {} written, {} missing",
                if result.created { "created" } else { "updated" },
                result.playlist_id,
                result.tracks_written,
                result.tracks_missing.len()
            );
            if !result.tracks_missing.is_empty() {
                println!("missing from Mixxx library (rescan and retry):");
                for p in &result.tracks_missing {
                    println!("  - {}", p.display());
                }
            }
            println!("backup: {}", result.backup_path.display());
        }
        MixxxCmd::Rescan {
            relaunch,
            mixxx_bin,
        } => {
            use mixtape_mixxx::rescan::{trigger, Strategy};
            let strategy = if relaunch {
                Strategy::RelaunchOnStartup
            } else {
                Strategy::Midi
            };
            let result = trigger(&paths, strategy, mixxx_bin.as_deref())?;
            match result.strategy {
                Strategy::Midi => {
                    println!("sent MIDI rescan CC — Mixxx should start scanning now");
                    println!(
                        "(if nothing happened, enable the Mixtape controller in \
                         Mixxx → Preferences → Controllers, then retry)"
                    );
                }
                Strategy::RelaunchOnStartup => {
                    if let Some(cfg) = result.config_path {
                        println!("patched {}", cfg.display());
                    }
                    if result.launched {
                        println!("launched Mixxx");
                    } else {
                        println!("staged the flag — start Mixxx yourself to trigger rescan");
                    }
                }
            }
        }
        MixxxCmd::InstallController { from } => {
            let src = from.unwrap_or_else(|| {
                // Assume we're running from the repo; otherwise user
                // should pass --from. CLI is a dev tool.
                PathBuf::from("mixxx-controller")
            });
            let report = mixtape_mixxx::rescan::install_controller_files(&paths, &src)?;
            println!("controllers dir: {}", report.controllers_dir.display());
            for f in &report.files {
                println!(
                    "  {}{} ({} bytes)",
                    if f.overwrote_existing { "↻ " } else { "+ " },
                    f.path.display(),
                    f.bytes
                );
            }
            if report.mixxx_was_running {
                println!();
                println!(
                    "note: Mixxx looks like it's running — restart it so it \
                     picks up the new preset."
                );
            }
            println!();
            #[cfg(target_os = "windows")]
            {
                println!("Next steps on Windows:");
                println!("  1. Install loopMIDI (http://www.tobias-erichsen.de/software/loopmidi.html).");
                println!("  2. Open loopMIDI and add a port named exactly: Mixtape");
                println!("  3. (Re)start Mixxx.");
                println!("  4. Mixxx → Preferences → Controllers → \"Mixtape\" → Enable");
                println!("     → Load Preset → \"Mixtape\" → Apply.");
                println!();
                println!(
                    "Mixxx's Controllers sidebar lists MIDI devices, not preset files, \
                     so without a virtual MIDI port named \"Mixtape\" nothing will \
                     appear even though the preset is installed."
                );
            }
            #[cfg(not(target_os = "windows"))]
            {
                println!("Now open Mixxx → Preferences → Controllers → \"Mixtape\"");
                println!("→ Enable → Load Preset: \"Mixtape\" → Apply.");
                println!();
                println!(
                    "If \"Mixtape\" isn't listed, Mixxx may need a restart — it only \
                     scans the controllers folder at startup."
                );
            }
        }
        MixxxCmd::DiagnoseController => {
            let d = mixtape_mixxx::rescan::diagnose(&paths);
            println!("Mixxx settings dir: {}", d.settings_dir.display());
            println!();
            println!("Candidate dirs we considered:");
            for c in &d.candidate_dirs {
                let marker = if c.has_db { "✓" } else if c.exists { "·" } else { " " };
                println!(
                    "  {marker} {}{}",
                    c.path.display(),
                    if c.has_db { "  (mixxxdb.sqlite present)" } else { "" }
                );
            }
            println!();
            println!("Preset files:");
            for f in &d.preset_files {
                if f.present {
                    println!("  ✓ {} ({} bytes)", f.path.display(), f.bytes);
                } else {
                    println!("  ✗ {} (MISSING)", f.path.display());
                }
            }
            println!();
            println!("Visible MIDI output ports:");
            if d.midi_ports.is_empty() {
                println!("  (none — the OS reports zero MIDI output ports)");
            } else {
                for p in &d.midi_ports {
                    let ok = p.to_ascii_lowercase().contains("mixtape");
                    println!("  {} {}", if ok { "✓" } else { "·" }, p);
                }
            }
            println!();
            let preset_ok = d.preset_files.iter().all(|f| f.present && f.bytes > 0);
            if !preset_ok {
                println!(
                    "Verdict: preset files aren't where Mixxx looks. \
                     Re-run `mixtape mixxx install-controller`, and check \
                     above whether a different candidate dir has the DB — \
                     that's the settings dir Mixxx is actually using."
                );
            } else if !d.mixtape_midi_port_found {
                println!(
                    "Verdict: no MIDI port named \"Mixtape\" is visible to the OS. \
                     Mixxx's Controllers sidebar lists DEVICES, not preset files, \
                     so without such a port nothing appears there. On Windows: \
                     install loopMIDI (http://www.tobias-erichsen.de/software/loopmidi.html), \
                     add a port named exactly \"Mixtape\", then restart Mixxx."
                );
            } else if d.mixxx_running {
                println!(
                    "Verdict: Mixxx looks like it's running. It scans controllers \
                     only at startup — close and reopen Mixxx."
                );
            } else {
                println!(
                    "Verdict: everything on our side looks correct. Open Mixxx → \
                     Preferences → Controllers → Mixtape → Enable → Load Preset \
                     \"Mixtape\" → Apply."
                );
            }
        }
        MixxxCmd::Scan => {
            let db = Db::open_readonly(&paths.db_path)?;
            let findings = mixtape_mixxx::cleanup::scan(&db)?;
            if findings.is_empty() {
                println!("no cleanup opportunities — your library looks tidy");
                return Ok(());
            }
            for f in &findings {
                println!(
                    "[{sev:<6}] {id}  {summary}",
                    sev = format!("{:?}", f.severity),
                    id = f.id,
                    summary = f.summary
                );
                for fix in &f.fixes {
                    println!("              apply --fix {}  ({})", fix.id, fix.label);
                }
            }
            println!();
            println!("{} findings total.", findings.len());
        }
        MixxxCmd::Apply { finding_id, fix } => {
            let mut db = Db::open(&paths.db_path)?;
            let r = mixtape_mixxx::cleanup::apply(&mut db, &finding_id, &fix)?;
            println!(
                "applied {fid} fix={fx} — {rows} row(s) changed",
                fid = r.finding_id,
                fx = r.fix_id,
                rows = r.rows_affected
            );
            for note in &r.notes {
                println!("  · {note}");
            }
            println!("backup: {}", r.backup_path.display());
        }
    }
    Ok(())
}

fn collect_audio_files(dir: &std::path::Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| {
            matches!(
                p.extension().and_then(|e| e.to_str()),
                Some("m4a" | "mp3" | "flac" | "wav" | "ogg" | "opus" | "aiff")
            )
        })
        .collect();
    out.sort();
    Ok(out)
}

async fn cmd_doctor(do_update: bool) -> anyhow::Result<()> {
    use mixtape_core::vendor;
    let http = reqwest::Client::builder()
        .user_agent(mixtape_core::spotify::client::USER_AGENT)
        .build()?;
    let dir = vendor::vendor_dir()
        .ok_or_else(|| anyhow::anyhow!("no data directory on this platform"))?;
    println!("vendor dir: {}", dir.display());

    let yt_dlp = vendor::ytdlp::ensure(&http, &dir).await?;
    println!("  yt-dlp   ✓ {}", yt_dlp.display());
    let ffmpeg = vendor::ffmpeg::ensure(&http, &dir).await?;
    println!("  ffmpeg   ✓ {}", ffmpeg.display());
    let deno = vendor::deno::ensure(&http, &dir).await?;
    println!("  deno     ✓ {}", deno.display());

    if do_update {
        println!("running yt-dlp -U …");
        let out = vendor::ytdlp::update(&yt_dlp).await?;
        for line in out.lines().take(10) {
            println!("  {line}");
        }
    }
    Ok(())
}

async fn cmd_update_ytdlp() -> anyhow::Result<()> {
    use mixtape_core::vendor;
    let dir = vendor::vendor_dir()
        .ok_or_else(|| anyhow::anyhow!("no data directory on this platform"))?;
    let yt_dlp = vendor::ytdlp::local_path(&dir)
        .filter(|p| p.exists())
        .ok_or_else(|| anyhow::anyhow!("no bundled yt-dlp — run `mixtape doctor` first"))?;
    let out = vendor::ytdlp::update(&yt_dlp).await?;
    print!("{out}");
    Ok(())
}

async fn cmd_refresh_secrets(out: Option<PathBuf>) -> anyhow::Result<()> {
    let http = reqwest::Client::builder()
        .user_agent(mixtape_core::spotify::client::USER_AGENT)
        .build()?;
    println!("→ fetching open.spotify.com …");
    let table = mixtape_core::spotify::secrets::scrape(&http).await?;
    let path = mixtape_core::spotify::secrets::save(&table, out.as_deref())?;
    println!("→ wrote {}", path.display());
    print!("→ refreshed {} entries: ", table.entries.len());
    let versions: Vec<_> = table.entries.iter().map(|(v, _)| format!("v{v}")).collect();
    println!("{}", versions.join(", "));
    Ok(())
}

async fn cmd_search(
    query: String,
    source: String,
    limit: u32,
    as_json: bool,
) -> anyhow::Result<()> {
    use mixtape_core::search::{self, SearchSource};
    let query = query.trim().to_string();
    if query.is_empty() {
        anyhow::bail!("empty query");
    }

    let cfg: Config = config::load()?;
    let http = reqwest::Client::builder()
        .user_agent(mixtape_core::spotify::client::USER_AGENT)
        .build()?;

    let hits = match source.as_str() {
        "spotify" => {
            let client = build_api_client(&cfg, &http)
                .ok_or_else(|| anyhow::anyhow!("no Spotify client could be built"))?;
            search::spotify_search(&client, &query, limit).await?
        }
        "youtube" | "yt" => {
            let ytdl = build_ytdl_options(&cfg).await;
            search::youtube_search(&ytdl, &query, limit.min(25) as u8).await?
        }
        other => anyhow::bail!("unknown --source {other} (try spotify or youtube)"),
    };

    if as_json {
        println!("{}", serde_json::to_string(&hits)?);
        return Ok(());
    }

    if hits.is_empty() {
        println!("no results for {query:?}");
        return Ok(());
    }

    println!(
        "{} results from {} for {:?}",
        hits.len(),
        match hits[0].source {
            SearchSource::Spotify => "Spotify",
            SearchSource::Youtube => "YouTube",
        },
        query
    );
    println!();
    // Pretty two-row-per-hit listing with aligned numbering so it reads
    // as a menu, not a wall of text.
    let n_width = hits.len().to_string().len();
    for (i, h) in hits.iter().enumerate() {
        let n = i + 1;
        let dur = if h.duration_ms > 0 {
            let total = h.duration_ms / 1000;
            format!("{}:{:02}", total / 60, total % 60)
        } else {
            "--:--".to_string()
        };
        let artist = if h.artist.is_empty() {
            h.uploader.as_deref().unwrap_or("—")
        } else {
            &h.artist
        };
        println!("  {n:>w$}. {title}", n = n, w = n_width, title = h.title);
        let mut meta_parts: Vec<String> = vec![artist.to_string()];
        if let Some(a) = &h.album {
            meta_parts.push(a.clone());
        }
        meta_parts.push(dur);
        println!(
            "  {pad}  {meta}",
            pad = " ".repeat(n_width),
            meta = meta_parts.join("  ·  ")
        );
    }
    println!();
    println!("To download one, pipe the JSON form into `mixtape get`:");
    println!(
        "  mixtape search --json {src} {q} | jq '.[N-1]' | mixtape get",
        src = if matches!(hits[0].source, SearchSource::Spotify) {
            "--source spotify"
        } else {
            "--source youtube"
        },
        q = shell_quote(&query),
    );
    Ok(())
}

fn shell_quote(s: &str) -> String {
    if s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

async fn cmd_get(hit_json: Option<String>, dest: Option<PathBuf>) -> anyhow::Result<()> {
    use mixtape_core::search::SearchHit;
    use mixtape_core::ytdl::{self, SingleRequest};

    let raw = match hit_json {
        Some(s) => s,
        None => {
            let mut buf = String::new();
            use std::io::Read;
            std::io::stdin().read_to_string(&mut buf)?;
            buf
        }
    };
    let raw = raw.trim();
    if raw.is_empty() {
        anyhow::bail!("expected a SearchHit on stdin or --hit <json>");
    }
    let hit: SearchHit = serde_json::from_str(raw)
        .with_context(|| "parsing SearchHit JSON — pass the output of `mixtape search --json` (a single element, e.g. via `jq '.[0]'`)")?;

    let cfg = config::load()?;
    let ytdl_opts = build_ytdl_options(&cfg).await;
    let dest_dir = dest.unwrap_or_else(|| {
        cfg.paths
            .dest_dir
            .clone()
            .unwrap_or_else(config::default_dest_dir)
            .join("Singles")
    });
    std::fs::create_dir_all(&dest_dir)
        .with_context(|| format!("creating {}", dest_dir.display()))?;

    let req = SingleRequest {
        title: hit.title.clone(),
        artist: hit.artist.clone(),
        youtube_url: hit.youtube_url.clone(),
    };

    println!("→ downloading {} — {}", req.artist, req.title);
    let last_pct = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let last_pct_cb = last_pct.clone();
    let on_progress = move |pct: f32| {
        let p = pct as u32;
        let prev = last_pct_cb.load(std::sync::atomic::Ordering::Relaxed);
        if p > prev {
            last_pct_cb.store(p, std::sync::atomic::Ordering::Relaxed);
            print!("\r  {p:>3}%   ");
            use std::io::Write;
            let _ = std::io::stdout().flush();
        }
    };
    let result = ytdl::fetch_single(&req, &dest_dir, &ytdl_opts, on_progress).await?;
    println!("\r  ✓ {}", result.path.display());
    Ok(())
}

async fn cmd_peek(url: String) -> anyhow::Result<()> {
    let cfg: Config = config::load()?;
    let http = reqwest::Client::builder()
        .user_agent(mixtape_core::spotify::client::USER_AGENT)
        .build()?;
    let spotify = build_api_client(&cfg, &http);
    let (pl, via) = mixtape_core::spotify::resolve_playlist(&http, spotify.as_ref(), &url).await?;
    println!(
        "playlist: {} ({} tracks) [via {via}]",
        pl.name,
        pl.tracks.len()
    );
    if let Some(owner) = &pl.owner {
        println!("owner:    {owner}");
    }
    println!();
    for t in &pl.tracks {
        println!(
            "  {:>3}. {} — {} [{}:{:02}]",
            t.playlist_position,
            t.artist,
            t.title,
            t.duration_ms / 60000,
            (t.duration_ms / 1000) % 60
        );
    }
    Ok(())
}

/// Assemble `YtdlOptions` using the best-available binaries:
/// user-configured paths → bundled vendor paths → `$PATH`.
///
/// Fires a background `yt-dlp -U` if the daily cooldown has expired —
/// this doesn't block the pipeline; worst case the user gets the new
/// yt-dlp next time.
async fn build_ytdl_options(cfg: &Config) -> mixtape_core::ytdl::YtdlOptions {
    use mixtape_core::vendor;
    use mixtape_core::ytdl::YtdlOptions;

    let vdir = vendor::vendor_dir();

    let yt_dlp = cfg
        .paths
        .yt_dlp
        .clone()
        .or_else(|| {
            vdir.as_deref()
                .and_then(vendor::ytdlp::local_path)
                .filter(|p| p.exists())
        })
        .unwrap_or_else(|| "yt-dlp".into());

    let ffmpeg = cfg.paths.ffmpeg.clone().or_else(|| {
        vdir.as_deref()
            .and_then(vendor::ffmpeg::local_path)
            .filter(|p| p.exists())
    });

    let deno = vdir
        .as_deref()
        .and_then(vendor::deno::local_path)
        .filter(|p| p.exists());

    // Fire a daily `yt-dlp -U` in the background. Silent; the point is
    // that next invocation gets a fresh binary.
    if let Some(dir) = vdir {
        if dir.exists() && !vendor::ytdlp::update_check_fresh(&dir) {
            let path = yt_dlp.clone();
            tokio::spawn(async move {
                match vendor::ytdlp::update(&path).await {
                    Ok(_) => tracing::info!("yt-dlp background update done"),
                    Err(e) => tracing::warn!(error = %e, "yt-dlp background update failed"),
                }
            });
        }
    }

    YtdlOptions {
        yt_dlp,
        ffmpeg,
        deno,
        ..Default::default()
    }
}

/// Build an auth-carrying Spotify API client if the user has configured
/// Client Credentials. Returns None otherwise — the embed path doesn't
/// need auth, so a missing API client is only a problem for playlists
/// the embed can't resolve.
fn build_api_client(cfg: &Config, http: &reqwest::Client) -> Option<SpotifyClient> {
    let anon = AnonymousAuth::new(http.clone());
    let creds = match (
        cfg.spotify.client_id.as_deref(),
        cfg.spotify.client_secret.as_deref(),
    ) {
        (Some(id), Some(secret)) if !id.is_empty() && !secret.is_empty() => {
            Some(ClientCredentialsAuth::new(id, secret, http.clone()))
        }
        _ => None,
    };
    let auth = Arc::new(HybridAuth::new(anon, creds));
    Some(SpotifyClient::new(http.clone(), auth))
}

fn cmd_config() -> anyhow::Result<()> {
    let cfg = config::load()?;
    println!("{}", toml::to_string_pretty(&cfg)?);
    Ok(())
}

fn cmd_login(id: String, secret: String) -> anyhow::Result<()> {
    let mut cfg = config::load()?;
    cfg.spotify.client_id = Some(id);
    cfg.spotify.client_secret = Some(secret);
    let path = config::save(&cfg)?;
    println!("wrote {}", path.display());
    Ok(())
}

async fn cmd_add(url: String, name: Option<String>, dest: Option<PathBuf>) -> anyhow::Result<()> {
    let cfg: Config = config::load()?;

    let http = reqwest::Client::builder()
        .user_agent(mixtape_core::spotify::client::USER_AGENT)
        .build()?;

    // The embed path handles most public playlists with no auth at all.
    // We still build an API client when credentials are present so that
    // private playlists and >50-track playlists can fall through to the
    // official Web API.
    let spotify = build_api_client(&cfg, &http);

    let dest_root = dest
        .or(cfg.paths.dest_dir.clone())
        .unwrap_or_else(config::default_dest_dir);
    std::fs::create_dir_all(&dest_root)
        .with_context(|| format!("creating {}", dest_root.display()))?;

    let ytdl = build_ytdl_options(&cfg).await;

    let on_progress: Arc<dyn Fn(Progress) + Send + Sync> = Arc::new(|p| match p {
        Progress::ResolvingPlaylist => println!("… reading playlist"),
        Progress::PlaylistResolved { track_count } => {
            println!("… {track_count} tracks to fetch");
        }
        Progress::DownloadingTrack {
            position,
            title,
            pct,
        } => {
            if pct > 0.0 {
                print!("\r  {:>3}. {} ({:>5.1}%)   ", position, title, pct);
                use std::io::Write;
                let _ = std::io::stdout().flush();
            } else {
                print!("\r  {:>3}. {}            ", position, title);
                use std::io::Write;
                let _ = std::io::stdout().flush();
            }
        }
        Progress::TrackDone { position, title } => {
            println!("\r  {:>3}. {}  ✓                       ", position, title);
        }
        Progress::TrackFailed {
            position,
            title,
            reason,
        } => {
            println!("\r  {:>3}. {}  ✗ {}", position, title, reason);
        }
        Progress::WritingPlaylist { path } => println!("… wrote {path}"),
        Progress::AllDone { downloaded, failed } => {
            println!("done: {downloaded} downloaded, {failed} failed");
        }
    });

    let result = pipeline::run(
        PipelineOptions {
            http: &http,
            spotify: spotify.as_ref(),
            playlist_url: &url,
            override_name: name.as_deref(),
            dest_root: &dest_root,
            ytdl,
        },
        on_progress,
    )
    .await?;

    println!();
    println!("playlist:  {}", result.playlist_name);
    println!("folder:    {}", result.playlist_dir.display());
    println!("m3u8:      {}", result.m3u_path.display());
    if !result.failed.is_empty() {
        println!("failures:");
        for (pos, title, reason) in &result.failed {
            println!("  {pos:>3}. {title}  —  {reason}");
        }
    }
    Ok(())
}
