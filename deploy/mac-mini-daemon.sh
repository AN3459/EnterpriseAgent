#!/usr/bin/env bash
set -euo pipefail
umask 077

usage() {
  cat <<'HELP'
Usage: mac-mini-daemon.sh install [--admin-password PASSWORD] [--workspace-root DIRECTORY ...]
       mac-mini-daemon.sh update [--workspace-root DIRECTORY ...]
       mac-mini-daemon.sh preflight [--check-model]
       mac-mini-daemon.sh restore BACKUP_ARCHIVE
       mac-mini-daemon.sh status | logs | backup [--offline] | restart | stop | uninstall

A fresh installation prompts for the E1001 password when no password is supplied.
Install and update register a repositories directory alongside the daemon data directory.
The user LaunchAgent starts at login. Uninstall preserves data, credentials, backups and repositories.
HELP
}

fail() { printf '%s\n' "$*" >&2; exit 1; }
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
base="${EA_DAEMON_HOME:-$HOME/.enterprise-agent}"
agent_dir="${EA_LAUNCH_AGENTS_DIR:-$HOME/Library/LaunchAgents}"
label=com.enterprise.agent.daemon
domain="gui/$(id -u)"
service="$domain/$label"
plist="$agent_dir/$label.plist"
env_file="$base/daemon.env"
data="$base/data"
office_venv="$base/office-venv"
office_imports="import openpyxl, xlsxwriter, pandas, pptx, matplotlib, pypdfium2"
repositories="$base/repositories"
bin="$base/bin/ea-daemon"
runner="$base/bin/mac-mini-daemon.sh"
log="$base/logs/daemon.log"
command="${1:-help}"
case "$command" in
  help|-h|--help) usage; exit 0 ;;
  install|update|preflight|restore|status|logs|backup|restart|stop|uninstall|run) shift ;;
  *) usage >&2; exit 2 ;;
esac
[[ "$(uname -s)" == Darwin ]] || fail 'This service script requires macOS.'

workspace_root() {
  local path
  path="$(CDPATH= cd -- "$1" && pwd -P)" || fail 'Provide an accessible workspace directory.'
  [[ "$path" != *:* && "$path" != *$'\n'* ]] || fail 'Workspace paths cannot contain a colon or newline.'
  printf '%s\n' "$path"
}

