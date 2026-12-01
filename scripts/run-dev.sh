#!/usr/bin/env bash
# Launch Mixtape in dev mode from a desktop session.
#
# Requires a graphical session (X11 or Wayland). Not usable from an SSH
# tty-only shell; from such a shell, use `xvfb-run -a ./scripts/run-dev.sh`
# to verify startup headlessly.
set -euo pipefail

cd "$(dirname "$0")/.."

if [[ -z "${DISPLAY-}" && -z "${WAYLAND_DISPLAY-}" ]]; then
  echo "No DISPLAY/WAYLAND_DISPLAY set — Tauri needs a graphical session." >&2
  echo "If you're on SSH, either open a VNC/RDP session or run:" >&2
  echo "  xvfb-run -a $0  # headless smoke test" >&2
  exit 1
fi

# One-time per-run: refresh the desktop integration so GNOME shows the
# Mixtape icon instead of the generic "running process" fallback. Cheap
# and idempotent — matters whenever the icons change in icons/.
./scripts/install-dev-desktop.sh >/dev/null || true

# Fast path if cargo-tauri is installed.
if cargo tauri --version >/dev/null 2>&1; then
  exec cargo tauri dev
fi

# Fallback: run the binary directly. Same window, no hot-reload.
echo "(cargo-tauri not installed — falling back to 'cargo run')"
exec cargo run -p mixtape-app
