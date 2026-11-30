"""Credential-free process tests using real Git objects and a controlled release stream."""

import hashlib
import json
import random
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
from contextlib import closing
from pathlib import Path

from tui_session import tui

BINARY = str(Path(sys.argv.pop(1)).resolve())
MARKER = "KERN_SYNTHETIC_PROVIDER_DIAGNOSTIC_MARKER"
ORIGIN = "git@github.com:fixture/tools.git"
REMOTE = "test/tool"
TAG = "tool/v0.1.0"


def wait_for(check, description):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(0.02)
    raise AssertionError(description)


class Providers(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.tools = self.root / "tools"
        self.tools.mkdir()
        self.git_exe = shutil.which("git")
        for tool in ("git", "sh"):
            (self.tools / tool).symlink_to(shutil.which(tool))
        self.env = {
            "PATH": str(self.tools),
            "HOME": temp.name,
            "KERN_BIN_DIR": str(self.root / "bin"),
            "LC_ALL": "C",
            "GIT_AUTHOR_NAME": "Fixture",
            "GIT_COMMITTER_NAME": "Fixture",
            "GIT_AUTHOR_EMAIL": "fixture@example.invalid",
            "GIT_COMMITTER_EMAIL": "fixture@example.invalid",
            "GIT_CONFIG_GLOBAL": "/dev/null",
            "GIT_CONFIG_NOSYSTEM": "1",
        }
        for area in ("CONFIG", "DATA", "STATE", "CACHE"):
            self.env["XDG_" + area + "_HOME"] = str(self.root / area.lower())
        self.repo = self.root / "source"
        self.repo.mkdir()
        self.git("init", "--template=", "-qb", "main")
        self.cli("dev", "repo", "init", self.repo)
        package = self.repo / "packages" / "tool"
        self.cli("dev", "init", "tool", "--path", package)
        # Ordinary incompressible bytes leave enough real pipe traffic to observe a partial file.
        (package / "README.md").write_text("Fixture documentation. \u202eDISPLAY-SAFE\u202c\x07\n")
        (package / "data.bin").write_bytes(random.Random(123).randbytes(192 * 1024))
        self.commit()
        self.git("tag", TAG)
        self.cli("dev", "repo", "index", package, "--tag", TAG)
        self.archive = self.root / "tool.tar.gz"
        pack = self.cli("dev", "pack", package, "--output", self.archive)
        self.digest = pack["sha256"]
        self.index = self.repo / "index" / "tool.toml"
        with self.index.open("a") as out:
            out.write(
                f'\n[[releases.artifacts]]\nplatform="any-linux"\nprovider="github-release"\n'
                f'asset="tool.tar.gz"\nsha256="{self.digest}"\nsize={pack["size"]}\n'
            )
        self.commit()
        self.provider(
            "ssh",
            """
import os, sys
from pathlib import Path
tools=Path(__file__).parent
if "-G" in sys.argv:
    sys.exit(0)
assert sys.argv[-2:] == ["git@github.com", "git-upload-pack 'fixture/tools.git'"], sys.argv
assert "StrictHostKeyChecking=yes" in sys.argv
if (tools.parent/"ssh-denied").exists():
    print("Permission denied: "+(tools.parent/"ssh-denied").read_text(), file=sys.stderr)
    sys.exit(1)
os.execv(str(tools/"git"), ["git", "upload-pack", str(tools.parent/"source")])
""",
        )
        self.provider(
            "gh",
            """
import os, sys, time
from pathlib import Path
root=Path(__file__).parent.parent
if sys.argv[1:] == ["api","--hostname","github.com","user","--jq",".login"]:
    print("fixture-user")
    sys.exit(0)
assert sys.argv[1:] == ["release","download","tool/v0.1.0","--repo","github.com/fixture/tools",
                        "--pattern","tool.tar.gz","--output","-"]
if (root/"denied").exists():
    print("authentication denied: "+(root/"denied").read_text(), file=sys.stderr)
    sys.exit(1)
data = (root/"tool.tar.gz").read_bytes()
limit = 48 * 1024
sys.stdout.buffer.write(data[:limit])
sys.stdout.buffer.flush()
if (root/"hold").exists():
    parent = os.getppid()
    while parent == os.getppid() and (root/"hold").exists():
        time.sleep(0.02)
    if parent != os.getppid():
        sys.exit(0)
sys.stdout.buffer.write(data[limit:])
""",
        )
        self.add_repo()
        self.cli("install", REMOTE, "--version", "0.1.0", "--distribution", "git", "--yes")
        self.initial = self.cli("info", REMOTE)["revision"]
        self.cache = self.root / "cache" / "kern" / "artifacts"
        self.cached_asset = self.cache / (self.digest + ".tar.gz")
        self.selection = (
            "track",
            REMOTE,
            "--version",
            "0.1.0",
            "--distribution",
            "artifact",
            "--yes",
        )

    def provider(self, name, body):
        file = self.tools / name
        file.write_text("#!" + sys.executable + "\n" + body)
        file.chmod(0o755)

    def cli(self, *args, error=None):
        out = subprocess.run(
            [BINARY, "--json", *args],
            env=self.env,
            cwd=self.root,
            capture_output=True,
            text=True,
            timeout=15,
            check=False,
        )
        self.assertTrue(out.stdout, (args, out.stderr))
        self.assertNotIn(MARKER, out.stdout + out.stderr)
        obj = json.loads(out.stdout)
        if error:
            self.assertNotEqual(out.returncode, 0)
            self.assertEqual(obj["error"]["code"], error, (args, obj))
            return obj["error"]
        self.assertEqual(out.returncode, 0, (args, obj))
        result = obj["result"]
        return result.get("result", result)

    def git(self, *args):
        return subprocess.check_output(
            [self.git_exe, "-C", self.repo, *args],
            env=self.env,
            text=True,
            stderr=subprocess.PIPE,
            timeout=10,
        ).strip()

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-qm", "fixture")

    def rpc(self, method, params=None):
        request = {"jsonrpc": "2.0", "id": 1, "method": method, "params": params or {}}
        out = subprocess.run(
            [BINARY, "api", "serve", "--stdio"],
            env=self.env,
            cwd=self.root,
            input=json.dumps(request) + "\n",
            text=True,
            capture_output=True,
            timeout=10,
            check=True,
        )
        self.assertNotIn(MARKER, out.stdout + out.stderr)
        response = json.loads(out.stdout)
        self.assertIn("result", response, (method, response))
        return response["result"]

    def track_operations(self):
        with closing(sqlite3.connect(self.root / "data" / "kern" / "kern.db")) as db:
            return [
                row[0]
                for row in db.execute(
                    "SELECT operations.id FROM operations JOIN plans ON operations.plan=plans.id WHERE action='packages.track' ORDER BY operations.rowid"
                )
            ]

    def add_repo(self):
        self.cli(
            "repo", "add", "test", ORIGIN, "--auth", "ssh", "--asset-auth", "gh", "--trust", "--yes"
        )

    def assert_previous(self):
        details = self.cli("info", REMOTE)
        self.assertEqual(details["revision"], self.initial)
        self.assertEqual(details["policy"]["distribution"], "git")
        self.assertTrue(self.cli("doctor", REMOTE)["healthy"])

    def test_missing_gh_keeps_ssh_git_installation_usable(self):
        (self.tools / "gh").unlink()
        self.assertIsNone(shutil.which("gh", path=self.env["PATH"]))
        self.cli("repo", "refresh", "test", "--yes")
        self.cli(*self.selection, error="AUTH_REQUIRED")
        self.assert_previous()
        self.assertEqual(subprocess.check_output([BINARY, "run", REMOTE], env=self.env), b"tool\n")
        self.assertFalse(self.cached_asset.exists())

    def test_provider_diagnostic_redaction_in_cli_rpc_and_history(self):
        (self.root / "denied").write_text(MARKER)
        raw = subprocess.run(
            [BINARY, *self.selection],
            env=self.env,
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
        self.assertNotEqual(raw.returncode, 0)
        self.assertIn("AUTH_FAILED", raw.stderr)
        self.assertNotIn(MARKER, raw.stderr + raw.stdout)
        self.cli(*self.selection, error="AUTH_FAILED")
        self.assert_previous()
        failed = self.track_operations()
        self.assertEqual(len(failed), 2)
        for op in failed:
            detail = self.rpc("transactions.status", {"operation_id": op})
            self.assertEqual(detail["status"], "failed")
            self.assertEqual(detail["error"]["code"], "AUTH_FAILED")
        history = self.rpc("packages.history", {"id": REMOTE})
        self.assertTrue(history["items"])
        (self.root / "ssh-denied").write_text(MARKER)
        self.cli("repo", "refresh", "test", "--yes", error="AUTH_FAILED")
        source = self.rpc("repositories.info", {"alias": "test"})
        self.assertTrue(source["stale"])
        self.assertIn("AUTH_FAILED", source["error"])
        with closing(sqlite3.connect(self.root / "data" / "kern" / "kern.db")) as db:
            self.assertNotIn(MARKER, "\n".join(db.iterdump()))

        with tui(BINARY, self.env, self.root) as terminal:
            terminal.key(b"6")
            terminal.wait(b"repositories.refresh")
            terminal.wait(b"AUTH_FAILED")
            self.assertNotIn(MARKER.encode(), terminal.seen)

    def test_readme_visible_text_survives_cli_and_rpc(self):
        for adapter, info in (
            ("cli", self.cli("info", REMOTE)),
            ("rpc", self.rpc("packages.info", {"id": REMOTE})),
        ):
            with self.subTest(adapter=adapter):
                self.assertIn("DISPLAY-SAFE", info["readme"])
                for control in ("\u202e", "\u202c", "\x07"):
                    self.assertNotIn(control, info["readme"])
        human = subprocess.check_output(
            [BINARY, "info", REMOTE], env=self.env, cwd=self.root, text=True
        )
        self.assertIn("DISPLAY-SAFE", human)
        for control in ("\u202e", "\u202c", "\x07"):
            self.assertNotIn(control, human)

    def test_installed_utility_runs_after_removal_of_entire_fetch_cache(self):
        shutil.rmtree(self.root / "cache" / "kern")
        result = subprocess.run(
            [BINARY, "run", REMOTE],
            env=self.env,
            cwd=self.root,
            capture_output=True,
            check=True,
            timeout=10,
        )
        self.assertEqual(result.stdout, b"tool\n")
        self.assert_previous()

    def test_interrupted_partial_asset_transfer_retries_cleanly(self):
        hold = self.root / "hold"
        hold.touch()
        worker = subprocess.Popen(
            [BINARY, "--json", *self.selection],
            env=self.env,
            cwd=self.root,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:

            def partial():
                self.assertIsNone(worker.poll())
                for f in self.cache.glob(".kern-download-*/*"):
                    if (
                        f.name != ".kern-cache-owner"
                        and f.is_file()
                        and 0 < f.stat().st_size < self.archive.stat().st_size
                    ):
                        return f
                return None

            staging_file = wait_for(partial, "no bytes observed in the manager's temporary archive")
            prefix = staging_file.read_bytes()
            self.assertEqual(prefix, self.archive.read_bytes()[: len(prefix)])
            worker.kill()
            self.assertEqual(worker.wait(timeout=5), -signal.SIGKILL)
        finally:
            hold.unlink()
            if worker.poll() is None:
                worker.kill()
                worker.wait(timeout=5)
        self.assert_previous()
        self.assertFalse(self.cached_asset.exists())
        interrupted = self.track_operations()
        self.assertEqual(len(interrupted), 1)
        detail = self.rpc("transactions.status", {"operation_id": interrupted[0]})
        self.assertEqual(detail["status"], "failed")
        self.assertEqual(detail["error"]["code"], "IO_ERROR")
        self.cli("gc", "--yes")
        self.assertFalse(staging_file.exists())
        self.cli(*self.selection)
        self.assertEqual(hashlib.sha256(self.cached_asset.read_bytes()).hexdigest(), self.digest)
        self.assertEqual(self.cli("info", REMOTE)["policy"]["distribution"], "artifact")
        self.assertTrue(self.cli("doctor", REMOTE)["healthy"])

    def test_reinstall_rejects_replaced_asset_after_uninstall_gc_and_reattach(self):
        self.cli(*self.selection)
        self.cli("uninstall", REMOTE, "--yes")
        self.cli("repo", "remove", "test", "--yes")
        self.cli("gc", "--yes")
        self.assertFalse(self.cached_asset.exists())
        self.add_repo()
        original = self.archive.read_bytes()
        self.archive.write_bytes(original[:-1] + bytes([original[-1] ^ 1]))
        self.cli("install", REMOTE, "--distribution", "artifact", "--yes", error="INTEGRITY_ERROR")
        self.assertFalse(self.cli("list")["items"])
        new_hash = hashlib.sha256(self.archive.read_bytes()).hexdigest()
        self.index.write_text(self.index.read_text().replace(self.digest, new_hash))
        self.commit()
        self.cli("repo", "refresh", "test", "--yes", error="IMMUTABLE_RELEASE_CHANGED")
        self.assertFalse(self.cli("list")["items"])
        with closing(sqlite3.connect(self.root / "data" / "kern" / "kern.db")) as db:
            row = db.execute(
                "SELECT release FROM release_ledger WHERE name='tool' AND version='0.1.0'"
            ).fetchone()
            self.assertEqual(json.loads(row[0])["artifacts"][0]["sha256"], self.digest)


if __name__ == "__main__":
    unittest.main()