password=
roots=()
check_model=false
offline_backup=false
restore_archive=
while [[ $# -gt 0 ]]; do
  case "$1" in
    --admin-password)
      [[ "$command" == install && $# -ge 2 ]] || fail 'Use --admin-password with install.'
      password="$2"; shift 2 ;;
    --workspace-root)
      [[ "$command" == install || "$command" == update ]] || fail 'Use --workspace-root with install or update.'
      [[ $# -ge 2 && -d "$2" ]] || fail 'Provide an existing workspace directory.'
      root="$(workspace_root "$2")"
      roots+=("$root"); shift 2 ;;
    --offline)
      [[ "$command" == backup ]] || fail 'Use --offline with backup.'
      offline_backup=true; shift ;;
    --check-model)
      [[ "$command" == preflight ]] || fail 'Use --check-model with preflight.'
      check_model=true; shift ;;
    *)
      if [[ "$command" == restore && -z "$restore_archive" && "$1" != -* ]]; then
        restore_archive="$1"; shift
      else
        fail "Unknown option: $1"
      fi ;;
  esac
done

read_config() {
  EA_HOST="${EA_HOST:-0.0.0.0}"
  EA_PORT="${EA_PORT:-9800}"
  EA_ALLOW_PRIVATE_EGRESS="${EA_ALLOW_PRIVATE_EGRESS:-true}"
  EA_WORKSPACE_ROOTS="${EA_WORKSPACE_ROOTS:-}"
  EA_AUTH_TOKEN=
  EA_OFFICE_PYTHON=
  if [[ -f "$env_file" ]]; then
    while IFS='=' read -r key value || [[ -n "${key:-}" ]]; do
      case "$key" in
        EA_HOST) EA_HOST="$value" ;;
        EA_PORT) EA_PORT="$value" ;;
        EA_ALLOW_PRIVATE_EGRESS) EA_ALLOW_PRIVATE_EGRESS="$value" ;;
        EA_WORKSPACE_ROOTS) EA_WORKSPACE_ROOTS="$value" ;;
        EA_AUTH_TOKEN) EA_AUTH_TOKEN="$value" ;;
        EA_OFFICE_PYTHON) EA_OFFICE_PYTHON="$value" ;;
      esac
    done < "$env_file"
  fi
  [[ "$EA_PORT" =~ ^[0-9]{1,5}$ ]] && (( 10#$EA_PORT >= 1 && 10#$EA_PORT <= 65535 )) ||
    fail 'EA_PORT must be between 1 and 65535.'
  [[ "$EA_ALLOW_PRIVATE_EGRESS" == true || "$EA_ALLOW_PRIVATE_EGRESS" == false ]] ||
    fail 'EA_ALLOW_PRIVATE_EGRESS must be true or false.'
  export EA_HOST EA_PORT EA_ALLOW_PRIVATE_EGRESS EA_WORKSPACE_ROOTS EA_AUTH_TOKEN EA_OFFICE_PYTHON
  export EA_DATA_DIR="$data"
}

is_loaded() { launchctl print "$service" >/dev/null 2>&1; }
stop_service() {
  if is_loaded; then launchctl bootout "$service"; fi
}

wait_ready() {
  local attempt health readiness
  for ((attempt = 0; attempt < 40; attempt++)); do
    health="$(curl -fsS --max-time 1 "http://127.0.0.1:$EA_PORT/api/health" 2>/dev/null || true)"
    readiness="$(curl -fsS --max-time 1 "http://127.0.0.1:$EA_PORT/api/readiness" 2>/dev/null || true)"
    if [[ "$health" == *'"auth_required":true'* ]] &&
      [[ "$readiness" != *'"ready":false'* && "$readiness" != *'"draining":true'* ]] &&
      printf 'header = "Authorization: Bearer %s"\n' "$EA_AUTH_TOKEN" |
        curl --config - -fsS --max-time 1 "http://127.0.0.1:$EA_PORT/api/config" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.25
  done
  printf 'Daemon did not become ready. Check %s\n' "$log" >&2
  return 1
}

drain_before_stop() {
  local ledger="$base/logs/pre-maintenance-ledger.log"
  if is_loaded && [[ -x "$bin" ]]; then
    mkdir -p "$base/logs"
    {
      printf '[%s] draining daemon before %s\n' "$(date -u '+%Y-%m-%dT%H:%M:%SZ')" "$command"
      "$bin" drain --port "$EA_PORT" --auth-token "$EA_AUTH_TOKEN" --timeout-secs "${EA_DRAIN_TIMEOUT:-15}" || true
    } >> "$ledger" 2>&1
  fi
}

start_service() {
  launchctl enable "$service" &&
    launchctl bootstrap "$domain" "$plist" &&
    wait_ready
}

show_addresses() {
  local ip host address
  ip="$(ipconfig getifaddr en0 2>/dev/null || ipconfig getifaddr en1 2>/dev/null || true)"
  host="$(scutil --get LocalHostName 2>/dev/null || true)"
  if [[ -n "$ip" ]]; then printf 'LAN: http://%s:%s\n' "$ip" "$EA_PORT"; fi
  if [[ -n "$host" ]]; then printf 'Bonjour: http://%s.local:%s\n' "$host" "$EA_PORT"; fi
  address="${ip:-${host:+$host.local}}"
  printf 'Admin: E1001\nGateway token file: %s\n' "$env_file"
  printf 'From a development Mac with daemon.env copied into the repository directory:\n'
  printf './deploy/build-client-installer.sh --server http://%s:%s --token-file ./daemon.env --platform all\n' \
    "${address:-127.0.0.1}" "$EA_PORT"
}

office_python_ready() {
  [[ -x "$office_venv/bin/python3" ]] &&
    "$office_venv/bin/python3" -I -c "$office_imports" >/dev/null 2>&1
}

office_renderer_ready() {
  [[ -x "${EA_SOFFICE_BIN:-/Applications/LibreOffice.app/Contents/MacOS/soffice}" ]] ||
    command -v soffice >/dev/null 2>&1 || command -v libreoffice >/dev/null 2>&1
}

provision_office() {
  local -a packages install_args
  packages=(openpyxl==3.1.5 xlsxwriter==3.2.5 pandas==2.2.3 python-pptx==1.0.2 matplotlib==3.9.4 pypdfium2==5.15.2)
  local stamp="${packages[*]}"
  if office_python_ready && [[ -f "$office_venv/.ea-office-packages" ]] &&
    [[ "$(cat "$office_venv/.ea-office-packages")" == "$stamp" ]]; then return 0; fi

  if [[ ! -x "$office_venv/bin/python3" ]]; then
    if command -v python3 >/dev/null 2>&1 &&
      python3 -I -c 'import sys; raise SystemExit(not ((3, 9) <= sys.version_info[:2] <= (3, 13)))' >/dev/null 2>&1; then
      python3 -m venv "$office_venv" || return 1
    elif command -v uv >/dev/null 2>&1; then
      UV_PYTHON_DOWNLOADS=never uv venv --seed --python '>=3.9,<3.14' "$office_venv" || return 1
    else
      return 1
    fi
  fi

  install_args=(--disable-pip-version-check --no-input --timeout 5 --retries 0 --only-binary=:all:)
  if [[ -d "$script_dir/wheels" ]]; then
    install_args+=(--no-index --find-links "$script_dir/wheels")
  fi
  "$office_venv/bin/python3" -I -m pip install "${install_args[@]}" "${packages[@]}" || return 1
  office_python_ready || return 1
  printf '%s\n' "$stamp" > "$office_venv/.ea-office-packages"
}

# launchd does not inherit the interactive shell's package-manager search paths.
export PATH="${PATH:-/usr/bin:/bin:/usr/sbin:/sbin}:/opt/homebrew/bin:/usr/local/bin"
read_config
case "$command" in
  run)
    [[ -n "$EA_AUTH_TOKEN" ]] || fail 'Gateway token is missing from daemon.env.'
    exec "$bin" serve ;;
  status)
    [[ -x "$bin" ]] || fail 'Run install first.'
    show_addresses
    if office_python_ready; then
      printf 'Office Python Runtime: ready (%s)\n' "$office_venv/bin/python3"
    else
      printf 'Office Python Runtime: missing\n'
    fi
    if office_renderer_ready; then
      printf 'LibreOffice Visual Renderer: ready\n'
    else
      printf 'LibreOffice Visual Renderer: missing (brew install --cask libreoffice)\n'
    fi
    exec "$bin" status ;;
  preflight)
    [[ -x "$bin" ]] || fail 'Run install first (or pass an installed ea-daemon binary).'
    preflight_args=(--data-dir "$data" --port "$EA_PORT" --auth-token "$EA_AUTH_TOKEN")
    if "$check_model"; then preflight_args+=(--check-model); fi
    "$bin" preflight "${preflight_args[@]}"
    if office_python_ready; then
      printf 'Office Python Runtime: ready (%s)\n' "$office_venv/bin/python3"
    else
      printf 'Office Python Runtime: missing\n'
    fi
    if office_renderer_ready; then
      printf 'LibreOffice Visual Renderer: ready\n'
    else
      printf 'LibreOffice Visual Renderer: missing\n'
    fi
    printf 'Service user note: user LaunchAgent (%s) is for interactive sessions; production unattended hosts should use a dedicated low-privilege LaunchDaemon.\n' "$service"
    exit 0 ;;
  logs)
    [[ -f "$log" ]] || fail 'The daemon log does not exist yet.'
    exec tail -n 100 -f "$log" ;;
