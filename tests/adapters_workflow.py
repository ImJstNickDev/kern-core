"""Exercise one synthetic, local release through the public stdio, PTY and CLI boundaries."""
import json
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import time

from tui_session import tui


def workflow(base, binary):
    env = {**os.environ, "HOME": str(base), "TERM": "xterm-256color"}
    env.update({"XDG_" + key + "_HOME": str(base / key) for key in ["CONFIG", "STATE", "DATA", "CACHE"]})
    env.update({"GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null"})

    def cli(*args, code=0):
        result = subprocess.run([binary, *args], env=env, capture_output=True, timeout=10)
        assert result.returncode == code, (args, result.stdout, result.stderr)
        return result.stdout

    repo = base / "fixture"
    pkg = repo / "packages" / "sample"
    cli("dev", "repo", "init", repo)
    cli("dev", "init", "sample", "--path", pkg)
    (pkg / "bin/sample").write_text("#!/bin/sh\nif [ \"$#\" -eq 0 ]; then printf 'SAMPLE-RAN\\n'; else printf '%s\\0' \"$@\"; fi\n")
    def git(*args):
        subprocess.run(["git", "-c", "user.name=Kern test", "-c", "user.email=fixture@invalid",
                        "-C", repo, *args], env=env, capture_output=True, check=True)
    git("init", "-b", "main")
    git("add", ".")
    git("commit", "-m", "Fixture package")
    git("tag", "sample/v0.1.0")
    cli("dev", "repo", "index", pkg, "--tag", "sample/v0.1.0")
    git("add", "index")
    git("commit", "-m", "Publish local catalog")

    with subprocess.Popen([binary, "api", "serve", "--stdio"], env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as server:
        def rpc(method, params=None):
            request = {"jsonrpc": "2.0", "id": 1, "method": method, "params": params or {}}
            server.stdin.write(json.dumps(request).encode() + b"\n")
            server.stdin.flush()
            assert select.select([server.stdout], [], [], 6)[0], method
            result = json.loads(server.stdout.readline())
            assert result["id"] == 1
            return result

        try:
            request = {"action": "repositories.add", "params": {"alias": "sample-repo", "url": str(repo), "auth": "local"}}
            planned = rpc("transactions.plan", request)
            assert "result" in planned, planned
            plan = planned["result"]
            assert "trust" in plan["required_approvals"]
            apply = {"plan_id": plan["plan_id"], "approvals": []}
            assert rpc("transactions.apply", apply)["error"]["data"]["code"] == "TRUST_REQUIRED"
            assert not rpc("repositories.list")["result"]["items"]
            apply["approvals"] = ["trust"]
            operation = rpc("transactions.apply", apply)["result"]["operation_id"]
            until = time.monotonic() + 8
            while True:
                r = rpc("transactions.status", {"operation_id": operation})["result"]
                if r["status"] != "running":
                    assert r["status"] == "succeeded", r
                    break
                assert time.monotonic() < until, r
                time.sleep(0.02)

            with tui(binary, env, base) as terminal:
                wait_text = terminal.wait
                terminal.key(b"2")
                wait_text(b"sample-repo/sample")
                terminal.key(b"a")
                wait_text(b"Install")
                terminal.key(b"j\r")
                wait_text(b"Latest release")
                terminal.key(b"\r")
                wait_text(b"Apply this exact plan?")
                assert not rpc("packages.list")["result"]["items"]
                terminal.key(b"y")
                wait_text(b"succeeded")
                terminal.key(b"3")
                wait_text(b"sample-repo/sample")
                terminal.key(b"a")
                wait_text(b"Run default command")
                terminal.key(b"j\r")
                wait_text(b"SAMPLE-RAN")
                terminal.key(b"7")
                wait_text(b"Paths")
                terminal.key(b"a")
                wait_text(b"Network timeout")
                terminal.key(b"j\r")
                wait_text(b"Seconds")
                terminal.key(b"\x7f\x7f42\r")
                wait_text(b"Apply this exact plan?")
                terminal.key(b"y")
                wait_text(b"succeeded")
                assert rpc("config.get")["result"]["settings"]["network"]["timeout_seconds"] == 42
                manifest = pkg / "package.toml"
                manifest.write_text(manifest.read_text().replace('version = "0.1.0"', 'version = "0.2.0"'))
                git("add", "packages")
                git("commit", "-m", "New sample version")
                git("tag", "sample/v0.2.0")
                cli("dev", "repo", "index", pkg, "--tag", "sample/v0.2.0")
                git("add", "index")
                git("commit", "-m", "Index next tagged version")
                cli("repo", "refresh", "sample-repo", "--yes")
                terminal.key(b"4")
                wait_text(b"sample-repo/sample")
                terminal.key(b"a")
                wait_text(b"Update selected package")
                terminal.key(b"j\r")
                if wait_text(b"Update options", b"Apply this exact plan?") == b"Update options":
                    terminal.key(b"\r")
                    wait_text(b"Apply this exact plan?")
                assert rpc("packages.info", {"id":"sample"})["result"]["version"] == "0.1.0"
                cli("update", "sample-repo/sample", "--yes")
                after_cli = rpc("packages.history", {"id":"sample"})["result"]["items"]
                terminal.key(b"y")
                wait_text(b"PLAN_STALE")
                assert rpc("packages.history", {"id":"sample"})["result"]["items"] == after_cli
                assert rpc("packages.info", {"id":"sample"})["result"]["version"] == "0.2.0"

            assert cli("sample", "--help", "--json", "", b"\xff") == b"--help\0--json\0\0\xff\0"
            result = rpc("runtime.run", {"id": "sample", "args": ["hello world", ""]})["result"]
            assert result["exit_code"] == 0
            assert rpc("packages.list")["result"]["items"][0]["id"] == "sample-repo/sample"
        finally:
            server.stdin.close()
            server.wait(10)


with tempfile.TemporaryDirectory() as home:
    workflow(Path(home), sys.argv[1])
