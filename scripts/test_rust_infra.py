#!/usr/bin/env python3
"""Tests for `rust-cache-report.py` safety boundaries and `rust-test.py` watchdog/error handling."""

from __future__ import annotations

import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPTS_DIR = Path(__file__).resolve().parent


def load_module(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


cache_mod = load_module("rust_cache_report", SCRIPTS_DIR / "rust-cache-report.py")


class RustInfraTests(unittest.TestCase):
    def test_computer_related_selection(self) -> None:
        from unittest.mock import patch
        runner = load_module("rust_test", SCRIPTS_DIR / "rust-test.py")
        root = SCRIPTS_DIR.parent
        metadata = runner.cargo_metadata(root)
        for changed in ("crates/ea-computer/src/lib.rs", "crates/ea-gateway/src/desktop.sql",
                        "crates/ea-gateway/tests/desktop_support/mod.rs", "workers/browser/worker.mjs",
                        "apps/mac-bridge/Sources/ConsoleOwner.swift", "crates/ea-policy/src/computer.rs",
                        "apps/desktop/src/renderer/components/desktop-controls.tsx"):
            with self.subTest(changed=changed), patch.object(runner, "changed_files", return_value=[changed]):
                result = runner.select_related_targets(root, metadata)
                self.assertFalse(result["escalated"])
                self.assertTrue(result["gateway_lib"])
                self.assertTrue({"ea-core","ea-computer","ea-gateway"} <= set(result["packages"]))
                self.assertTrue({"desktop_policy","desktop_scheduler","desktop_recovery"} <= set(result["gateway_tests"]))
                self.assertNotIn("mod",result["gateway_tests"])

    def test_cache_report_deep_and_preview_are_strictly_read_only(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            ws = Path(tmp) / "ws"
            tgt = ws / "target"
            (tgt / "debug" / "deps").mkdir(parents=True)
            (tgt / "debug" / "incremental").mkdir(parents=True)
            (tgt / "release").mkdir(parents=True)
            sample_dep = tgt / "debug" / "deps" / "libfoo.rlib"
            sample_dep.write_bytes(b"a" * 4096)
            daemon_bin = tgt / "debug" / "ea-daemon"
            daemon_bin.write_bytes(b"bin")
            rel_bin = tgt / "release" / "ea-daemon"
            rel_bin.write_bytes(b"rel")

            report = cache_mod.build_report(
                repo_root=ws,
                deep=True,
                preview_clean=True,
                target_override=tgt,
            )
            self.assertEqual(report["mode"], "deep")
            self.assertTrue(report["scan"]["exists"])
            self.assertGreaterEqual(report["scan"]["total_bytes"], 4096)
            self.assertEqual(report["scan"]["deps_entries"], 1)
            cp = report["clean_preview"]
            self.assertTrue(cp["inside_workspace"])
            self.assertTrue(cp["desktop_smoke_daemon_present"])
            self.assertTrue(sample_dep.is_file())
            self.assertTrue(rel_bin.is_file())

            # Outside workspace target must be flagged unsafe to preview/clean
            outside = Path(tmp) / "outside_target"
            outside.mkdir()
            bad = cache_mod.validate_clean_preview(ws, outside)
            self.assertFalse(bad["inside_workspace"])
            self.assertFalse(bad["safe_to_preview"])

    def test_rust_test_watchdog_kills_hung_process_tree(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            json_out = Path(tmp) / "timeout.json"
            fake_cmd = json.dumps(
                [sys.executable, "-c", "import time; print('started', flush=True); time.sleep(30)"]
            )
            p = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPTS_DIR / "rust-test.py"),
                    "--scope",
                    "workspace",
                    "--timeout",
                    "2",
                    "--idle-warn",
                    "1",
                    "--idle-sample",
                    "1",
                    "--json-out",
                    str(json_out),
                    "--extra-cargo-cmd-json",
                    fake_cmd,
                ],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                timeout=15,
                check=False,
            )
            self.assertNotEqual(p.returncode, 0)
            rep = json.loads(json_out.read_text(encoding="utf-8"))
            self.assertEqual(rep["status"], "timeout")
            self.assertEqual(rep["exit_code"], 124)

    def test_rust_test_preserves_failure_and_catches_zero_match(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            fail_json = Path(tmp) / "fail.json"
            fail_cmd = json.dumps(
                [
                    sys.executable,
                    "-c",
                    "import sys; print('test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out'); sys.exit(101)",
                ]
            )
            p_fail = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPTS_DIR / "rust-test.py"),
                    "--scope",
                    "case",
                    "--filter",
                    "my_test",
                    "--json-out",
                    str(fail_json),
                    "--extra-cargo-cmd-json",
                    fail_cmd,
                ],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                timeout=10,
                check=False,
            )
            self.assertEqual(p_fail.returncode, 101)
            rep_fail = json.loads(fail_json.read_text(encoding="utf-8"))
            self.assertEqual(rep_fail["status"], "failed")
            self.assertEqual(rep_fail["counts"]["failed"], 1)

            zero_json = Path(tmp) / "zero.json"
            zero_cmd = json.dumps(
                [
                    sys.executable,
                    "-c",
                    "print('test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 5 filtered out')",
                ]
            )
            p_zero = subprocess.run(
                [
                    sys.executable,
                    str(SCRIPTS_DIR / "rust-test.py"),
                    "--scope",
                    "case",
                    "--filter",
                    "typo_filter",
                    "--json-out",
                    str(zero_json),
                    "--extra-cargo-cmd-json",
                    zero_cmd,
                ],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                timeout=10,
                check=False,
            )
            self.assertEqual(p_zero.returncode, 2)
            rep_zero = json.loads(zero_json.read_text(encoding="utf-8"))
            self.assertEqual(rep_zero["status"], "zero_match")


if __name__ == "__main__":
    unittest.main()