esac

mkdir -p "$base"/{bin,data,logs,backups} "$agent_dir"
lock="$base/.deploy-lock"
mkdir "$lock" 2>/dev/null || fail 'Another service operation is in progress.'
stage=
resume_service=false
cleanup() {
  local code=$?
  trap - EXIT
  if "$resume_service" && ! is_loaded; then start_service || code=1; fi
  if [[ -n "$stage" ]]; then rm -rf "$stage"; fi
  rmdir "$lock"
  exit "$code"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

case "$command" in
  stop) stop_service; exit ;;
  uninstall)
    stop_service
    rm -f "$plist" "$bin" "$runner"
    printf 'Service removed. Data and credentials are retained under %s\n' "$base"
    exit ;;
  restart)
    [[ -x "$bin" && -f "$plist" ]] || fail 'Run install first.'
    stop_service
    start_service
    exit ;;
  backup)
    [[ -f "$data/enterprise_agent.db" ]] || fail 'No daemon database to back up.'
    if is_loaded; then
      if "$offline_backup"; then fail 'Offline backup refused while the service is loaded.'; fi
      drain_before_stop
      resume_service=true
      stop_service
    fi
    archive="$(mktemp "$base/backups/.backup.XXXXXX")"
    if ! tar -czf "$archive" -C "$base" data; then
      rm -f "$archive"
      fail 'Could not create backup.'
    fi
    name="$base/backups/enterprise-agent-$(date -u '+%Y%m%dT%H%M%SZ')-${archive##*.}.tar.gz"
    mv -f "$archive" "$name"
    shasum -a 256 "$name" > "$name.sha256"
    daemon_ver="$("$bin" --version 2>/dev/null | head -n 1 || printf 'unknown')"
    cat > "$name.manifest.json" <<MANIFEST
{
  "created_at_utc": "$(date -u '+%Y-%m-%dT%H:%M:%SZ')",
  "archive": "${name##*/}",
  "daemon_version": "$daemon_ver",
  "workspace_roots": "$EA_WORKSPACE_ROOTS",
  "note": "Back up external unpushed git repositories and encrypted secret recovery materials separately."
}
MANIFEST
    printf 'Backup saved to %s (checksum: %s.sha256)\n' "$name" "$name"
    exit ;;
  restore)
    [[ -n "$restore_archive" && -f "$restore_archive" ]] || fail 'Provide a valid backup archive path.'
    ! is_loaded || fail 'Stop the daemon first (mac-mini-daemon.sh stop) before restoring.'
    if [[ -f "$restore_archive.sha256" ]]; then
      (cd "$(dirname "$restore_archive")" && shasum -a 256 -c "$(basename "$restore_archive.sha256")") ||
        fail 'Backup archive SHA-256 verification failed.'
    fi
    stage="$(mktemp -d "$base/.restore.XXXXXX")"
    tar -xzf "$restore_archive" -C "$stage"
    [[ -f "$stage/data/enterprise_agent.db" ]] || fail 'Backup archive does not contain data/enterprise_agent.db.'
    if command -v sqlite3 >/dev/null 2>&1; then
      integrity="$(sqlite3 "$stage/data/enterprise_agent.db" 'PRAGMA quick_check;' || true)"
      [[ "$integrity" == "ok" ]] || fail "Restored database failed integrity check: $integrity"
    elif [[ -x "$bin" ]]; then
      "$bin" preflight --data-dir "$stage/data"
    fi
    if [[ -d "$data" ]]; then
      mv "$data" "$base/data.pre-restore.$(date -u '+%Y%m%dT%H%M%SZ')"
    fi
    mv "$stage/data" "$data"
    printf 'Restored daemon data into %s.\nIsolation reminder: verify egress/connector tokens, disable stale routines, and reconcile worktrees before starting the daemon.\n' "$data"
    exit ;;
