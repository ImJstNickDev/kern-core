"""One independent local publisher and XDG profile per real client, including a PTY TUI."""

import fcntl
import json
import os
import pty
import re
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import time
from contextlib import contextmanager
from pathlib import Path

BINARY = str(Path(sys.argv[1]).resolve())


class Fixture:
    def __init__(self, base):
        self.base = base
        self.repo = base / "publisher"
        self.pkg = self.repo / "packages" / "hello"
        self.index = self.repo / "index" / "hello.toml"
        self.env = dict(
            os.environ,
            HOME=str(base),
            TERM="xterm-256color",
            GIT_CONFIG_GLOBAL="/dev/null",
            GIT_CONFIG_NOSYSTEM="1",
            PATH=os.pathsep.join(
                [str(base / "bin"), str(Path(BINARY).parent), os.environ["PATH"]]
            ),
            KERN_BIN_DIR=str(base / "bin"),
        )
        for k in ("DATA", "CACHE", "STATE", "CONFIG"):
            self.env["XDG_" + k + "_HOME"] = str(base / k)
        self.cli("dev", "repo", "init", self.repo)
        self.cli("dev", "init", "hello", "--path", self.pkg)
        # README is a document: the visible prose must survive control stripping.
        (self.pkg / "README.md").write_text(
            "Fixture documentation. \u202eDISPLAY-SAFE\u202c\x07\n"
        )
        manifest = self.pkg / "package.toml"
        manifest.write_text(
            manifest.read_text().replace(
                'commands = ["sh"]', 'commands = ["sh", "hello-dependency"]'
            )
        )
        (base / "bin").mkdir()
        dependency = base / "bin" / "hello-dependency"
        dependency.write_text("#!/bin/sh\nexit 0\n")
        dependency.chmod(0o700)
        self.git("init", "-qb", "main")
        self.release("1.0.0")

    def cli(self, *args, check=True):
        return subprocess.run(
            [BINARY, *args],
            env=self.env,
            cwd=self.base,
            capture_output=True,
            check=check,
            timeout=12,
        )

    def json(self, *args):
        return json.loads(self.cli("--json", *args).stdout)["result"]

    def git(self, *args):
        return subprocess.check_output(
            [
                "git",
                "-c",
                "user.name=Kern tests",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-C",
                self.repo,
                *args,
            ],
            env=self.env,
            stderr=subprocess.PIPE,
            text=True,
        ).strip()

    def commit(self, msg):
        self.git("add", ".")
        self.git("commit", "-qm", msg)
        return self.git("rev-parse", "HEAD")

    def change(self, greeting):
        (self.pkg / "bin" / "hello").write_text(
            "#!/bin/sh\nprintf '%s\\n' '" + greeting + "'\n"
            'printf used > "$KERN_DATA_DIR/hello-marker"\n'
        )

    def release(self, version):
        self.change("HELLO-" + version)
        manifest = self.pkg / "package.toml"
        manifest.write_text(
            re.sub(
                r'^version = "[^"]+"',
                f'version = "{version}"',
                manifest.read_text(),
                count=1,
                flags=re.MULTILINE,
            )
        )
        self.commit("Hello " + version)
        self.git("tag", "hello/v" + version)
        self.cli("dev", "repo", "index", self.pkg, "--tag", "hello/v" + version)
        # The publisher advertises main as well as immutable releases.
        self.index.write_text(
            self.index.read_text().replace(
                "branches = []", 'branches = ["main"]\ndefault_branch = "main"'
            )
        )
        catalog = (
            self.index.read_text()
            .replace('category = ""', 'category = "examples"')
            .replace("tags = []", 'tags = ["greetings"]')
        )
        self.index.write_text(catalog)
        return self.commit("Index " + version)


class CLI:
    def __init__(self, f):
        self.f = f

    def change(self, action, params, approvals=()):
        commands = {
            "repositories.add": ["repo", "add", params.get("alias"), params.get("url")],
            "repositories.refresh": ["repo", "refresh", params.get("alias")],
            "shims.expose": ["expose", "hello"],
            "packages.uninstall": ["uninstall", "hello"],
        }
        args = commands.get(action, [action.split(".")[-1], "hello"])
        for k, v in params.items():
            if k in ("id", "alias", "url"):
                continue
            args.append("--" + k.replace("_", "-"))
            if v is not True:
                args.append(str(v))
        for approval in approvals:
            if approval not in params:
                args.append("--" + approval.replace("_", "-"))
        return self.f.json(*args, "--yes")

    def run(self, marker):
        assert self.f.cli("run", "hello").stdout.decode().strip() == marker


