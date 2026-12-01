# Mixtape

Drop a Spotify playlist URL in. Get a Mixxx playlist out — audio files in
your library, metadata tagged, playlist built in Spotify order.

Also includes a metadata-cleanup scanner for your Mixxx library:
broken paths, duplicates, missing tags, orphan playlist entries, stale
history playlists.

## For whom

DJs who use [Mixxx](https://mixxx.org) and want to turn a curated Spotify
playlist into a workable set in one click. Not for people who want to
hand-write SQL at the mixxxdb.

## Status

**Alpha — functional.** The three headless crates (`mixtape-core`,
`mixtape-mixxx`, `mixtape-cli`) all work end-to-end; the Tauri desktop
shell compiles, has a wired UI, and streams pipeline progress live.
Installers are built via CI (`.github/workflows/release.yml`). What's
still outstanding is cosmetic + a few deliberate v0.2 items, listed
below.

What works today
- Resolving public Spotify playlists with no credentials (embed-page
  scraper) and private playlists with user-supplied Client ID + Secret
- Downloading each track as a tagged m4a via `yt-dlp` with full
  Deno-powered JS runtime (Proof-of-Origin / signature decipher)
- Writing a standard `.m3u8` playlist next to the audio files
- Upserting a Mixxx playlist by rewriting `PlaylistTracks` for
  `(name, hidden=0)`, inside a transaction, after an online-backup
  snapshot
- Triggering a library rescan via `RescanOnStartup=1` in `mixxx.cfg`
- Read-only cleanup scan across six finding kinds

What's v0.2 (deliberate)
- `cleanup::apply()` — surfacing findings is cheap; fixing them wants
  a careful undo story
- `rescan::Strategy::Midi` — needs a virtual MIDI loopback driver on
  Windows and the bundled controller script wired up
- GUI polish (real app icon, better progress animation, dark/light toggle)
- macOS DMG (CI matrix supports it; haven't tested)

## Platforms

- Windows 10/11 (primary) — MSI installer + NSIS .exe
- Linux — AppImage + .deb (x86_64)
- macOS — supported by the CI build but not actively tested

## Install

Install builds come from GitHub Releases. Grab the installer for your
OS from the latest [release page][releases], or build from source as
shown below.

[releases]: https://github.com/jgruber/mixtape-cli/releases

The first time you run Mixtape it downloads `yt-dlp`, `ffmpeg`, and
(optionally) `deno` into your app data dir. ~115 MB in total; one-time.

## CLI

The headless CLI ships alongside the GUI in the same install. Useful
for scripting and cron.

```bash
# Spotify playlist → m4a files + m3u8
mixtape add 'https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M'

# Inspect without downloading
mixtape peek 'https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M'

# Install / update the bundled tools
mixtape doctor
mixtape update-ytdlp

# Mixxx ops
mixtape mixxx where                          # where is mixxxdb.sqlite?
mixtape mixxx snapshot                       # backup the DB
mixtape mixxx push "Friday Set" ~/Music/Mix  # upsert a playlist
mixtape mixxx rescan --relaunch              # patch mixxx.cfg + relaunch
mixtape mixxx scan                           # read-only cleanup findings

# Private playlists (Spotify dev credentials):
mixtape login --client-id ID --client-secret SECRET
```

Private-playlist credentials come from
[developer.spotify.com/dashboard](https://developer.spotify.com/dashboard)
— create a free dev app, copy the Client ID + Client Secret. Public
playlists don't need them.

## Build from source

Prerequisites: a stable Rust toolchain (`rustup update stable`).

```bash
# Headless + CLI only — no system deps needed
cargo build --release -p mixtape-cli
cargo build --release -p mixtape-core

# Desktop app on Linux — needs webkit2gtk + friends
sudo apt install libwebkit2gtk-4.1-dev libayatana-appindicator3-dev \
                 librsvg2-dev libglib2.0-dev libgtk-3-dev libsoup-3.0-dev \
                 libjavascriptcoregtk-4.1-dev patchelf
./scripts/run-dev.sh                    # dev launch
cargo tauri build                       # .deb + AppImage

# Desktop app on Windows — needs Visual Studio Build Tools + WebView2
cargo tauri build                       # MSI + NSIS .exe
```

## How it works, briefly

1. **Resolve.** For public playlists, Mixtape reads
   `open.spotify.com/embed/playlist/<id>` and extracts the full
   tracklist from the page's `__NEXT_DATA__` — no API, no rate limit.
   Private playlists go through the official Web API using the user's
   Client Credentials.
2. **Download.** For each track, `yt-dlp` searches YouTube for
   `"artist title"`, downloads the best audio, transcodes to m4a via
   ffmpeg, embeds metadata + thumbnail. YouTube's JS Proof-of-Origin
   gates are solved by a local Deno runtime via yt-dlp's
   `--js-runtimes deno:…` option.
3. **M3U.** A UTF-8 `.m3u8` is written next to the files with relative
   paths, so the folder stays portable.
4. **Mixxx.** `mixtape mixxx push` opens `mixxxdb.sqlite`, takes an
   online-backup snapshot, and upserts a playlist row + rewrites
   `PlaylistTracks` in order — all in one transaction. We "own" a
   playlist with our name; a DJ-curated playlist with the same name
   gets rewritten by us, so rename yours if you don't want that.
5. **Rescan.** `mixtape mixxx rescan --relaunch` patches
   `[Library] RescanOnStartup=1` in `mixxx.cfg` and relaunches Mixxx.
   The MIDI-triggered rescan that works while Mixxx is running is v0.2.

## Architecture

- `crates/mixtape-core` — Spotify resolve, yt-dlp wrapper, tag writer,
  m3u8 writer, vendor-binary lifecycle. No Mixxx, no GUI.
- `crates/mixtape-mixxx` — direct `mixxxdb.sqlite` access via
  `rusqlite` (bundled). Snapshot-first write discipline; schema notes
  in [`docs/mixxx-schema-notes.md`](docs/mixxx-schema-notes.md).
- `crates/mixtape-cli` — the `mixtape` binary.
- `src-tauri` — desktop app shell (Tauri 2). Vanilla HTML/CSS/JS in
  `ui/`, no npm.

## Legal

You are responsible for having the right to download the audio you ask
for. This project does not bypass DRM and does not include or distribute
any copyrighted audio. It automates `yt-dlp`, which is your choice of
tool.

## License

Apache-2.0.
