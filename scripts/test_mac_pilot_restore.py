"""Offline macOS release smoke. Never install an agent or open the user's database."""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request


def check_inactive():
    probe = subprocess.run(
        ["/bin/launchctl", "print", f"gui/{os.getuid()}/com.enterprise.agent.daemon"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if probe.returncode == 0:
        raise RuntimeError("refusing to run with an installed active daemon")


@contextlib.contextmanager
def serving(binary, data, env):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    token = secrets.token_hex(32)
    child = subprocess.Popen(
        [binary, "serve", "--allow-sleep", "--host", "127.0.0.1", "--port", str(port),
         "--data-dir", data], env=dict(env, EA_AUTH_TOKEN=token), cwd=env["HOME"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    try:
        client = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        deadline = time.monotonic()+30
        while child.poll() is None and time.monotonic() < deadline:
            try:
                request = urllib.request.Request(f"http://127.0.0.1:{port}/api/readiness",
                                                 headers={"Authorization":f"Bearer {token}"})
                with client.open(request, timeout=1) as response:
                    if response.status == 200:
                        break
            except OSError:
                pass
            time.sleep(.1)
        else:
            raise RuntimeError("private release daemon did not reach readiness")
        yield
    finally:
        if child.poll() is None:
            child.send_signal(signal.SIGTERM)
            try:
                child.wait(timeout=12)
            except subprocess.TimeoutExpired:
                os.killpg(child.pid, signal.SIGKILL)
                child.wait()
                raise


def smoke(bundle, root):
    check_inactive()
    base = root/"pilot"
    data = base/"data"
    data.mkdir(parents=True)
    (base/"bin").mkdir()
    binary = base/"bin/ea-daemon"
    shutil.copy2(bundle/"ea-daemon", binary)
    env = dict(PATH=os.environ["PATH"], HOME=str(root), EA_DAEMON_HOME=str(base),
               EA_LAUNCH_AGENTS_DIR=str(root/"LaunchAgents"), TMPDIR=str(root),
               NO_PROXY="localhost,127.0.0.1,::1")
    service = bundle/"mac-mini-daemon.sh"
    pilot = bundle/"desktop-pilot.py"

    def run(*command):
        return subprocess.check_output(command, env=env, cwd=root, text=True)

    def review(*args):
        results = json.loads(run(sys.executable, "-B", pilot, data, *args))
        if results["review_required"]:
            raise RuntimeError("pilot data requires manual reconciliation")
        return results

    with serving(binary, data, env):
        if not (data/"enterprise_agent.db").is_file():
            raise RuntimeError("no initialized database")
        print("private daemon ready")
    if not (data/"config.toml").exists():
        (data/"config.toml").write_text("[desktop]\nenabled=false\n[browser]\nenabled=false\n")
    initial = review("--rehearse", root/"clone")
    if not (root/"clone/REHEARSAL_ONLY").exists():
        raise RuntimeError("missing rehearsal marker")
    check_inactive()
    run(service, "backup", "--offline")
    archive, = (base/"backups").glob("*.tar.gz")
    database = data/"enterprise_agent.db"
    digest = hashlib.sha256(database.read_bytes()).digest()
    (data/"after-backup").touch()
    check_inactive()
    run(service, "restore", archive)
    if (data/"after-backup").exists() or hashlib.sha256(database.read_bytes()).digest() != digest:
        raise RuntimeError("backup roundtrip changed the database")
    with serving(binary, data, env):
        if review() != initial:
            raise RuntimeError("unexpected state after restore")
    print("clone, backup checksum, restore, database digest and second startup passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("extracted_bundle", type=Path)
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("macOS required")
    with tempfile.TemporaryDirectory(prefix="ea-release-check-") as folder:
        smoke(args.extracted_bundle.resolve(), Path(folder))
