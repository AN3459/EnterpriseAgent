#!/bin/bash
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
case "${1:-}" in
doctor) exec swift run --package-path "$root/apps/mac-bridge" EABridge --doctor ;;
*) exit 64 ;;
esac