esac

if [[ "$command" == update && ( ! -f "$env_file" || ! -x "$bin" ) ]]; then
  fail 'Run install before update.'
fi

mkdir -p "$repositories"
repository_root="$(workspace_root "$repositories")"
data_root="$(cd "$data" && pwd -P)"
[[ "$repository_root" != / && "$data_root" != / &&
   "$repository_root/" != "$data_root/"* && "$data_root/" != "$repository_root/"* ]] ||
  fail 'The repository workspace must be outside the daemon data directory.'
[[ -w "$repository_root" ]] || fail 'The repository workspace must be writable by the daemon user.'
roots+=("$repository_root")

stage="$(mktemp -d "$base/.deploy.XXXXXX")"
if [[ -x "$script_dir/ea-daemon" ]]; then
  source_bin="$script_dir/ea-daemon"
else
  repo="$(cd "$script_dir/.." && pwd)"
  [[ -f "$repo/crates/ea-daemon/Cargo.toml" ]] || fail 'Place ea-daemon next to the script or run it from the repository.'
  (cd "$repo" && cargo build --release -p ea-daemon)
  source_bin="$repo/target/release/ea-daemon"
fi
install -m 700 "$source_bin" "$stage/ea-daemon"
"$stage/ea-daemon" --version
install -m 700 "${BASH_SOURCE[0]}" "$stage/runner"