class RPC:
    def __init__(self, f):
        self.trace = []
        self.server = subprocess.Popen(
            [BINARY, "api", "serve", "--stdio"],
            env=f.env,
            cwd=f.base,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
        )
        self.sequence = 0

    def request(self, method, params):
        self.sequence += 1
        request = {
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
            "id": self.sequence,
        }
        self.server.stdin.write(json.dumps(request).encode() + b"\n")
        self.server.stdin.flush()
        assert select.select([self.server.stdout], [], [], 10)[0], method
        response = json.loads(self.server.stdout.readline())
        self.trace.append([request, response])
        assert response["id"] == self.sequence
        return response

    def change(self, action, params, approvals=()):
        review = self.request("transactions.plan", {"action": action, "params": params})
        assert "result" in review, review
        plan = review["result"]
        assert set(plan["required_approvals"]) == set(approvals), plan
        if approvals:
            refusal = self.request(
                "transactions.apply", {"plan_id": plan["plan_id"], "approvals": []}
            )
            codes = {
                "trust": "TRUST_REQUIRED",
                "confirm_purge": "PURGE_CONFIRMATION_REQUIRED",
                "allow_yanked": "YANKED",
                "allow_rewind": "BRANCH_REWIND",
            }
            assert refusal["error"]["data"]["code"] == codes[approvals[0]], refusal
        accepted = self.request(
            "transactions.apply", {"plan_id": plan["plan_id"], "approvals": approvals}
        )["result"]
        until = time.monotonic() + 12
        while time.monotonic() < until:
            state = self.request(
                "transactions.status", {"operation_id": accepted["operation_id"]}
            )["result"]
            if state["status"] != "running":
                assert state["status"] == "succeeded", state
                return state
            time.sleep(0.02)
        raise TimeoutError(accepted)

    def run(self, marker):
        outcome = self.request("runtime.run", {"id": "hello"})["result"]
        assert outcome["stdout"].strip() == marker and outcome["exit_code"] == 0, (
            outcome
        )

    def close(self):
        self.server.stdin.close()
        assert self.server.wait(10) == 0
        if len(sys.argv) > 3:
            Path(sys.argv[3]).write_text(json.dumps(self.trace))


class Terminal:
    """Observe actual Ratatui output. Resizing requests a full frame after a differential draw."""

    def __init__(self, f):
        self.master, self.slave = pty.openpty()
        self.width = 140
        self.resize()
        self.before = termios.tcgetattr(self.slave)
        self.process = subprocess.Popen(
            [BINARY, "tui", "--no-color"],
            env=f.env,
            cwd=f.base,
            stdin=self.slave,
            stdout=self.slave,
            stderr=self.slave,
        )
        self.seen = bytearray()
        self.wait("Dashboard")

    def resize(self):
        self.width = 281 - self.width
        fcntl.ioctl(
            self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 48, self.width, 0, 0)
        )
        if hasattr(self, "process"):
            self.process.send_signal(signal.SIGWINCH)

    def key(self, text):
        os.write(self.master, text.encode())

    def wait(self, text):
        data = bytearray()
        until = time.monotonic() + 7
        redraw = time.monotonic() + 0.35
        while time.monotonic() < until:
            if select.select([self.master], [], [], 0.05)[0]:
                part = os.read(self.master, 65536)
                data.extend(part)
                self.seen.extend(part)
                display = re.sub(rb"\x1b\[[0-9;?]*[a-zA-Z]", b" ", data)
                if text.encode() in b" ".join(display.split()):
                    return
            if time.monotonic() >= redraw:
                self.resize()
                redraw = time.monotonic() + 0.4
        raise AssertionError(
            (text, display.decode(errors="replace").replace("─", "")[-2500:])
        )

    def close(self):
        try:
            self.key("\x03")
            # A terminal frame can exceed the PTY buffer. Keep consuming stdout
            # while the TUI handles the exit key and restores the terminal.
            until = time.monotonic() + 4
            while self.process.poll() is None and time.monotonic() < until:
                if select.select([self.master], [], [], 0.05)[0]:
                    os.read(self.master, 65536)
            assert self.process.poll() == 0
            assert termios.tcgetattr(self.slave) == self.before
        finally:
            if self.process.poll() is None:
                self.process.kill()
                self.process.wait()
            os.close(self.master)
            os.close(self.slave)


