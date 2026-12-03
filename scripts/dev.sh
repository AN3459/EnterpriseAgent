#!/usr/bin/env bash
#
# Developer launcher for macOS / Linux / Git Bash on Windows.
#
# Electron downloads its platform binary from GitHub during `npm install`. That host is often
# unreachable from mainland-China networks, which leaves `node_modules/electron` installed but
# without `dist/electron`. This script:
#   1. defaults ELECTRON_MIRROR to npmmirror (override with EA_ELECTRON_MIRROR),
#   2. repairs a partially installed Electron binary before launching,
#   3. optionally falls back to the npmmirror npm registry when npm/Electron downloads fail.
#
# Usage:
#   ./scripts/dev.sh
#   EA_SKIP_DAEMON=1 ./scripts/dev.sh
#   EA_DAEMON_URL=http://192.168.1.50:9800 ./scripts/dev.sh
set -euo pipefail

export DEEPSEEK_API_KEY="sk-9df3f38c04c244dc91c227cf52e16c30"

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
DESKTOP_DIR="$ROOT_DIR/apps/desktop"

ELECTRON_MIRROR="${EA_ELECTRON_MIRROR:-${ELECTRON_MIRROR:-https://npmmirror.com/mirrors/electron/}}"
export ELECTRON_MIRROR

if [ -n "${ELECTRON_SKIP_BINARY_DOWNLOAD:-}" ] && [ "${ELECTRON_SKIP_BINARY_DOWNLOAD}" != "0" ]; then
  echo "  ELECTRON_SKIP_BINARY_DOWNLOAD is set; clearing it for this dev launch so Electron can run."
  unset ELECTRON_SKIP_BINARY_DOWNLOAD
fi

NPM_REGISTRY="${EA_NPM_REGISTRY:-}"
NPM_REGISTRY_FALLBACK="${EA_NPM_REGISTRY_FALLBACK:-https://registry.npmmirror.com}"

electron_executable() {
  case "$(uname -s)" in
    Darwin)
      printf '%s\n' "$DESKTOP_DIR/node_modules/electron/dist/Electron.app/Contents/MacOS/Electron"
      ;;
    MINGW* | MSYS* | CYGWIN*)
      printf '%s\n' "$DESKTOP_DIR/node_modules/electron/dist/electron.exe"
      ;;
    *)
      printf '%s\n' "$DESKTOP_DIR/node_modules/electron/dist/electron"
      ;;
  esac
}

install_npm_dependencies() {
  local install_args=(install --no-audit --no-fund)
  if [ -n "$NPM_REGISTRY" ]; then
    install_args+=(--registry "$NPM_REGISTRY")
  fi

  echo "  Installing npm dependencies (Electron mirror: $ELECTRON_MIRROR)..."
  if npm "${install_args[@]}"; then
    return 0
  fi

  echo "  npm install failed; retrying with npm mirror $NPM_REGISTRY_FALLBACK ..." >&2
  npm install --no-audit --no-fund --registry "$NPM_REGISTRY_FALLBACK"
}

cd "$ROOT_DIR"

echo "[1/3] Preparing Node.js and Electron Desktop dependencies..."

if ! command -v node >/dev/null 2>&1; then
  echo "[error] Node.js is required (>=22). Install it from https://nodejs.org/." >&2
  exit 1
fi
if ! command -v npm >/dev/null 2>&1; then
  echo "[error] npm is required. Install Node.js (which bundles npm) first." >&2
  exit 1
fi

NODE_MAJOR="$(node -p 'process.versions.node.split(".")[0]')"
if [ "${NODE_MAJOR:-0}" -lt 22 ]; then
  echo "[error] Node.js >=22 is required; found $(node --version)." >&2
  exit 1
fi

if [ ! -d "$DESKTOP_DIR/node_modules" ] || [ ! -f "$DESKTOP_DIR/node_modules/electron/package.json" ]; then
  cd "$DESKTOP_DIR"
  install_npm_dependencies
  cd "$ROOT_DIR"
fi

ELECTRON_BIN="$(electron_executable)"
if [ ! -f "$ELECTRON_BIN" ]; then
  echo "  Electron binary is missing (common after a failed China-network install)."
  echo "  Repairing it via ELECTRON_MIRROR=$ELECTRON_MIRROR ..."

  cd "$DESKTOP_DIR"
  if [ -f node_modules/electron/install.js ]; then
    node node_modules/electron/install.js || true
  fi
  if [ ! -f "$ELECTRON_BIN" ]; then
    npm rebuild electron || true
  fi
  if [ ! -f "$ELECTRON_BIN" ]; then
    install_npm_dependencies
  fi
  cd "$ROOT_DIR"

  ELECTRON_BIN="$(electron_executable)"
  if [ ! -f "$ELECTRON_BIN" ]; then
    cat >&2 <<EOF
[error] Electron binary is still missing: $ELECTRON_BIN

Try manually:
  cd apps/desktop
  ELECTRON_MIRROR=$ELECTRON_MIRROR node node_modules/electron/install.js

If you are behind a proxy, also set HTTP_PROXY / HTTPS_PROXY before running this script.
EOF
    exit 1
  fi
fi

if [ "${EA_SKIP_DAEMON:-0}" = "1" ]; then
  echo "[2/3] Skipping ea-daemon build (EA_SKIP_DAEMON=1)."
else
  echo "[2/3] Building ea-daemon (release)..."
  if ! command -v cargo >/dev/null 2>&1; then
    echo "[error] cargo was not found. Install the Rust toolchain, or run with EA_SKIP_DAEMON=1 and point the app at a remote daemon." >&2
    exit 1
  fi
  cargo build --release -p ea-daemon
fi

if [ -n "${EA_DAEMON_URL:-}" ]; then
  echo "  Using daemon endpoint from EA_DAEMON_URL: $EA_DAEMON_URL"
fi

echo "[3/3] Building and launching EnterpriseAgent Desktop..."
cd "$DESKTOP_DIR"
exec npm start
