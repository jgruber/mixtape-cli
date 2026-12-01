# Mixtape — notes for future-me / Claude

## Non-negotiables

- **End user is a DJ, not a developer.** No terminal. No "install Python 3.11
  first." One installer, one icon, one screen for the common case.
- **Zero runtime dependencies on the user's machine** beyond what the
  installer places. No Python. No Node. No system libs the installer
  didn't bring.
- **Never touch audio files or the Mixxx DB without a reversible backup.**
  Snapshot `mixxxdb.sqlite` to a dated sibling before any write.
- **Never write to `mixxxdb.sqlite` while Mixxx is running** unless we
  own the write (Playlists/PlaylistTracks only, after a confirmed rescan).
  For any `library` or `track_locations` mutation, the app must detect
  the running `mixxx(.exe)` and refuse.

## Stack

- **Rust 2024 edition** across all crates.
- **Tauri 2** for the desktop shell (Windows MSI, Linux AppImage/deb).
- **Vanilla HTML/CSS/JS** in `ui/`. No npm, no build step beyond Tauri's.
  If the UI outgrows this, reach for Svelte, not React.
- **`rusqlite`** (bundled sqlite) for `mixxxdb.sqlite`. Never link against
  the OS sqlite — Mixxx may use features ours doesn't.
- **`reqwest`** + **`tokio`** for HTTP.
- **`lofty`** for audio tag read/write (handles m4a + mp3 + flac in one API).
- **Bundled binaries in `vendor/`**: `yt-dlp.exe`, `ffmpeg.exe` on Windows;
  Linux equivalents under `vendor/linux/`. Downloaded at build time by
  `scripts/fetch-vendors.*` — not committed. See `docs/architecture.md`.

## Crates

- `mixtape-core` — Spotify playlist scraping, YouTube resolution,
  download orchestration, tag writing. No Mixxx knowledge.
- `mixtape-mixxx` — `mixxxdb.sqlite` access, playlist upsert, rescan
  trigger, metadata-cleanup rules. No HTTP, no downloads.
- `mixtape-cli` — thin CLI binary over both. Used for scripting and for
  our own testing. Not what we ship to DJs.
- `src-tauri` — the Tauri app shell. Pulls in both libraries and exposes
  them to the UI as Tauri commands.

## Mixxx-side facts we rely on

Verified from `mixxxdj/mixxx/res/schema.xml`:

- `Playlists(id, name, position, hidden, date_created, date_modified, locked)`.
  `hidden=2` is reserved for history. For user playlists we use `hidden=0`.
- `PlaylistTracks(id, playlist_id, track_id, position, pl_datetime_added)`.
  `position` is 1-based, no uniqueness constraint. We use contiguous ints.
- `library.location` is an INTEGER FK to `track_locations(id)` despite the
  schema's confusing declared type.
- Mixxx has no CLI, no HTTP/OSC. Rescan triggers:
  1. Controller script we drop in Mixxx's `controllers/` dir that listens
     on a virtual MIDI CC and calls `engine.setValue("[Library]","rescan_library",1)`.
  2. Fallback: write `[Library] RescanOnStartup=1` to `mixxx.cfg`, relaunch.
- Mixxx does not pick up external edits to `library`/`track_locations`
  mid-run. Playlists/PlaylistTracks it does re-read on refresh.

See `docs/mixxx-schema-notes.md` for columns we actually read/write.

## What we are NOT building

- A replacement for Mixxx's own library UI.
- A general-purpose MCP server. (Maybe later, as a `mixtape-mcp` crate,
  but not v0. The agent's job in v0 is handled through the Tauri UI.)
- A Spotify downloader. We download YouTube audio that matches a
  Spotify track's metadata. That's it.
