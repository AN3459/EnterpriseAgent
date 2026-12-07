#!/usr/bin/env bash
set -euo pipefail
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
exec node "$repo/apps/desktop/tools/build-installer.mjs" "$@"