if [[ ! -f "$data/enterprise_agent.db" ]]; then : > "$base/.initialize-credentials"; fi
if [[ -f "$base/.initialize-credentials" || -n "$password" ]]; then
  [[ "$command" == install ]] || fail 'Finish initializing credentials with install.'
  if [[ -z "$password" ]]; then
    [[ -t 0 ]] || fail 'Provide --admin-password for an unattended installation.'
    read -r -s -p 'New password for E1001: ' password
    printf '\n'
    read -r -s -p 'Confirm password: ' confirmation
    printf '\n'
    [[ "$password" == "$confirmation" ]] || fail 'Passwords do not match.'
  fi
  [[ "$password" != 123456 && "${#password}" -ge 6 ]] || fail 'Choose a password of at least 6 characters other than the demo password.'
  if [[ -f "$base/.initialize-credentials" ]]; then
    # The remaining seeded accounts must be provisioned by an administrator before use.
    for employee in E1002 E1003; do
      openssl rand -hex 24 | "$stage/ea-daemon" set-password --principal "$employee" --password-stdin
    done
  fi
  printf '%s\n' "$password" | "$stage/ea-daemon" set-password --principal E1001 --password-stdin
  unset password
  rm -f "$base/.initialize-credentials"
fi

EA_AUTH_TOKEN="${EA_AUTH_TOKEN:-$(openssl rand -hex 24)}"
[[ "$EA_AUTH_TOKEN" =~ ^[A-Za-z0-9._~-]+$ ]] || fail 'Invalid gateway token in daemon.env.'
for root in "${roots[@]}"; do
  case ":$EA_WORKSPACE_ROOTS:" in
    *":$root:"*) ;;
    *) EA_WORKSPACE_ROOTS="${EA_WORKSPACE_ROOTS:+$EA_WORKSPACE_ROOTS:}$root" ;;
  esac
done
if ! provision_office > "$base/logs/office-runtime.log" 2>&1; then
  printf 'Office Python dependencies could not be installed. See %s. To install offline, place wheels in %s/wheels and rerun this command.\n' \
    "$base/logs/office-runtime.log" "$script_dir" >&2
fi
if office_python_ready; then
  EA_OFFICE_PYTHON="$(cd "$office_venv" && pwd -P)/bin/python3"
else
  EA_OFFICE_PYTHON=
fi
printf 'EA_HOST=%s\nEA_PORT=%s\nEA_AUTH_TOKEN=%s\nEA_ALLOW_PRIVATE_EGRESS=%s\nEA_WORKSPACE_ROOTS=%s\nEA_OFFICE_PYTHON=%s\n' \
  "$EA_HOST" "$EA_PORT" "$EA_AUTH_TOKEN" "$EA_ALLOW_PRIVATE_EGRESS" "$EA_WORKSPACE_ROOTS" "$EA_OFFICE_PYTHON" > "$stage/daemon.env"

xml_escape() { printf '%s' "$1" | sed -e 's/\&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'; }
cat > "$stage/agent.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>$label</string>
  <key>ProgramArguments</key><array>
    <string>/usr/bin/caffeinate</string><string>-i</string><string>-s</string>
    <string>/bin/bash</string><string>$(xml_escape "$runner")</string><string>run</string>
  </array>
  <key>EnvironmentVariables</key><dict>
    <key>EA_DAEMON_HOME</key><string>$(xml_escape "$base")</string>
  </dict>
  <key>WorkingDirectory</key><string>$(xml_escape "$data")</string>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>$(xml_escape "$log")</string>
  <key>StandardErrorPath</key><string>$(xml_escape "$log")</string>
</dict></plist>
PLIST
plutil -lint "$stage/agent.plist"

# Stage everything before stopping the current process.
for file in "$bin" "$runner" "$env_file" "$plist"; do
  if [[ -f "$file" ]]; then cp -p "$file" "$stage/old-${file##*/}"; fi
done
was_running=false
if is_loaded; then
  was_running=true
  drain_before_stop
fi
stop_service
mv -f "$stage/ea-daemon" "$bin"
mv -f "$stage/runner" "$runner"
mv -f "$stage/daemon.env" "$env_file"
mv -f "$stage/agent.plist" "$plist"
chmod 600 "$env_file" "$plist"
if ! start_service; then
  stop_service
  for file in "$bin" "$runner" "$env_file" "$plist"; do
    if [[ -f "$stage/old-${file##*/}" ]]; then mv -f "$stage/old-${file##*/}" "$file"; fi
  done
  if "$was_running"; then read_config; start_service; fi
  fail 'Service failed to start. Previous installation files were restored where available.'
fi
"$bin" status
printf 'Repository workspace: %s\n' "$repository_root"
show_addresses
