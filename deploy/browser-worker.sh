#!/bin/bash
# Install separately from the daemon, with both browser and native controls off.
set -euo pipefail
umask 077
dir="$(cd "$(dirname "$0")" && pwd)"
src="$dir/browser"
if [[ ! -d "$src" ]]; then src="$dir/../workers/browser"; fi
base="${EA_DAEMON_HOME:-$HOME/.enterprise-agent}"
target="$base/bin/browser"
check(){
  [[ -f "$1/worker.mjs" && -f "$1/package-lock.json" && ! -L "$1" ]]
  (cd "$1" && node --check worker.mjs && npm ls --omit=dev --depth=0)
}
case "${1:-}" in
  doctor)
    check "$target"
    [[ -x "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" ]]
    node --version
    ;;
  stage)
    [[ -x "$base/bin/ea-daemon" && ! -L "$base/bin" ]]
    stage="$(mktemp -d "$base/bin/.browser-stage.XXXXXX")"
    trap 'rm -rf "$stage"' EXIT
    install -m 600 "$src"/{worker.mjs,package.json,package-lock.json,test.mjs} "$stage/"
    (cd "$stage" && npm ci --ignore-scripts --no-audit --no-fund && npm test)
    check "$stage"
    [[ ! -e "$target.next" && ! -L "$target.next" ]]
    mv "$stage" "$target.next"
    trap - EXIT
    ;;
  activate|rollback)
    if launchctl print "gui/$(id -u)/com.enterprise.agent.daemon" >/dev/null 2>&1; then
      echo "Stop the daemon first." >&2; exit 75
    fi
    python3 - "$base/data/config.toml" <<'PY'
import sys,tomllib
with open(sys.argv[1],"rb") as f:
    config=tomllib.load(f)
if any(config.get(k,{}).get("enabled",False) for k in ("browser","desktop")):
    sys.exit("Disable browser and desktop first.")
PY
    [[ ! -L "$target" && ! -L "$target.next" && ! -L "$target.previous" ]]
    if [[ "$1" == activate ]]; then
      check "$target.next"
      [[ ! -e "$target.previous" ]]
      if [[ -d "$target" ]]; then mv "$target" "$target.previous"; fi
      if ! mv "$target.next" "$target"; then
        if [[ -d "$target.previous" ]]; then mv "$target.previous" "$target"; fi
        exit 1
      fi
    else
      [[ ! -e "$target.next" ]]
      mv "$target" "$target.next"
      if [[ -d "$target.previous" ]]; then mv "$target.previous" "$target"; fi
    fi
    ;;
  *) echo 'browser-worker.sh stage|activate|doctor|rollback' >&2; exit 64 ;;
esac
