# Architecture

## Picture

```
            ┌──────────────────────────────────────────┐
            │              Tauri desktop app            │
            │                                           │
            │   WebView UI (HTML/CSS/JS)                │
            │       │                                   │
            │       │  invoke(…)   events(progress)     │
            │       ▼                                   │
            │   Tauri command handlers (Rust)           │
            │       │                                   │
            │       ├─────────┐                         │
            │       ▼         ▼                         │
            │   mixtape-core  mixtape-mixxx             │
            │       │             │                     │
            │       │             │   rusqlite          │
            │       │             ▼                     │
            │       │       mixxxdb.sqlite              │
            │       │                                   │
            │       │  spawn ─► vendor/yt-dlp(.exe)     │
            │       │  spawn ─► vendor/ffmpeg(.exe)     │
            │       │                                   │
            │       ▼                                   │
            │   open.spotify.com (scrape)               │
            │   music.youtube.com (yt-dlp)              │
            └──────────────────────────────────────────┘
                              │
                              │  file writes
                              ▼
                 <Mixxx library>/Mixtape/<playlist>/*.m4a

                              │
                              │  (optional) virtual MIDI CC
                              ▼
            ┌──────────────────────────────────────────┐
            │                   Mixxx                   │
            │                                           │
            │   mixxx-controller/Mixtape.scripts.js     │
            │     engine.setValue("[Library]",         │
            │                     "rescan_library",1)   │
            └──────────────────────────────────────────┘
```

## Flows

### Flow 1 — "Make me a set from this Spotify playlist"

1. User pastes URL, picks or confirms the playlist name, clicks Go.
2. `mixtape-core::spotify::fetch_playlist(url)` returns
   `PlaylistMeta { name, tracks: [{title, artist, album, duration_ms}] }`.
3. For each track, `mixtape-core::youtube::resolve(track)` picks a
   YouTube Music result by (artist match, title match, duration within
   ±3 s, prefer `song` result type). Returns a watch URL.
4. `mixtape-core::download::fetch_audio(url, dest)` shells out to the
   bundled `yt-dlp` with `-f bestaudio[ext=m4a]/bestaudio -x
   --audio-format m4a --embed-thumbnail --add-metadata --no-playlist`
   and streams progress back to the UI.
5. `mixtape-core::tag::write(path, track)` overrides whatever yt-dlp
   wrote with the canonical Spotify metadata (artist, title, album,
   track number = Spotify order).
6. `mixtape-mixxx::rescan::trigger()` tries MIDI first, falls back to
   `RescanOnStartup + relaunch` (and tells the user).
7. `mixtape-mixxx::playlist::upsert(name, ordered_paths)` resolves
   each path to `track_locations.id → library.id`, retries once if a
   path isn't in the library yet (racing the rescan), then INSERTs
   a Playlists row (if missing) and the PlaylistTracks rows in order,
   in a single transaction.

### Flow 2 — "Clean up my Mixxx library"

Read-only scan first, user sees a findings list grouped by severity,
then approves fixes one at a time (or "Apply all green").

Finding kinds:

| Kind                         | Severity | Fix                                           |
|------------------------------|----------|-----------------------------------------------|
| track_locations.fs_deleted=1 referenced by library | high | offer to drop library row (+ cascade from Playlists/PlaylistTracks) |
| duplicate track_locations    | high     | merge library rows pointing at same inode     |
| library.artist or title empty | medium  | re-read from file tags; if still empty, prompt |
| BPM/key missing              | low      | queue a Mixxx re-analysis (hint rescan)       |
| orphan PlaylistTracks (track_id gone) | medium | delete orphans                      |
| stale history playlists (hidden=2, older than N days) | low | archive to CSV, delete |

Every apply step snapshots `mixxxdb.sqlite` to
`mixxxdb.sqlite.mixtape-backup-YYYYMMDD-HHMMSS` first.

## Build & release

- `cargo tauri build` on Windows produces `.msi` (via WiX) and `.exe`
  (via NSIS) in `src-tauri/target/release/bundle/`.
- `cargo tauri build` on Linux produces `.deb` and `.AppImage`.
- CI: GitHub Actions matrix (`windows-latest`, `ubuntu-latest`), each
  job runs `scripts/fetch-vendors.*` to pull the right yt-dlp/ffmpeg
  binary into `vendor/<os>/` before building. Binaries are NOT committed.
- Code signing on Windows is out of scope for v0 — users will see a
  SmartScreen warning. Document it in the install page.

## Non-decisions (deliberate)

- **No telemetry.** Logs are local only.
- **No auto-update** in v0. GitHub Releases page is the update channel.
- **No MCP server** in v0. Revisit after the GUI flows feel right.
