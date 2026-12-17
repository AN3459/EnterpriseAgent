#!/usr/bin/env bash
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
[[ "$(uname -s)" == Darwin ]] || { printf 'Build this bundle on macOS.\n' >&2; exit 1; }
cd "$repo"
output="${EA_BUNDLE_OUTPUT:-$repo/release}"
mkdir -p "$output"
output="$(cd "$output" && pwd)"
cargo build --locked --release --jobs 4 -p ea-daemon
stage="$(mktemp -d "$output/.daemon-bundle.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
install -m 755 "$repo/target/release/ea-daemon" "$stage/ea-daemon"
if [[ -n "${EA_PILOT_SIGNING_TEAM:-}" ]]; then
  [[ "$EA_PILOT_SIGNING_TEAM" =~ ^[A-Z0-9]{10}$ && "$EA_PILOT_SIGNING_TEAM" == "${EA_TEAM_ID:?}" && "${EA_SIGN_IDENTITY:?}" != "-" ]]
  codesign --force --options runtime --timestamp --identifier com.enterpriseagent.daemon --sign "$EA_SIGN_IDENTITY" "$stage/ea-daemon"
  codesign --verify --strict -R="anchor apple generic and identifier \"com.enterpriseagent.daemon\" and certificate leaf[subject.OU] = \"$EA_TEAM_ID\"" "$stage/ea-daemon"
fi
install -m 755 "$repo/deploy/mac-mini-daemon.sh" "$stage/mac-mini-daemon.sh"
install -m 644 "$repo/deploy/enterprise.example.toml" "$stage/enterprise.example.toml"
mkdir "$stage/browser"
install -m 644 "$repo"/workers/browser/{worker.mjs,test.mjs,package.json,package-lock.json} "$stage/browser/"
install -m 755 "$repo"/deploy/{mac-bridge.sh,browser-worker.sh,desktop-pilot.py} "$stage/"
bundle_entries=(ea-daemon mac-mini-daemon.sh enterprise.example.toml browser mac-bridge.sh browser-worker.sh desktop-pilot.py)
if [[ -d "$repo/deploy/wheels" ]]; then
  cp -R "$repo/deploy/wheels" "$stage/wheels"
  bundle_entries+=(wheels)
fi
tar -czf "$stage/bundle.tar.gz" -C "$stage" "${bundle_entries[@]}"
archive="$output/ea-daemon-mac-mini-bundle.tar.gz"
mv -f "$stage/bundle.tar.gz" "$archive"
(cd "$output" && shasum -a 256 "$(basename "$archive")" > "$(basename "$archive").sha256")
printf '%s\n' "$archive"
