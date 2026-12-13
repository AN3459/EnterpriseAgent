#!/usr/bin/env bash
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
[[ "$(uname -s)" == Darwin ]] || { printf 'Build this bundle on macOS.\n' >&2; exit 1; }
cd "$repo"
cargo build --release -p ea-daemon
mkdir -p "$repo/release"
stage="$(mktemp -d "$repo/release/.daemon-bundle.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
install -m 755 "$repo/target/release/ea-daemon" "$stage/ea-daemon"
install -m 755 "$repo/deploy/mac-mini-daemon.sh" "$stage/mac-mini-daemon.sh"
install -m 644 "$repo/deploy/enterprise.example.toml" "$stage/enterprise.example.toml"
bundle_entries=(ea-daemon mac-mini-daemon.sh enterprise.example.toml)
if [[ -d "$repo/deploy/wheels" ]]; then
  cp -R "$repo/deploy/wheels" "$stage/wheels"
  bundle_entries+=(wheels)
fi
tar -czf "$stage/bundle.tar.gz" -C "$stage" "${bundle_entries[@]}"
archive="$repo/release/ea-daemon-mac-mini-bundle.tar.gz"
mv -f "$stage/bundle.tar.gz" "$archive"
(cd "$repo/release" && shasum -a 256 "$(basename "$archive")" > "$(basename "$archive").sha256")
printf '%s\n' "$archive"