class TUI:
    def __init__(self, f):
        self.f = f

    @contextmanager
    def screen(self):
        t = Terminal(self.f)
        try:
            yield t
        finally:
            t.close()

    def change(self, action, params, approvals=()):
        with self.screen() as t:
            page, index = {
                "repositories.add": ("5", 0),
                "repositories.refresh": ("5", 1),
                "packages.install": ("2", 1),
                "packages.track": ("3", 2),
                "packages.update": ("3", 3),
                "packages.pin": ("3", 4),
                "packages.unpin": ("3", 5),
                "packages.rollback": ("3", 6),
                "shims.expose": ("3", 7),
                "packages.uninstall": ("3", 11 if params.get("purge") else 9),
            }[action]
            t.key(page)
            if action == "repositories.add":
                t.wait("No repositories")
            elif action == "repositories.refresh":
                t.wait("local")
            elif action == "packages.uninstall" and params.get("purge"):
                t.wait("No installed")
            else:
                t.wait("local/hello")
            t.key("a")
            t.wait("Actions")
            t.key("j" * index + "\r")
            if action == "repositories.add":
                t.wait("Local alias")
                t.key("local\r" + str(self.f.repo) + "\r\r\r\r")
            elif action in ("packages.install", "packages.track"):
                t.wait("Latest release")
                # The fixture has one distribution, stable releases in descending order, main last.
                choice = 3 if "branch" in params else 2 if "version" in params else 0
                t.key("j" * choice)
                if params.get("offline"):
                    t.key("o")
                if params.get("allow_rewind"):
                    t.key("w")
                t.key("\r")
            elif action == "packages.update":
                t.wait("Update options")
                if params.get("allow_rewind"):
                    t.key("w")
                if params.get("allow_yanked"):
                    t.key("y")
                t.key("\r")
            elif action == "shims.expose":
                t.wait("Launcher name")
                t.key("\r" + params["as"] + "\r")
            elif action == "packages.uninstall" and params.get("purge"):
                t.wait("Package ID")
                t.key("local/hello\r")
            for flag in approvals:
                t.wait("Approve " + flag.replace("_", " ") + "?")
                t.key("y")
            t.wait("Apply this exact plan?")
            t.key("y")
            t.wait("succeeded")

    def run(self, marker):
        with self.screen() as t:
            t.key("3")
            t.wait("local/hello")
            t.key("a")
            t.wait("Run default command")
            t.key("j\r")
            t.wait(marker)
            t.wait("exited with 0")

    def page_results(self):
        for i in range(26):
            name = f"zpage-{i:02}"
            self.f.cli("dev", "init", name, "--path", self.f.repo / "packages" / name)
            (self.f.repo / "index" / (name + ".toml")).write_text(
                f'schema=1\n[package]\nname="{name}"\npath="packages/{name}"\ndescription="Page fixture"'
                '\n[tracking]\ndefault="branch"\ndefault_branch="main"\nbranches=["main"]\n'
            )
        self.f.commit("Page fixtures")
        self.change("repositories.refresh", {"alias": "local"})
        with self.screen() as t:
            t.key("2")
            t.wait("] Next")
            t.key("]")
            t.wait("zpage-25")
            t.key("[")
            t.wait("local/hello")

    def publication(self, expected):
        with self.screen() as t:
            t.key("3")
            t.wait("local/hello")
            t.wait("Publication " + expected)
            t.wait("Known releases")
            t.wait("1.0.0")

    def failed_batch(self):
        with self.screen() as t:
            t.key("6")
            t.wait("packages.update")
            t.wait("Duration")
            t.wait("local/hello")
            t.wait("failed")
            t.wait("NETWORK_ERROR")

    def dependency_warning(self):
        (self.f.base / "bin" / "hello-dependency").unlink()
        with self.screen() as t:
            t.wait("Warnings")
            t.wait("requires hello-dependency")

    def warnings(self):
        with self.screen() as t:
            t.wait("Warnings")
            t.wait("kern repo doctor local")
            t.key("6")
            t.wait("repositories.refresh")
            t.wait("failed")
            t.wait("NETWORK_ERROR")

    def document(self):
        with self.screen() as t:
            t.key("3")
            t.wait("local/hello")
            t.key("d")
            t.wait("DISPLAY-SAFE")
            assert (
                b"\x07" not in t.seen
                and "\u202e".encode() not in t.seen
                and "\u202c".encode() not in t.seen
            )


