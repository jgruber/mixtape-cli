#!/usr/bin/env bash
# Install a .desktop entry + icons into ~/.local/share so GNOME (and
# every other freedesktop-based shell) renders the Mixtape logo instead
# of the generic "running process" glyph when the dev build is open.
#
# Safe to re-run — it just overwrites.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ICON_SRC="$ROOT/src-tauri/icons"
APP_DIR="$HOME/.local/share/applications"
ICON_DIR="$HOME/.local/share/icons/hicolor"
DESKTOP="$APP_DIR/mixtape-dev.desktop"

if [[ ! -f "$ICON_SRC/icon.png" ]]; then
    echo "error: $ICON_SRC/icon.png missing; nothing to install" >&2
    exit 1
fi

# Standard icon-theme layout: ~/.local/share/icons/hicolor/<size>/apps/mixtape.png
install -D -m 644 "$ICON_SRC/32x32.png"      "$ICON_DIR/32x32/apps/mixtape.png"
install -D -m 644 "$ICON_SRC/128x128.png"    "$ICON_DIR/128x128/apps/mixtape.png"
install -D -m 644 "$ICON_SRC/128x128@2x.png" "$ICON_DIR/256x256/apps/mixtape.png"
install -D -m 644 "$ICON_SRC/icon.png"       "$ICON_DIR/512x512/apps/mixtape.png"

install -d -m 755 "$APP_DIR"
cat > "$DESKTOP" <<EOF
[Desktop Entry]
Type=Application
Version=1.0
Name=Mixtape (dev)
Comment=Spotify playlists into your Mixxx library — dev build
Exec=$ROOT/scripts/run-dev.sh
Icon=mixtape
Terminal=false
Categories=AudioVideo;Music;
StartupNotify=true
StartupWMClass=org.grubernet.mixtape
EOF
chmod 644 "$DESKTOP"

# Rebuild caches — harmless if the tool is missing.
command -v gtk-update-icon-cache >/dev/null \
    && gtk-update-icon-cache -q -f "$ICON_DIR" 2>/dev/null \
    || true
command -v update-desktop-database >/dev/null \
    && update-desktop-database "$APP_DIR" 2>/dev/null \
    || true

echo "✓ Installed Mixtape dev-mode desktop integration."
echo "  .desktop: $DESKTOP"
echo "  icon:     mixtape (hicolor theme, 32/128/256/512 sizes)"
echo
echo "If the running app still shows the generic icon, grab the actual"
echo "WM_CLASS the window is using and adjust StartupWMClass to match:"
echo
echo "  xprop WM_CLASS   # then click the Mixtape window"
echo
echo "Expected to see something like \"org.grubernet.mixtape\"."
