#!/usr/bin/env bash
# Fetch bundled yt-dlp + ffmpeg binaries for the current OS into vendor/.
# Run before `cargo tauri build` so the installer can carry them.
set -euo pipefail

cd "$(dirname "$0")/.."

OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
ARCH="$(uname -m)"

case "$OS" in
  linux)   DIR=vendor/linux ;;
  darwin)  DIR=vendor/macos ;;
  *)       echo "unsupported OS: $OS (run fetch-vendors.ps1 on Windows)"; exit 1 ;;
esac

mkdir -p "$DIR"

YT_DLP_URL="https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp"
echo "→ $YT_DLP_URL"
curl -L --fail --silent --show-error -o "$DIR/yt-dlp" "$YT_DLP_URL"
chmod +x "$DIR/yt-dlp"

# ffmpeg: static builds from John Van Sickle (Linux) or evermeet (macOS).
if [ "$OS" = "linux" ]; then
  FF_URL="https://johnvansickle.com/ffmpeg/releases/ffmpeg-release-${ARCH}-static.tar.xz"
  echo "→ $FF_URL"
  TMP=$(mktemp -d)
  curl -L --fail --silent --show-error -o "$TMP/ffmpeg.tar.xz" "$FF_URL"
  tar -xJf "$TMP/ffmpeg.tar.xz" -C "$TMP"
  find "$TMP" -maxdepth 2 -name ffmpeg -type f -exec cp {} "$DIR/ffmpeg" \;
  chmod +x "$DIR/ffmpeg"
  rm -rf "$TMP"
elif [ "$OS" = "darwin" ]; then
  FF_URL="https://evermeet.cx/ffmpeg/getrelease/zip"
  echo "→ $FF_URL"
  TMP=$(mktemp -d)
  curl -L --fail --silent --show-error -o "$TMP/ffmpeg.zip" "$FF_URL"
  unzip -q "$TMP/ffmpeg.zip" -d "$TMP"
  cp "$TMP/ffmpeg" "$DIR/ffmpeg"
  chmod +x "$DIR/ffmpeg"
  rm -rf "$TMP"
fi

echo "✓ vendored:"
ls -lh "$DIR"
