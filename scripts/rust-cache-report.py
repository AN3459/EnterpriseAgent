#!/usr/bin/env python3
"""Read-only Cargo cache inventory, budget check, and clean-preview tool.

Never deletes files automatically. Supports fast snapshot reads, `--deep` inode-deduped
scans, and `--preview-clean` safety validation against workspace boundaries.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path
from typing import Any

GIB = 1024 ** 3
WARN_DEBUG_BYTES = 30 * GIB
CRITICAL_DEBUG_BYTES = 60 * GIB
WARN_DEPS_ENTRIES = 100_000
CRITICAL_FREE_BYTES = 15 * GIB


def run_cmd(args: list[str], cwd: Path | None = None) -> tuple[int, str, str]:
    proc = subprocess.run(
        args,
        cwd=str(cwd) if cwd else None,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        check=False,
    )
    return proc.returncode, proc.stdout, proc.stderr


def load_cargo_metadata(repo_root: Path) -> dict[str, Any]:
    code, out, err = run_cmd(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
        cwd=repo_root,
    )
    if code != 0:
        raise RuntimeError(f"cargo metadata failed (exit {code}): {err.strip()}")
    return json.loads(out)


def host_platform() -> str:
    code, out, _ = run_cmd(["rustc", "-vV"])
    if code == 0:
        for line in out.splitlines():
            if line.startswith("host:"):
                return line.split(":", 1)[1].strip()
    return sys.platform


def inode_dedup_scan(root: Path) -> dict[str, Any]:
    """Walk `root` counting unique (st_dev, st_ino) physical bytes and top categories."""
    t0 = time.monotonic()
    seen: set[tuple[int, int]] = set()
    total_bytes = 0
    total_files = 0
    total_dirs = 0
    categories: dict[str, int] = {
        "debug/deps": 0,
        "debug/incremental": 0,
        "debug/build": 0,
        "debug/other": 0,
        "release": 0,
        "other_targets": 0,
    }
    deps_entries = 0

    if not root.exists():
        return {
            "exists": False,
            "total_bytes": 0,
            "total_files": 0,
            "total_dirs": 0,
            "deps_entries": 0,
            "categories": categories,
            "scan_duration_sec": round(time.monotonic() - t0, 3),
        }

    debug_deps = root / "debug" / "deps"
    if debug_deps.is_dir():
        try:
            with os.scandir(debug_deps) as it:
                deps_entries = sum(1 for _ in it)
        except OSError:
            deps_entries = -1

    stack = [root]
    while stack:
        cur = stack.pop()
        try:
            with os.scandir(cur) as it:
                for entry in it:
                    try:
                        if entry.is_dir(follow_symlinks=False):
                            total_dirs += 1
                            stack.append(Path(entry.path))
                        else:
                            st = entry.stat(follow_symlinks=False)
                            key = (st.st_dev, st.st_ino)
                            size = getattr(st, "st_blocks", 0) * 512 if hasattr(st, "st_blocks") and st.st_blocks > 0 else st.st_size
                            # Track logical unique inode size when blocks is 0 (small files)
                            if size == 0 and st.st_size > 0:
                                size = st.st_size
                            if key not in seen:
                                seen.add(key)
                                total_bytes += size
                                rel = Path(entry.path).relative_to(root).parts
                                bucket = "other_targets"
                                if len(rel) >= 1:
                                    top = rel[0]
                                    if top == "debug":
                                        sub = rel[1] if len(rel) >= 2 else ""
                                        if sub == "deps":
                                            bucket = "debug/deps"
                                        elif sub == "incremental":
                                            bucket = "debug/incremental"
                                        elif sub == "build":
                                            bucket = "debug/build"
                                        else:
                                            bucket = "debug/other"
                                    elif top == "release":
                                        bucket = "release"
                                categories[bucket] += size
                            total_files += 1
                    except OSError:
                        continue
        except OSError:
            continue

    return {
        "exists": True,
        "total_bytes": total_bytes,
        "total_files": total_files,
        "total_dirs": total_dirs,
        "deps_entries": deps_entries,
        "categories": categories,
        "scan_duration_sec": round(time.monotonic() - t0, 3),
    }


def evaluate_budget(debug_bytes: int, deps_entries: int, free_bytes: int) -> tuple[str, list[str]]:
    alerts: list[str] = []
    level = "ok"
    if debug_bytes >= CRITICAL_DEBUG_BYTES:
        level = "critical"
        alerts.append(
            f"debug target size {debug_bytes / GIB:.2f} GiB exceeds 60 GiB maintenance threshold"
        )
    elif debug_bytes >= WARN_DEBUG_BYTES:
        level = "warn"
        alerts.append(
            f"debug target size {debug_bytes / GIB:.2f} GiB exceeds 30 GiB warning threshold"
        )
    if deps_entries >= WARN_DEPS_ENTRIES:
        if level == "ok":
            level = "warn"
        alerts.append(
            f"debug/deps contains {deps_entries} entries (>= {WARN_DEPS_ENTRIES}); consider `--runner isolated` or scheduled maintenance"
        )
    if free_bytes < CRITICAL_FREE_BYTES:
        level = "critical"
        alerts.append(
            f"volume free space {free_bytes / GIB:.2f} GiB is below 15 GiB critical threshold"
        )
    return level, alerts


def detect_active_build_or_daemon_processes(repo_root: Path) -> list[str]:
    if sys.platform.startswith("win"):
        return []
    code, out, _ = run_cmd(["ps", "-eo", "pid,command"])
    if code != 0:
        return []
    hits: list[str] = []
    repo_str = str(repo_root)
    my_pid = str(os.getpid())
    for line in out.splitlines()[1:]:
        parts = line.strip().split(None, 1)
        if len(parts) != 2:
            continue
        pid, cmd = parts
        if pid == my_pid:
            continue
        exe = os.path.basename(cmd.split()[0]) if cmd.split() else ""
        if exe in ("cargo", "rustc", "ea-daemon", "ea-daemon.exe"):
            hits.append(f"pid={pid}: {cmd}")
    return hits


def validate_clean_preview(
    workspace_root: Path,
    target_dir: Path,
) -> dict[str, Any]:
    """Validate safe clean boundaries and produce a read-only preview without deleting anything."""
    ws_resolved = workspace_root.resolve()
    tgt_resolved = target_dir.resolve()
    is_symlink = target_dir.is_symlink()
    inside_workspace = tgt_resolved == ws_resolved / "target" or str(tgt_resolved).startswith(
        str(ws_resolved) + os.sep
    )
    debug_dir = tgt_resolved / "debug"
    debug_daemon = debug_dir / ("ea-daemon.exe" if sys.platform.startswith("win") else "ea-daemon")
    active_procs = detect_active_build_or_daemon_processes(ws_resolved)

    blocked_reasons: list[str] = []
    if is_symlink:
        blocked_reasons.append(f"target directory `{target_dir}` is a symlink; refusing automatic preview")
    if not inside_workspace:
        blocked_reasons.append(
            f"target directory `{tgt_resolved}` is outside workspace `{ws_resolved}`; verify shared cache ownership manually"
        )
    if active_procs:
        blocked_reasons.append("active cargo or ea-daemon process detected")

    return {
        "workspace_root": str(ws_resolved),
        "target_directory": str(tgt_resolved),
        "scope": "dev/debug artifacts only (preserves release, git-tracked files, data dirs, and node_modules)",
        "inside_workspace": inside_workspace,
        "target_is_symlink": is_symlink,
        "debug_dir": str(debug_dir),
        "debug_dir_exists": debug_dir.exists(),
        "desktop_smoke_daemon_present": debug_daemon.is_file(),
        "desktop_smoke_rebuild_cmd": "cargo build --locked -p ea-daemon" if debug_daemon.is_file() else None,
        "active_processes": active_procs,
        "safe_to_preview": len(blocked_reasons) == 0,
        "blocked_reasons": blocked_reasons,
        "authorized_dry_run_command": [
            "cargo",
            "clean",
            "--profile",
            "dev",
            "--locked",
            "--offline",
            "--dry-run",
        ],
    }


def fmt_bytes(val: int) -> str:
    if val >= GIB:
        return f"{val / GIB:.2f} GiB"
    mib = 1024 ** 2
    if val >= mib:
        return f"{val / mib:.1f} MiB"
    return f"{val} B"


def build_report(
    repo_root: Path,
    deep: bool = False,
    preview_clean: bool = False,
    target_override: Path | None = None,
) -> dict[str, Any]:
    if target_override is not None:
        ws_root = repo_root.resolve()
        target_dir = target_override.resolve()
    else:
        meta = load_cargo_metadata(repo_root)
        ws_root = Path(meta["workspace_root"]).resolve()
        target_dir = Path(meta["target_directory"]).resolve()

    snapshot_path = target_dir / ".ea-cache-report.json"
    disk_path = target_dir if target_dir.exists() else ws_root
    usage = shutil.disk_usage(disk_path)
    now_iso = dt.datetime.now(dt.timezone.utc).isoformat()

    scan_data: dict[str, Any] | None = None
    mode = "fast"
    if deep:
        mode = "deep"
        scan_data = inode_dedup_scan(target_dir)
        snapshot = {
            "recorded_at_utc": now_iso,
            "workspace_root": str(ws_root),
            "target_directory": str(target_dir),
            "host_platform": host_platform(),
            "scan": scan_data,
        }
        try:
            target_dir.mkdir(parents=True, exist_ok=True)
            tmp = target_dir / f".ea-cache-report.{os.getpid()}.tmp"
            tmp.write_text(json.dumps(snapshot, indent=2), encoding="utf-8")
            os.replace(tmp, snapshot_path)
        except OSError:
            pass
    elif snapshot_path.is_file():
        try:
            cached = json.loads(snapshot_path.read_text(encoding="utf-8"))
            scan_data = cached.get("scan")
            snapshot_ts = cached.get("recorded_at_utc")
        except (OSError, json.JSONDecodeError):
            scan_data = None
            snapshot_ts = None
    else:
        snapshot_ts = None

    debug_bytes = 0
    deps_entries = 0
    if scan_data and scan_data.get("exists"):
        cats = scan_data.get("categories", {})
        debug_bytes = sum(
            int(cats.get(k, 0))
            for k in ("debug/deps", "debug/incremental", "debug/build", "debug/other")
        )
        deps_entries = int(scan_data.get("deps_entries", 0))

    budget_level, alerts = evaluate_budget(debug_bytes, deps_entries, usage.free)

    report: dict[str, Any] = {
        "checked_at_utc": now_iso,
        "mode": mode,
        "workspace_root": str(ws_root),
        "target_directory": str(target_dir),
        "host_platform": host_platform(),
        "disk": {
            "total_bytes": usage.total,
            "used_bytes": usage.used,
            "free_bytes": usage.free,
        },
        "snapshot_available": scan_data is not None,
        "snapshot_recorded_at_utc": now_iso if deep else snapshot_ts,
        "scan": scan_data,
        "budget": {
            "status": budget_level,
            "warn_debug_bytes": WARN_DEBUG_BYTES,
            "critical_debug_bytes": CRITICAL_DEBUG_BYTES,
            "warn_deps_entries": WARN_DEPS_ENTRIES,
            "critical_free_bytes": CRITICAL_FREE_BYTES,
            "alerts": alerts,
        },
    }
    if preview_clean:
        report["clean_preview"] = validate_clean_preview(ws_root, target_dir)
    return report


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Read-only EnterpriseAgent Cargo cache reporter")
    parser.add_argument("--deep", action="store_true", help="Scan target_directory with inode dedup")
    parser.add_argument(
        "--preview-clean",
        action="store_true",
        help="Validate clean boundaries and show dry-run clean preview without deleting",
    )
    parser.add_argument("--json", action="store_true", help="Emit JSON output")
    parser.add_argument("--target-dir", type=Path, default=None, help=argparse.SUPPRESS)
    args = parser.parse_args(argv)

    repo_root = Path.cwd()
    report = build_report(
        repo_root=repo_root,
        deep=args.deep,
        preview_clean=args.preview_clean,
        target_override=args.target_dir,
    )

    if args.json:
        print(json.dumps(report, indent=2))
        return 0

    print(f"Cargo Cache Report ({report['mode']})")
    print(f"  Workspace : {report['workspace_root']}")
    print(f"  Target Dir: {report['target_directory']}")
    print(f"  Platform  : {report['host_platform']}")
    print(
        f"  Disk Free : {fmt_bytes(report['disk']['free_bytes'])} / {fmt_bytes(report['disk']['total_bytes'])}"
    )
    if report["scan"]:
        sc = report["scan"]
        print(
            f"  Target Used: {fmt_bytes(sc['total_bytes'])} (files={sc['total_files']}, deps_entries={sc['deps_entries']}, scan={sc['scan_duration_sec']}s @ {report['snapshot_recorded_at_utc']})"
        )
        for k, v in sc["categories"].items():
            print(f"    - {k:18s}: {fmt_bytes(int(v))}")
    else:
        print("  Target Snapshot: none recorded yet (run `python3 scripts/rust-cache-report.py --deep`)")
    print(f"  Budget Status: {report['budget']['status']}")
    for alert in report["budget"]["alerts"]:
        print(f"    ! {alert}")
    if "clean_preview" in report:
        cp = report["clean_preview"]
        print("  Clean Preview (read-only):")
        print(f"    - Scope      : {cp['scope']}")
        print(f"    - Safe       : {cp['safe_to_preview']}")
        print(f"    - Smoke Bin  : {'present (rebuild needed after dev clean: cargo build --locked -p ea-daemon)' if cp['desktop_smoke_daemon_present'] else 'absent'}")
        for reason in cp["blocked_reasons"]:
            print(f"    - Blocked    : {reason}")
        print(f"    - Dry-run Cmd: {' '.join(cp['authorized_dry_run_command'])}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
