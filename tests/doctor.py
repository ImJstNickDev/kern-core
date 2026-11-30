import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile

binary = str(Path(sys.argv[1]).resolve())
with tempfile.TemporaryDirectory() as temp:
    root = Path(temp)
    env = dict(os.environ, HOME=temp, KERN_BIN_DIR=str(root / "bin"))
    env.update({f"XDG_{key}_HOME": str(root / key) for key in ("DATA", "CACHE", "STATE", "CONFIG")})

    def kern(*args, expected=0):
        run = subprocess.run([binary, "--json", *args], cwd=root, env=env, capture_output=True)
        assert run.returncode == expected, (args, run.returncode, run.stdout, run.stderr)
        return json.loads(run.stdout)["result"]

    assert kern("doctor")["database"] == "uninitialized"
    db = root / "DATA/kern/kern.db"
    assert not db.exists()
    kern("dev", "repo", "init", "source")
    kern("dev", "init", "tool", "--path", "source/tool")
    source = root / "source"

    def git(*args):
        subprocess.run(["git", "-c", "user.name=Tester", "-c", "user.email=test@example.invalid",
                        *args], cwd=source, check=True, stdout=subprocess.DEVNULL)

    git("init", "--quiet", "-b", "main")
    git("add", ".")
    git("commit", "-qm", "Package")
    git("tag", "tool/v0.1.0")
    kern("dev", "repo", "index", "source/tool", "--tag", "tool/v0.1.0")
    git("add", ".")
    git("commit", "-qm", "Catalog")
    kern("repo", "add", "lab", str(source), "--auth", "local", "--trust", "--yes")
    kern("install", "lab/tool", "--yes")
    for action, status in [(None, "ready"), ("disable", "disabled"), ("remove", "removed")]:
        if action:
            kern("repo", action, "lab", "--yes")
        binding = kern("doctor", "lab/tool")["items"][0]["source"]
        assert binding["status"] == status and binding["binding_matches"], binding
    kern("dev", "init", "sample")
    kern("dev", "install", "sample", "--yes")
    kern("expose", "dev/sample", "--yes")
    # Shell dependencies remain available while kern is deliberately absent.
    commands = root / "commands"
    commands.mkdir()
    (commands / "sh").symlink_to("/bin/sh")
    env["PATH"] = str(commands)
    report = kern("doctor", "dev/sample", expected=5)
    assert report["shims"][0]["intact"] and not report["dispatcher"]["available"]
    assert report["items"][0]["source"]["status"] == "dev"
    assert report["paths"]["data"]["path"] == str(db.parent)
    (commands / "kern").symlink_to(binary)
    assert kern("doctor")["healthy"]
    assert subprocess.check_output([root / "bin/sample"], env=env) == b"sample\n"
    relocated = root / "moved"
    commands.rename(relocated)
    env["PATH"] = str(relocated)
    assert kern("doctor")["dispatcher"]["path"] == str(relocated / "kern")
    assert subprocess.check_output([root / "bin/sample"], env=env) == b"sample\n"

    backup = root / "backup.db"
    with sqlite3.connect(db) as source, sqlite3.connect(backup) as dest:
        source.backup(dest)
    damaged = b"unreadable database" * 256
    db.write_bytes(damaged)
    report = kern("doctor", expected=5)
    assert not report["healthy"] and report["database"] == "unreadable" and report["recovery"]
    assert db.read_bytes() == damaged
    shutil.copyfile(backup, db)
    assert kern("doctor")["healthy"]
