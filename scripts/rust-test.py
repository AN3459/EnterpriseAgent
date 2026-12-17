#!/usr/bin/env python3
"""Layered Rust test runner with out-of-process watchdog, small-dir isolation option,
structured timing telemetry, and strict zero-match / non-retry safety guarantees.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import threading
import time
import uuid
from pathlib import Path
from typing import Any

TEST_RESULT_RE = re.compile(
    r"test result:\s+(ok|FAILED)\.\s+(\d+)\s+passed;\s+(\d+)\s+failed;\s+(\d+)\s+ignored;\s+(\d+)\s+measured;\s+(\d+)\s+filtered out"
)


def parse_counts_from_lines(lines: list[str]) -> dict[str, int]:
    passed = failed = ignored = measured = filtered_out = suites = 0
    for line in lines:
        m = TEST_RESULT_RE.search(line)
        if m:
            suites += 1
            passed += int(m.group(2))
            failed += int(m.group(3))
            ignored += int(m.group(4))
            measured += int(m.group(5))
            filtered_out += int(m.group(6))
    return {
        "suites": suites,
        "passed": passed,
        "failed": failed,
        "ignored": ignored,
        "measured": measured,
        "filtered_out": filtered_out,
    }


def git_info(repo_root: Path) -> tuple[str, bool]:
    head = "unknown"
    dirty = False
    p1 = subprocess.run(
        ["git", "rev-parse", "--short", "HEAD"],
        cwd=str(repo_root),
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
        check=False,
    )
    if p1.returncode == 0 and p1.stdout.strip():
        head = p1.stdout.strip()
    p2 = subprocess.run(
        ["git", "status", "--porcelain"],
        cwd=str(repo_root),
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
        check=False,
    )
    if p2.returncode == 0 and p2.stdout.strip():
        dirty = True
    return head, dirty


def changed_files(repo_root: Path) -> list[str]:
    files: set[str] = set()
    for cmd in (
        ["git", "diff", "--name-only", "HEAD"],
        ["git", "diff", "--cached", "--name-only"],
        ["git", "ls-files", "--others", "--exclude-standard"],
    ):
        p = subprocess.run(
            cmd,
            cwd=str(repo_root),
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            check=False,
        )
        if p.returncode == 0:
            for line in p.stdout.splitlines():
                val = line.strip()
                if val:
                    files.add(val)
    return sorted(files)


def cargo_metadata(repo_root: Path) -> dict[str, Any]:
    p = subprocess.run(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
        cwd=str(repo_root),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        check=False,
    )
    if p.returncode != 0:
        raise RuntimeError(f"cargo metadata failed: {p.stderr.strip()}")
    return json.loads(p.stdout)


def select_related_targets(repo_root: Path, meta: dict[str, Any]) -> dict[str, Any]:
    """Select affected workspace packages and gateway integration tests from git changes."""
    changes = changed_files(repo_root)
    packages = {pkg["name"]: pkg for pkg in meta.get("packages", [])}

    # Build reverse dependency map across workspace crates
    rdeps: dict[str, set[str]] = {name: set() for name in packages}
    for name, pkg in packages.items():
        for dep in pkg.get("dependencies", []):
            dep_name = dep.get("name")
            if dep_name in rdeps:
                rdeps[dep_name].add(name)

    def transitive_rdeps(seed: str) -> set[str]:
        out: set[str] = set()
        stack = [seed]
        while stack:
            cur = stack.pop()
            if cur in out:
                continue
            out.add(cur)
            for nxt in rdeps.get(cur, ()):
                stack.append(nxt)
        return out

    escalate_reasons: list[str] = []
    affected_pkgs: set[str] = set()
    gateway_tests: set[str] = set()
    include_gateway_lib = False
    desktop_only = bool(changes) and all(f.startswith("apps/desktop/") or f.startswith("docs/") for f in changes)

    for rel in changes:
        norm = rel.replace("\\", "/")
        if norm in ("Cargo.toml", "Cargo.lock") or norm.startswith(".cargo/") or norm.startswith("vendor/"):
            escalate_reasons.append(f"shared workspace/vendor file modified: {norm}")
            continue
        if norm.startswith("docs/"):
            continue
        if norm.startswith("scripts/"):
            continue

        if norm.startswith(("crates/ea-llm/src/", "crates/ea-core/src/context", "crates/ea-core/src/session",
                            "crates/ea-extensions/src/memory", "crates/ea-gateway/src/execution_store",
                            "crates/ea-gateway/src/continuous_chat", "crates/ea-gateway/src/recovery")):
            affected_pkgs.update(["ea-llm", "ea-core", "ea-gateway"])
            gateway_tests.update(["context_planning", "long_task_continuation", "inference_accounting", "continuous_chat",
                                  "durable_run_recovery", "soul_memory", "group_boro_and_brain_docs"])
        if (norm.startswith(("apps/mac-bridge/", "workers/browser/", "deploy/mac-bridge", "deploy/browser-worker", "deploy/desktop-pilot",
                             "crates/ea-computer/", "crates/ea-gateway/src/desktop",
                             "crates/ea-gateway/tests/desktop", "crates/ea-policy/src/computer",
                             "crates/ea-core/src/tools/computer"))
                or norm.endswith(("/desktop-controls.tsx", "/desktop-controls.test.tsx"))
                or norm in {"crates/ea-gateway/src/execution_store.rs", "crates/ea-gateway/src/run_approvals.rs",
                            "crates/ea-gateway/src/recovery.rs", "crates/ea-gateway/src/continuous_chat.rs",
                            "crates/ea-core/src/tools/mod.rs", "crates/ea-core/src/session.rs",
                            "crates/ea-core/src/context.rs", "crates/ea-protocol/src/lib.rs"}):
            affected_pkgs.update(["ea-computer", "ea-core", "ea-policy", "ea-gateway"])
            include_gateway_lib = True
            gateway_tests.update(["desktop_policy", "desktop_scheduler", "desktop_recovery",
                                  "tool_profile_enforcement", "continuous_chat", "durable_run_recovery",
                                  "bot_conversations_shared_artifacts", "stage_f_workflow_pilot_e2e"])
            if norm.startswith(("apps/", "workers/", "deploy/", "crates/ea-gateway/tests/desktop_support/")):
                continue

        matched_pkg = None
        for name, pkg in packages.items():
            pkg_dir = os.path.relpath(Path(pkg["manifest_path"]).parent, repo_root).replace("\\", "/")
            if norm == pkg_dir or norm.startswith(pkg_dir + "/"):
                matched_pkg = name
                break

        if not matched_pkg:
            if not norm.startswith("apps/desktop/"):
                escalate_reasons.append(f"unmapped path: {norm}")
            continue

        if matched_pkg == "ea-gateway":
            affected_pkgs.add("ea-gateway")
            if norm.startswith("crates/ea-gateway/tests/"):
                stem = Path(norm).stem
                gateway_tests.add(stem)
            else:
                include_gateway_lib = True
                if "continuous_chat" in norm or "team_bot_queue" in norm:
                    gateway_tests.update(
                        [
                            "continuous_chat",
                            "team_bot_shared_workspace_and_queue",
                            "team_bot_busy_delivery_e2e",
                        ]
                    )
                elif "bot_conversations" in norm:
                    gateway_tests.add("bot_conversations_shared_artifacts")
                elif "workspace_provisioner" in norm or "project_workspace" in norm or "git" in norm:
                    gateway_tests.update(["managed_git_workspace", "workspace_visibility_matrix"])
                elif "tool_profiles" in norm:
                    gateway_tests.add("tool_profile_enforcement")
                elif "workflow_host" in norm or "knowledge" in norm or "admin_routes" in norm or "dispatch" in norm:
                    gateway_tests.update(["stage_f_workflow_pilot_e2e", "workflow_gateway_host"])
                elif norm.endswith(".sql") or "lib.rs" in norm:
                    gateway_tests.update(
                        [
                            "continuous_chat",
                            "stage_a_enterprise_foundation",
                            "stage_f_workflow_pilot_e2e",
                        ]
                    )
                else:
                    gateway_tests.add("stage_f_workflow_pilot_e2e")
        elif matched_pkg == "ea-protocol":
            affected_pkgs.update(["ea-protocol", "ea-core", "ea-gateway", "ea-daemon"])
            include_gateway_lib = True
            gateway_tests.update(
                [
                    "continuous_chat",
                    "managed_git_workspace",
                    "bot_conversations_shared_artifacts",
                    "stage_f_workflow_pilot_e2e",
                ]
            )
        elif matched_pkg in ("ea-sandbox", "ea-workspace"):
            affected_pkgs.update([matched_pkg, "ea-core"])
            gateway_tests.update(["managed_git_workspace", "workspace_visibility_matrix"])
            affected_pkgs.add("ea-gateway")
        else:
            affected_pkgs.update(p for p in transitive_rdeps(matched_pkg) if p.startswith("ea-"))
            if "ea-gateway" in affected_pkgs:
                include_gateway_lib = True

    if escalate_reasons:
        ea_crates = sorted(n for n in packages if n.startswith("ea-"))
        return {
            "changed_files": changes,
            "escalated": True,
            "reason": "; ".join(escalate_reasons),
            "packages": ea_crates,
            "gateway_lib": True,
            "gateway_tests": [],
            "run_all_targets_in_packages": True,
        }

    if not affected_pkgs:
        # Clean tree or docs/desktop/scripts-only changes -> fast smoke set of core ea crates
        return {
            "changed_files": changes,
            "escalated": False,
            "reason": "no Rust crate changes detected (running core smoke selection)"
            if not desktop_only
            else "frontend/docs changes only (running fast ea-core + stage_f contract smoke)",
            "packages": ["ea-core", "ea-gateway"],
            "gateway_lib": False,
            "gateway_tests": ["stage_f_workflow_pilot_e2e"],
            "run_all_targets_in_packages": False,
        }

    return {
        "changed_files": changes,
        "escalated": False,
        "reason": "mapped changed files via dependency & layer rules",
        "packages": sorted(affected_pkgs),
        "gateway_lib": include_gateway_lib,
        "gateway_tests": sorted(gateway_tests),
        "run_all_targets_in_packages": False,
    }


def list_child_processes(root_pid: int) -> list[str]:
    if sys.platform.startswith("win"):
        return []
    p = subprocess.run(
        ["ps", "-eo", "pid,ppid,pcpu,etime,comm"],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
        check=False,
    )
    if p.returncode != 0:
        return []
    rows = []
    by_ppid: dict[int, list[tuple[int, str]]] = {}
    for line in p.stdout.splitlines()[1:]:
        parts = line.strip().split(None, 4)
        if len(parts) < 5:
            continue
        try:
            pid = int(parts[0])
            ppid = int(parts[1])
        except ValueError:
            continue
        by_ppid.setdefault(ppid, []).append((pid, line.strip()))
    stack = [root_pid]
    seen = set()
    while stack:
        cur = stack.pop()
        if cur in seen:
            continue
        seen.add(cur)
        for cpid, raw in by_ppid.get(cur, []):
            rows.append(raw)
            stack.append(cpid)
    return rows


def capture_sample_snippet(pid: int) -> str | None:
    if sys.platform != "darwin":
        return None
    p = subprocess.run(
        ["sample", str(pid), "1"],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        timeout=8,
        check=False,
    )
    interesting = [
        ln
        for ln in p.stdout.splitlines()
        if any(k in ln for k in ("Call graph:", "ea_", "tokio", "Mutex", "ulock", "getdirentries", "CFBundle"))
    ]
    return "\n".join(interesting[:12]) if interesting else None


def terminate_process_tree(proc: subprocess.Popen[str]) -> None:
    if proc.poll() is not None:
        return
    if not sys.platform.startswith("win"):
        try:
            os.killpg(proc.pid, signal.SIGTERM)
            proc.wait(timeout=3)
            return
        except (ProcessLookupError, subprocess.TimeoutExpired, OSError):
            pass
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except OSError:
            pass
    else:
        proc.kill()
    try:
        proc.wait(timeout=3)
    except subprocess.TimeoutExpired:
        pass


def run_with_watchdog(
    cmd: list[str],
    cwd: Path,
    env: dict[str, str],
    label: str,
    timeout_sec: int,
    idle_warn_sec: int = 30,
    idle_sample_sec: int = 60,
) -> dict[str, Any]:
    t0 = time.monotonic()
    last_output = [t0]
    sampled = [False]
    warned = [False]
    timed_out = [False]
    lines: list[str] = []
    lock = threading.Lock()
    stop_event = threading.Event()

    popen_kwargs: dict[str, Any] = {
        "cwd": str(cwd),
        "env": env,
        "stdout": subprocess.PIPE,
        "stderr": subprocess.STDOUT,
        "text": True,
        "bufsize": 1,
    }
    if not sys.platform.startswith("win"):
        popen_kwargs["start_new_session"] = True

    proc = subprocess.Popen(cmd, **popen_kwargs)

    def watchdog() -> None:
        while not stop_event.is_set():
            time.sleep(0.5)
            now = time.monotonic()
            elapsed = now - t0
            idle = now - last_output[0]
            if timeout_sec > 0 and elapsed >= timeout_sec:
                timed_out[0] = True
                print(
                    f"\n[watchdog] TIMEOUT ({elapsed:.1f}s >= {timeout_sec}s) in `{label}`; terminating process tree pid={proc.pid}",
                    file=sys.stderr,
                    flush=True,
                )
                for row in list_child_processes(proc.pid)[:8]:
                    print(f"[watchdog] child: {row}", file=sys.stderr, flush=True)
                terminate_process_tree(proc)
                return
            if idle >= idle_warn_sec and not warned[0]:
                warned[0] = True
                print(
                    f"\n[watchdog] {label}: {idle:.0f}s without output (total {elapsed:.0f}s); active processes:",
                    file=sys.stderr,
                    flush=True,
                )
                for row in list_child_processes(proc.pid)[:8]:
                    print(f"[watchdog]   {row}", file=sys.stderr, flush=True)
            if idle >= idle_sample_sec and not sampled[0]:
                sampled[0] = True
                kids = list_child_processes(proc.pid)
                if kids:
                    try:
                        target_pid = int(kids[-1].split()[0])
                        snip = capture_sample_snippet(target_pid)
                        if snip:
                            print(f"[watchdog] stack sample for pid={target_pid}:\n{snip}", file=sys.stderr, flush=True)
                    except Exception:
                        pass

    wd = threading.Thread(target=watchdog, daemon=True)
    wd.start()

    try:
        assert proc.stdout is not None
        for line in proc.stdout:
            sys.stdout.write(line)
            sys.stdout.flush()
            with lock:
                lines.append(line.rstrip("\r\n"))
                last_output[0] = time.monotonic()
                warned[0] = False
        rc = proc.wait()
    except KeyboardInterrupt:
        terminate_process_tree(proc)
        stop_event.set()
        wd.join(timeout=2)
        return {
            "label": label,
            "cmd": cmd,
            "cwd": str(cwd),
            "exit_code": 130,
            "timed_out": False,
            "interrupted": True,
            "duration_sec": round(time.monotonic() - t0, 3),
            "counts": parse_counts_from_lines(lines),
            "lines": lines,
        }
    finally:
        stop_event.set()
        wd.join(timeout=2)

    return {
        "label": label,
        "cmd": cmd,
        "cwd": str(cwd),
        "exit_code": 124 if timed_out[0] else rc,
        "timed_out": timed_out[0],
        "interrupted": False,
        "duration_sec": round(time.monotonic() - t0, 3),
        "counts": parse_counts_from_lines(lines),
        "lines": lines,
    }


def clone_or_copy_binary(src: Path, dst: Path) -> None:
    if sys.platform == "darwin":
        p = subprocess.run(
            ["cp", "-c", str(src), str(dst)],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        )
        if p.returncode == 0:
            os.chmod(dst, src.stat().st_mode)
            return
    shutil.copy2(src, dst)


def build_isolated_artifacts(
    cargo_args: list[str],
    repo_root: Path,
    env: dict[str, str],
    timeout_sec: int,
) -> tuple[int, list[dict[str, Any]], float, bool]:
    cmd = ["cargo", "test", "--no-run", "--message-format=json", *cargo_args]
    t0 = time.monotonic()
    res = run_with_watchdog(
        cmd=cmd,
        cwd=repo_root,
        env=env,
        label="cargo build (--no-run)",
        timeout_sec=timeout_sec,
    )
    artifacts: list[dict[str, Any]] = []
    if res["exit_code"] == 0 and not res["timed_out"] and not res["interrupted"]:
        for raw in res["lines"]:
            if not raw.startswith("{"):
                continue
            try:
                msg = json.loads(raw)
            except json.JSONDecodeError:
                continue
            if (
                msg.get("reason") == "compiler-artifact"
                and msg.get("executable")
                and msg.get("profile", {}).get("test") is True
            ):
                manifest = msg.get("manifest_path", "")
                artifacts.append(
                    {
                        "package_id": msg.get("package_id", ""),
                        "target_name": msg.get("target", {}).get("name", ""),
                        "kind": msg.get("target", {}).get("kind", []),
                        "executable": msg["executable"],
                        "pkg_dir": str(Path(manifest).parent) if manifest else str(repo_root),
                    }
                )
    return res["exit_code"], artifacts, round(time.monotonic() - t0, 3), res["timed_out"]


def resolve_target_dir(repo_root: Path) -> Path:
    try:
        meta = cargo_metadata(repo_root)
        return Path(meta["target_directory"]).resolve()
    except Exception:
        return (repo_root / "target").resolve()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Layered EnterpriseAgent Rust test runner")
    parser.add_argument("--scope", choices=["case", "related", "workspace"], default="related")
    parser.add_argument("-p", "--package", action="append", default=[])
    parser.add_argument("--test", action="append", default=[])
    parser.add_argument("--lib", action="store_true")
    parser.add_argument("--filter", default=None)
    parser.add_argument("--exact", action="store_true")
    parser.add_argument("-j", "--jobs", type=int, default=4)
    parser.add_argument("--test-threads", type=int, default=None)
    parser.add_argument("--timeout", type=int, default=None)
    parser.add_argument("--idle-warn", type=int, default=30)
    parser.add_argument("--idle-sample", type=int, default=60)
    parser.add_argument("--no-fail-fast", action="store_true")
    parser.add_argument("--runner", choices=["standard", "isolated"], default="standard")
    parser.add_argument("--timings", action="store_true")
    parser.add_argument("--doctests", action="store_true", help="Include `--doc` when running isolated or case/related scopes")
    parser.add_argument("--json-out", type=Path, default=None)
    parser.add_argument("--extra-cargo-cmd-json", default=None, help=argparse.SUPPRESS)
    args = parser.parse_args(argv)

    repo_root = Path.cwd().resolve()
    target_dir = resolve_target_dir(repo_root)
    timeout_sec = (
        args.timeout
        if args.timeout is not None
        else (900 if args.scope == "workspace" else (300 if args.scope == "case" else 420))
    )

    env = os.environ.copy()
    existing_no_proxy = [x.strip() for x in env.get("NO_PROXY", "").split(",") if x.strip()]
    for host in ("localhost", "127.0.0.1", "::1"):
        if host not in existing_no_proxy:
            existing_no_proxy.append(host)
    env["NO_PROXY"] = ",".join(existing_no_proxy)
    env["no_proxy"] = env["NO_PROXY"]

    overall_start = time.monotonic()
    selection_info: dict[str, Any] = {"scope": args.scope}
    cargo_target_args: list[str] = ["--locked", "--jobs", str(args.jobs)]
    if args.no_fail_fast:
        cargo_target_args.append("--no-fail-fast")
    if args.timings:
        cargo_target_args.append("--timings")

    if args.extra_cargo_cmd_json:
        # Test fixture hook: execute exact explicit command through watchdog
        explicit_cmd = json.loads(args.extra_cargo_cmd_json)
        run_res = run_with_watchdog(
            cmd=explicit_cmd,
            cwd=repo_root,
            env=env,
            label="custom_fixture",
            timeout_sec=timeout_sec,
            idle_warn_sec=args.idle_warn,
            idle_sample_sec=args.idle_sample,
        )
        compile_sec: float | None = None
        run_sec: float | None = run_res["duration_sec"]
        total_sec = run_res["duration_sec"]
        counts = run_res["counts"]
        exit_code = run_res["exit_code"]
        timed_out = run_res["timed_out"]
        interrupted = run_res["interrupted"]
        selected_targets = explicit_cmd
        doctest_counts = {"suites": 0, "passed": 0, "failed": 0, "ignored": 0}
    else:
        meta = cargo_metadata(repo_root)
        batches: list[list[str]] = []
        if args.scope == "workspace":
            batches.append([*cargo_target_args, "--workspace"])
        elif args.scope == "case":
            batch = list(cargo_target_args)
            if args.package:
                for p in args.package:
                    batch.extend(["-p", p])
            else:
                batch.extend(["-p", "ea-gateway"])
            for tname in args.test:
                batch.extend(["--test", tname])
            if args.lib:
                batch.append("--lib")
            batches.append(batch)
        else:
            sel = select_related_targets(repo_root, meta)
            selection_info["related"] = sel
            other_pkgs = [p for p in sel["packages"] if p != "ea-gateway"]
            if sel["run_all_targets_in_packages"]:
                batch = list(cargo_target_args)
                for p in sel["packages"]:
                    batch.extend(["-p", p])
                batches.append(batch)
            else:
                if other_pkgs:
                    batch = list(cargo_target_args)
                    for p in other_pkgs:
                        batch.extend(["-p", p])
                    batches.append(batch)
                if "ea-gateway" in sel["packages"]:
                    gw_batch = [*cargo_target_args, "-p", "ea-gateway"]
                    if sel["gateway_lib"]:
                        gw_batch.append("--lib")
                    for tname in sel["gateway_tests"]:
                        gw_batch.extend(["--test", tname])
                    if not sel["gateway_lib"] and not sel["gateway_tests"]:
                        gw_batch.append("--lib")
                    batches.append(gw_batch)
        selected_targets = batches

        harness_args: list[str] = []
        if args.filter:
            harness_args.append(args.filter)
        if args.exact:
            harness_args.append("--exact")
        if args.test_threads is not None:
            harness_args.extend(["--test-threads", str(args.test_threads)])

        compile_sec = None
        run_sec = None
        timed_out = False
        interrupted = False
        counts = {"suites": 0, "passed": 0, "failed": 0, "ignored": 0, "measured": 0, "filtered_out": 0}
        doctest_counts = {"suites": 0, "passed": 0, "failed": 0, "ignored": 0}
        exit_code = 0

        if args.runner == "isolated":
            total_compile = 0.0
            total_run = 0.0
            for b_idx, batch in enumerate(batches):
                iso_build_args = [a for a in batch if a not in ("--no-fail-fast", "--timings")]
                rc, artifacts, b_comp, b_to = build_isolated_artifacts(
                    cargo_args=iso_build_args,
                    repo_root=repo_root,
                    env=env,
                    timeout_sec=max(10, int(timeout_sec - (time.monotonic() - overall_start))),
                )
                total_compile += b_comp
                if b_to:
                    timed_out = True
                    exit_code = 124
                    break
                if rc != 0:
                    exit_code = rc
                    if not args.no_fail_fast:
                        break
                    continue

                iso_root = target_dir / f".ea-isolated-run-{os.getpid()}-{b_idx}-{uuid.uuid4().hex[:8]}"
                iso_root.mkdir(parents=True, exist_ok=True)
                run_t0 = time.monotonic()
                try:
                    for art in artifacts:
                        src = Path(art["executable"])
                        if not src.is_file():
                            continue
                        dst_dir = iso_root / art["target_name"]
                        dst_dir.mkdir(parents=True, exist_ok=True)
                        dst = dst_dir / src.name
                        clone_or_copy_binary(src, dst)
                        step_timeout = max(5, int(timeout_sec - (time.monotonic() - overall_start)))
                        r = run_with_watchdog(
                            cmd=[str(dst), *harness_args],
                            cwd=Path(art["pkg_dir"]),
                            env=env,
                            label=f"isolated:{art['target_name']}",
                            timeout_sec=step_timeout,
                            idle_warn_sec=args.idle_warn,
                            idle_sample_sec=args.idle_sample,
                        )
                        for k in counts:
                            counts[k] += r["counts"][k]
                        if r["timed_out"]:
                            timed_out = True
                            exit_code = r["exit_code"]
                            break
                        if r["interrupted"]:
                            interrupted = True
                            exit_code = r["exit_code"]
                            break
                        if r["exit_code"] != 0:
                            exit_code = r["exit_code"]
                            if not args.no_fail_fast:
                                break
                finally:
                    shutil.rmtree(iso_root, ignore_errors=True)
                total_run += time.monotonic() - run_t0
                if timed_out or interrupted or (exit_code != 0 and not args.no_fail_fast):
                    break

                if args.doctests and not timed_out and not interrupted:
                    doc_args = ["cargo", "test", "--doc", *iso_build_args]
                    doc_r = run_with_watchdog(
                        cmd=doc_args,
                        cwd=repo_root,
                        env=env,
                        label="cargo test --doc",
                        timeout_sec=max(5, int(timeout_sec - (time.monotonic() - overall_start))),
                        idle_warn_sec=args.idle_warn,
                        idle_sample_sec=args.idle_sample,
                    )
                    for k in doctest_counts:
                        doctest_counts[k] += doc_r["counts"][k]
                    if doc_r["exit_code"] != 0:
                        exit_code = doc_r["exit_code"]
                        if not args.no_fail_fast:
                            break
            compile_sec = round(total_compile, 3)
            run_sec = round(total_run, 3)
        else:
            for idx, batch in enumerate(batches):
                cmd = ["cargo", "test", *batch]
                if harness_args:
                    cmd.append("--")
                    cmd.extend(harness_args)
                r = run_with_watchdog(
                    cmd=cmd,
                    cwd=repo_root,
                    env=env,
                    label=f"cargo test ({args.scope}:{idx + 1}/{len(batches)})",
                    timeout_sec=max(5, int(timeout_sec - (time.monotonic() - overall_start))),
                    idle_warn_sec=args.idle_warn,
                    idle_sample_sec=args.idle_sample,
                )
                for k in counts:
                    counts[k] += r["counts"][k]
                if r["timed_out"]:
                    timed_out = True
                    exit_code = r["exit_code"]
                    break
                if r["interrupted"]:
                    interrupted = True
                    exit_code = r["exit_code"]
                    break
                if r["exit_code"] != 0:
                    exit_code = r["exit_code"]
                    if not args.no_fail_fast:
                        break
        total_sec = round(time.monotonic() - overall_start, 3)

    expect_non_empty = args.scope == "case" or bool(args.filter) or args.exact
    zero_match = expect_non_empty and exit_code == 0 and counts["passed"] == 0 and counts["failed"] == 0
    if zero_match:
        exit_code = 2
        status = "zero_match"
    elif interrupted:
        status = "incomplete"
    elif timed_out:
        status = "timeout"
    elif exit_code != 0:
        status = "failed"
    else:
        status = "passed"

    head, dirty = git_info(repo_root)
    rustc_ver = subprocess.run(
        ["rustc", "-V"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, check=False
    ).stdout.strip()
    report = {
        "recorded_at_utc": dt.datetime.now(dt.timezone.utc).isoformat(),
        "git_head": head,
        "git_dirty": dirty,
        "toolchain": rustc_ver,
        "platform": sys.platform,
        "runner": args.runner,
        "scope": args.scope,
        "jobs": args.jobs,
        "test_threads": args.test_threads,
        "target_directory": str(target_dir),
        "selected_targets": selected_targets,
        "selection": selection_info,
        "status": status,
        "exit_code": exit_code,
        "timing_sec": {
            "compile": compile_sec,
            "run": run_sec,
            "total_wall": total_sec,
        },
        "counts": counts,
        "doctest_counts": doctest_counts,
    }

    report_path = args.json_out
    if report_path is None:
        rdir = target_dir / ".ea-test-reports"
        rdir.mkdir(parents=True, exist_ok=True)
        report_path = rdir / f"latest-{args.scope}.json"
    try:
        report_path.parent.mkdir(parents=True, exist_ok=True)
        report_path.write_text(json.dumps(report, indent=2), encoding="utf-8")
    except OSError:
        pass

    print(
        f"\n[rust-test] status={status} exit={exit_code} scope={args.scope} runner={args.runner} "
        f"wall={total_sec:.2f}s suites={counts['suites']} passed={counts['passed']} "
        f"failed={counts['failed']} ignored={counts['ignored']}",
        flush=True,
    )
    return exit_code


if __name__ == "__main__":
    raise SystemExit(main())
