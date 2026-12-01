#!/usr/bin/env bash
# One-shot smoke test for `mixtape add`.
#
# Usage:  scripts/smoke-test.sh [spotify-playlist-url]
#
# Uses the Spotify Mood Booster playlist by default (Spotify-curated,
# small, stable, public). Expect ~50 tracks downloaded into /tmp/mixtape-smoke.
set -euo pipefail

cd "$(dirname "$0")/.."

URL="${1:-https://open.spotify.com/playlist/37i9dQZF1DXdPec7aLusmQ}"
DEST="/tmp/mixtape-smoke"

rm -rf "$DEST"
mkdir -p "$DEST"

echo "→ building mixtape (release)"
cargo build --release -p mixtape-cli

echo "→ running: mixtape add $URL --dest $DEST"
./target/release/mixtape add "$URL" --dest "$DEST"

echo
echo "→ result tree:"
find "$DEST" -maxdepth 2 -type f | sort | head -20
echo
echo "→ m3u8 preview:"
find "$DEST" -maxdepth 1 -name '*.m3u8' -exec head -10 {} \;