def lifecycle(base, kind):
    f = Fixture(base)
    client = {"cli": CLI, "rpc": RPC, "tui": TUI}[kind](f)

    def change(action, **p):
        approvals = tuple(
            flag
            for flag, on in [
                ("trust", action == "repositories.add"),
                ("allow_yanked", p.get("allow_yanked")),
                ("allow_rewind", p.get("allow_rewind")),
                ("confirm_purge", p.get("purge")),
            ]
            if on
        )
        if action.startswith(("packages.", "shims.")):
            p["id"] = "hello"
        return client.change(action, p, approvals)

    try:
        change("repositories.add", alias="local", url=str(f.repo), auth="local")
        moved = base / "temporarily-unavailable"
        f.repo.rename(moved)
        assert f.cli("repo", "refresh", "local", "--yes", check=False).returncode != 0
        if kind == "tui":
            client.warnings()
        change("packages.install", version="1.0.0", offline=True)
        filtered = f.json(
            "list", "--repo", "local", "--tag", "greetings", "--category", "examples"
        )
        assert [row["id"] for row in filtered["items"]] == ["local/hello"], filtered
        client.run("HELLO-1.0.0")
        if kind == "tui":
            client.document()
        moved.rename(f.repo)
        change("repositories.refresh", alias="local")
        change("packages.track", branch="main")
        assert f.json("info", "hello")["tracking"]["kind"] == "branch"
        fork = f.git("rev-parse", "HEAD")
        f.change("HELLO-BRANCH")
        f.commit("Update hello branch")
        change("packages.update")
        client.run("HELLO-BRANCH")
        change("packages.pin")
        assert f.json("info", "hello")["pinned"]
        change("packages.unpin")
        assert not f.json("info", "hello")["pinned"]
        f.git("reset", "--hard", fork)
        f.change("HELLO-REWIND")
        f.commit("Rewritten branch fixture")
        change("packages.update", allow_rewind=True)
        client.run("HELLO-REWIND")
        change("packages.rollback")
        client.run("HELLO-BRANCH")
        assert f.json("info", "hello")["pinned"]
        change("packages.unpin")
        change("packages.track", release=True)
        client.run("HELLO-1.0.0")
        if kind == "tui":
            client.publication("published")
            record = f.index.read_text()
            f.index.unlink()
            f.commit("Withdraw the installed hello package")
            change("repositories.refresh", alias="local")
            client.publication("unpublished")
            assert "unpublished" in f.cli("list").stdout.decode()
            client.run("HELLO-1.0.0")
            f.index.write_text(record)
            f.commit("Restore hello to the catalog")
            change("repositories.refresh", alias="local")
            client.publication("published")
            f.repo.rename(moved)
            result = f.cli("update", "--all", "--yes", check=False)
            assert result.returncode == 7, result
            client.failed_batch()
            moved.rename(f.repo)
        f.release("1.1.0")
        change("packages.update")
        client.run("HELLO-1.1.0")
        change("shims.expose", **{"as": "hello-fixture"})
        shim = base / "bin" / "hello-fixture"
        assert (
            subprocess.check_output([shim], env=f.env, cwd=base).strip()
            == b"HELLO-1.1.0"
        )
        if kind == "rpc":
            for method, params in [
                ("repositories.info", {"alias": "local"}),
                ("repositories.doctor", {"alias": "local", "offline": True}),
                ("packages.list", {}),
                ("packages.search", {}),
                ("packages.info", {"id": "hello"}),
                ("packages.versions", {"id": "hello", "limit": 1}),
                ("packages.history", {"id": "hello", "limit": 1}),
                ("updates.list", {}),
                ("operations.list", {"limit": 3}),
                ("shims.list", {}),
            ]:
                result = client.request(method, params)
                assert "result" in result and result["result"].get("items", [True]), (
                    result
                )
        marker = next((base / "DATA").rglob("hello-marker"))
        change("packages.uninstall")
        assert marker.exists() and not shim.exists() and not f.json("list")["items"]
        if kind == "cli":
            denied = f.cli(
                "--json", "uninstall", "hello", "--purge", "--yes", check=False
            )
            assert (
                json.loads(denied.stdout)["error"]["code"]
                == "PURGE_CONFIRMATION_REQUIRED"
                and marker.exists()
            )
        change("packages.uninstall", purge=True)
        assert not marker.exists()
        # Explicitly selecting a yanked version requires an independent grant.
        f.index.write_text(
            f.index.read_text().replace("yanked = false", "yanked = true")
        )
        f.commit("Yank releases")
        change("repositories.refresh", alias="local")
        change("packages.install", version="1.1.0", allow_yanked=True)
        change("packages.update", allow_yanked=True)
        client.run("HELLO-1.1.0")
        if kind == "tui":
            client.page_results()
            client.dependency_warning()
    finally:
        if kind == "rpc":
            client.close()


with tempfile.TemporaryDirectory() as home:
    lifecycle(Path(home), sys.argv[2])
