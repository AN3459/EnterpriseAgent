#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

echo "Building release binary ea-daemon..."
cargo build --release -p ea-daemon

echo "Installing ea-daemon to /usr/local/bin/ea-daemon..."
sudo mkdir -p /usr/local/bin /var/lib/enterprise-agent
sudo cp "$ROOT_DIR/target/release/ea-daemon" /usr/local/bin/ea-daemon
sudo chmod +x /usr/local/bin/ea-daemon
sudo chown -R "$(whoami)" /var/lib/enterprise-agent

PLIST_DEST="$HOME/Library/LaunchAgents/com.enterprise.agentd.plist"
mkdir -p "$HOME/Library/LaunchAgents"
cp "$ROOT_DIR/deploy/com.enterprise.agentd.plist" "$PLIST_DEST"

echo "Installed launchd agent at $PLIST_DEST"
echo "Before loading, set your Bearer token inside $PLIST_DEST (EA_AUTH_TOKEN) if exposing on LAN, then run:"
echo "  launchctl unload \"$PLIST_DEST\" 2>/dev/null || true"
echo "  launchctl load -w \"$PLIST_DEST\""
