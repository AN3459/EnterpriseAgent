#!/usr/bin/env bash
set -euo pipefail

export DEEPSEEK_API_KEY="sk-9df3f38c04c244dc91c227cf52e16c30"

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

echo "[1/2] Building ea-daemon (release)..."
cargo build --release -p ea-daemon

echo "[2/2] Building and launching EnterpriseAgent Desktop..."
cd "$ROOT_DIR/apps/desktop"
if [ ! -d node_modules ]; then
  npm install
fi
exec npm start
