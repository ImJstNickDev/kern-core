"""Opt-in GitHub transport checks for the official hello catalog and a private hello fixture."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


def verify(binary, mode, url, profile, public_version):
    env = os.environ.copy()
    # Keep gh's authenticated configuration when redirecting Kern's XDG paths.
    config = env.get("XDG_CONFIG_HOME") or str(Path.home() / ".config")
    env.setdefault("GH_CONFIG_DIR", str(Path(config) / "gh"))
    for name in ("CONFIG", "DATA", "CACHE", "STATE"):
        env["XDG_" + name + "_HOME"] = str(profile / name.lower())
    env["KERN_BIN_DIR"] = str(profile / "bin")

    def run(*args, denied=False, expect_failure=False):
        command_env = env.copy()
        if denied:
            command_env.update(GH_TOKEN="invalid-fixture-credential", GITHUB_TOKEN="invalid-fixture-credential")
        result = subprocess.run([binary, *args], env=command_env, cwd=profile,
                                capture_output=True, timeout=180)
        if (result.returncode != 0) != expect_failure:
            raise RuntimeError(f"{mode} / {args[0]} returned {result.returncode}")
        return result.stdout

    for args in [("repo", "list"), ("list", "--available"), ("list",)]:
        assert json.loads(run("--json", *args))["result"]["items"] == []
    for method in ["repositories.list", "packages.search", "packages.list"]:
        request = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method})
        reply = subprocess.check_output([binary, "api", "serve", "--stdio"], input=request + "\n",
                                        text=True, env=env, cwd=profile, timeout=15)
        assert json.loads(reply)["result"]["items"] == []
    auth = "ssh" if mode == "hybrid" else mode
    asset_access = ["--asset-auth", "gh"] if mode in ("public", "hybrid") else []
    run("repo", "add", "fixture", url, "--auth", auth, "--trust", "--yes", *asset_access)
    run("install", "fixture/hello", "--branch", "main", "--yes")
    assert run("hello", "World") == b"Hello, World!\n"
    run("track", "fixture/hello", "--version", "1.0.0", "--yes")
    assert run("hello", "--version") == b"1.0.0\n"
    if mode != "ssh":
        version = public_version if mode == "public" else "1.0.0"
        run("track", "fixture/hello", "--version", version, "--distribution", "artifact", "--yes")
        assert run("hello", "--version") == (version + "\n").encode()
        assert run("hello", "offline", denied=True) == b"Hello, offline!\n"
        if mode == "public":
            assert b"hello World" in run("hello", "--help")
        if mode == "gh":
            run("repo", "refresh", "fixture", "--yes", denied=True, expect_failure=True)
            assert run("hello", "after failure") == b"Hello, after failure!\n"
    print(f"{mode}: passed", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kern", type=Path, required=True)
    parser.add_argument("--private-https", required=True)
    parser.add_argument("--private-ssh", required=True)
    parser.add_argument("--public-version", default="1.1.1")
    args = parser.parse_args()
    binary = args.kern.resolve(strict=True)
    for mode, url in [("public", "https://github.com/ImJstNickDev/kern-utilities.git"),
                      ("ssh", args.private_ssh), ("gh", args.private_https), ("hybrid", args.private_ssh)]:
        with tempfile.TemporaryDirectory(prefix="kern-live-" + mode + "-") as folder:
            verify(binary, mode, url, Path(folder), args.public_version)


if __name__ == "__main__":
    main()
