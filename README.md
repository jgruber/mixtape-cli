# Mixtape

Drop a Spotify playlist URL in. Get a Mixxx playlist out — audio files in
your library, metadata tagged, Mixxx library rescanned, playlist built in
Spotify order.

Also includes a metadata-cleanup assistant for your Mixxx library:
duplicate tracks, broken paths, missing BPM/key, stale history playlists.

## For whom

DJs who use [Mixxx](https://mixxx.org) and want to turn a curated Spotify
playlist into a workable set in one click. Not for people who want to
hand-write SQL at the mixxxdb.

## Status

v0 scaffold. Not functional yet.

## Platforms

- Windows 10/11 (primary) — MSI installer
- Linux — AppImage + .deb

## Install

Not yet. See [docs/architecture.md](docs/architecture.md) for the build plan.

## Build from source (dev)

```bash
# one-time: get a modern Rust toolchain
rustup update stable

# build the CLI (no GUI)
cargo build --release -p mixtape-cli

# optional: configure Spotify credentials (recommended; anonymous works
# but is fragile)
./target/release/mixtape login \
  --client-id YOUR_ID --client-secret YOUR_SECRET

# fetch a playlist
./target/release/mixtape add \
  https://open.spotify.com/playlist/37i9dQZF1DXdPec7aLusmQ \
  --dest ~/Music/Mixtape
```

Get Spotify dev credentials in two minutes at
[developer.spotify.com/dashboard](https://developer.spotify.com/dashboard):
create an app, copy the Client ID + Client Secret, run `mixtape login`.
No redirect URI needed — Mixtape only reads the public catalog.

## How it works, briefly

1. Mixtape reads the Spotify playlist page anonymously (no Spotify account
   needed) and gets the track list.
2. For each track, it finds the best YouTube audio match and downloads an
   m4a into `<your Mixxx library>/Mixtape/<playlist name>/`.
3. ID3/MP4 tags are written so Mixxx reads artist/title/album correctly.
4. Mixxx is told to rescan its library (via a small bundled controller
   script, or by relaunch with "Rescan on startup").
5. A Mixxx playlist with the same name is created (or updated) with the
   tracks in Spotify order by writing to `mixxxdb.sqlite` directly.

## Legal

You are responsible for having the right to download the audio you ask
for. This project does not bypass DRM and does not include or distribute
any copyrighted audio. It automates `yt-dlp`, which is the user's choice
of tool.

## License

Apache-2.0.
