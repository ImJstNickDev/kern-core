"""Lifecycle tests with two synthetic packages, a real Git publisher and private XDG roots."""

import json
import os
from pathlib import Path
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest

BINARY = str(Path(sys.argv.pop(1)).resolve())
GIT = shutil.which("git")


class Lifecycle(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.repo = self.root / "publisher"
        self.env = dict(
            os.environ,
            HOME=tmp.name,
            GIT_CONFIG_GLOBAL="/dev/null",
            GIT_CONFIG_NOSYSTEM="1",
            KERN_BIN_DIR=str(self.root / "bin"),
        )
        for key in ["CACHE", "DATA", "CONFIG", "STATE"]:
            self.env[f"XDG_{key}_HOME"] = str(self.root / key)
        self.cli("dev", "repo", "init", self.repo)
        self.git("init", "-qb", "main")
        for name in ("alpha", "beta"):
            self.cli("dev", "init", name, "--path", self.pkg(name))
            (self.repo / "index" / f"{name}.toml").write_text(f'''schema=1
[package]
name="{name}"
description="Test"
path="packages/{name}"
[tracking]
default="branch"
default_distribution="git"
default_branch="main"
branches=["main"]
''')
        self.publish("0.1.0")
        self.cli("repo", "add", "lab", self.repo, "--trust", "--yes")

    def pkg(self, name):
        return self.repo / "packages" / name

    def git(self, *args):
        return subprocess.check_output(
            [
                GIT,
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-C",
                self.repo,
                *args,
            ],
            env=self.env,
            stderr=subprocess.PIPE,
            text=True,
        ).strip()

    def commit(self):
        self.git("add", ".")
        self.git("commit", "-qm", "Fixture snapshot")
        return self.git("rev-parse", "HEAD")

    def publish(self, version):
        self.commit()
        for name in ("alpha", "beta"):
            tag = f"{name}/v{version}"
            self.git("tag", "-am", "release", tag)
            self.cli("dev", "repo", "index", self.pkg(name), "--tag", tag)
        self.commit()

    def cli(self, *args, exitcode=0):
        result = subprocess.run(
            [BINARY, "--json", *args],
            env=self.env,
            cwd=self.root,
            capture_output=True,
            timeout=20,
        )
        self.assertEqual(
            result.returncode, exitcode, (args, result.stderr, result.stdout)
        )
        data = json.loads(result.stdout)
        return data.get("result", data.get("error"))

    def rpc(self, method, params):
        result = subprocess.run(
            [BINARY, "api", "serve", "--stdio"],
            cwd=self.root,
            env=self.env,
            input=json.dumps(dict(jsonrpc="2.0", id=1, method=method, params=params))
            + "\n",
            text=True,
            capture_output=True,
            timeout=10,
            check=True,
        )
        return json.loads(result.stdout)["result"]

    def refresh(self):
        self.cli("repo", "refresh", "lab", "--yes")

    def tracking(self):
        return self.cli("info", "alpha")["tracking"]

    def install(self, name, *options):
        self.cli("install", name, *options, "--yes")

    def test_partial_tracking_and_policy_only_rollback(self):
        for name in ("alpha", "beta"):
            p = self.pkg(name) / "package.toml"
            p.write_text(
                p.read_text().replace('version = "0.1.0"', 'version = "0.2.0"')
            )
        self.publish("0.2.0")
        self.refresh()
        self.install("alpha", "--version", "0.1.0")
        self.cli("track", "alpha", "--distribution", "git", "--yes")
        self.assertEqual(self.tracking()["selector"], "0.1.0")
        self.cli("track", "alpha", "--version", "0.2.0", "--yes")
        self.cli("track", "alpha", "--release", "--yes")
        info = self.cli("info", "alpha")
        self.assertEqual(info["tracking"]["kind"], "release")
        self.cli("rollback", "alpha", "--yes")
        new = self.cli("info", "alpha")
        self.assertEqual(new["active_revision"], info["active_revision"])
        self.assertEqual(new["tracking"]["selector"], "0.2.0")
        self.assertTrue(new["pinned"])

    def test_rolling_release_requires_opt_in_for_prereleases(self):
        for name in ("alpha", "beta"):
            manifest = self.pkg(name) / "package.toml"
            manifest.write_text(
                manifest.read_text().replace(
                    'version = "0.1.0"', 'version = "0.2.0-rc.1"'
                )
            )
        self.publish("0.2.0-rc.1")
        self.refresh()
        self.install("alpha", "--release")
        self.assertEqual(self.cli("info", "alpha")["declared_version"], "0.1.0")
        self.cli("track", "alpha", "--release", "--prerelease", "--yes")
        prerelease = self.cli("info", "alpha")
        self.assertEqual(prerelease["declared_version"], "0.2.0-rc.1")
        self.assertTrue(prerelease["tracking"]["prerelease"])
        self.cli("track", "alpha", "--distribution", "git", "--yes")
        self.assertEqual(
            self.cli("info", "alpha")["active_revision"], prerelease["active_revision"]
        )

    def test_yanked_pin_and_rollback(self):
        self.install("alpha", "--version", "0.1.0")
        self.cli("track", "alpha", "--branch", "main", "--yes")
        index = self.repo / "index/alpha.toml"
        index.write_text(index.read_text().replace("yanked = false", "yanked = true"))
        self.commit()
        self.refresh()
        for cmd in ("rollback", "pin"):
            plan = self.cli(cmd, "alpha", "--dry-run")["params"]
            self.assertIn("yanked", " ".join(plan.get("warnings", [])))
            res = self.cli(cmd, "alpha", "--yes")["result"]
            self.assertIn("yanked", " ".join(res["warnings"]))

    def test_withdrawal_refresh_and_republication(self):
        self.install("alpha", "--branch", "main")
        idx = self.repo / "index/alpha.toml"
        index = idx.read_bytes()
        for publication in [
            "published",
            "unpublished",
            "published",
            "disabled",
            "removed",
        ]:
            if publication == "unpublished":
                idx.unlink()
                self.commit()
                self.refresh()
            elif publication == "published" and not idx.exists():
                idx.write_bytes(index)
                self.commit()
                self.refresh()
            elif publication in ("disabled", "removed"):
                cmd = {"disabled": "disable", "removed": "remove"}[publication]
                self.cli("repo", cmd, "lab", "--yes")
            for info in (
                self.cli("list")["items"][0],
                self.rpc("packages.info", {"id": "lab/alpha"}),
            ):
                self.assertEqual(info["publication"], publication)
                self.assertEqual(info["source"]["alias"], "lab")
                self.assertEqual(info["declared_version"], "0.1.0")
                self.assertEqual(
                    len(info["releases"]), int(publication != "unpublished")
                )
                self.assertEqual(
                    [r["version"] for r in info["known_releases"]], ["0.1.0"]
                )
            update = self.cli("updates", "--offline")["items"][0]
            self.assertEqual(update["publication"], publication)
            self.assertEqual(
                update["status"],
                "up_to_date" if publication == "published" else "blocked",
            )
            self.assertEqual(
                subprocess.check_output([BINARY, "run", "alpha"], env=self.env),
                b"alpha\n",
            )

    def test_stale_source_preserves_last_good_candidate_and_diagnostic(self):
        self.install("alpha", "--branch", "main")
        (self.pkg("alpha") / "README.md").write_text("new payload")
        self.commit()
        self.refresh()
        self.git("tag", "-fam", "retagged", "alpha/v0.1.0", "alpha/v0.1.0^{}")
        proc = subprocess.run(
            [BINARY, "--json", "repo", "refresh", "lab", "--yes"],
            env=self.env,
            capture_output=True,
        )
        self.assertEqual(
            json.loads(proc.stdout)["error"]["code"], "IMMUTABLE_RELEASE_CHANGED"
        )
        candidate = self.cli("updates", "--offline")["items"][0]
        self.assertEqual(candidate["status"], "stale")
        self.assertIsNone(candidate["update_available"])
        self.assertTrue(candidate["cached_candidate"]["update_available"])
        self.assertEqual(candidate["last_observation"]["status"], "stale")
        self.assertEqual(candidate["last_observation"]["branch"], "main")
        self.assertIsInstance(candidate["last_observation"]["checked_at"], int)
        self.cli("uninstall", "alpha", "--yes")
        self.cli("gc", "--yes")
        proc = subprocess.run(
            [BINARY, "--json", "install", "alpha", "--yes"],
            env=self.env,
            capture_output=True,
        )
        self.assertEqual(
            json.loads(proc.stdout)["error"]["code"], "IMMUTABLE_RELEASE_CHANGED"
        )

    def test_git_preflight_and_cache_work(self):
        self.install("alpha", "--branch", "main")
        self.cli("expose", "alpha", "--as", "test-alpha", "--yes")
        old_active = self.cli("info", "alpha")
        old = old_active["revision"]
        subprocess.check_call(
            [BINARY, "run", "alpha"], env=self.env, stdout=subprocess.DEVNULL
        )
        data = self.root / "DATA/kern/utilities" / old_active["uuid"] / "alpha/sentinel"
        data.write_text("persistent state")
        shim = self.root / "bin/test-alpha"
        shim_before = shim.read_bytes(), shim.stat().st_ino
        manifest = self.pkg("alpha") / "package.toml"
        manifest.write_text(
            manifest.read_text().replace('["sh"]', '["kern-test-absent"]')
        )
        self.commit()
        for flags, mode in [([], "fetched"), (["--offline"], "cached")]:
            for target in ("alpha", "--all"):
                p = self.cli("update", target, "--dry-run", *flags)["params"]
                self.assertEqual(
                    [(w["alias"], w["mode"]) for w in p["source_work"]], [("lab", mode)]
                )
                self.assertEqual(
                    p["source_work"][0]["catalog_commit"], self.git("rev-parse", "HEAD")
                )
                detail = p["_batch"][0]["plan"] if target == "--all" else p
                self.assertEqual(detail["missing_dependencies"], ["kern-test-absent"])
                self.assertIn("PATH", " ".join(detail["warnings"]))
                self.assertEqual(self.cli("info", "alpha")["revision"], old)
                self.assertEqual(data.read_text(), "persistent state")
                self.assertEqual((shim.read_bytes(), shim.stat().st_ino), shim_before)
        dev = self.cli("dev", "install", self.pkg("alpha"), "--dry-run")["params"]
        self.assertEqual(dev["missing_dependencies"], ["kern-test-absent"])
        binary = self.pkg("alpha") / "bin/alpha"
        binary.chmod(0o644)
        self.commit()
        self.refresh()
        self.assertIn("entrypoint", self.cli("updates")["items"][0]["error"])
        binary.chmod(0o755)
        manifest.write_text(
            manifest.read_text()
            .replace('default_command = "alpha"', 'default_command = "new"')
            .replace('[[commands]]\nname = "alpha"', '[[commands]]\nname = "new"')
        )
        self.commit()
        self.refresh()
        self.assertIn("SHIM_CONFLICT", self.cli("updates")["items"][0]["error"])
        self.assertEqual(self.cli("info", "alpha")["revision"], old)

    def test_cache_loss_reports_unknown_without_changing_the_active_package(self):
        self.install("alpha", "--branch", "main")
        previous = self.cli("info", "alpha")
        shutil.rmtree(self.root / "CACHE/kern/git")
        status = self.cli("updates", "--offline")["items"][0]
        self.assertEqual(status["status"], "unknown")
        self.assertEqual(status["cached_candidate"]["tree"], previous["tree"])
        self.assertIsNone(status["update_available"])
        self.assertEqual(self.cli("info", "alpha")["revision"], previous["revision"])

    def test_cached_release_candidate_tracks_the_installed_policy(self):
        self.install("alpha", "--release")
        for name in ("alpha", "beta"):
            manifest = self.pkg(name) / "package.toml"
            manifest.write_text(
                manifest.read_text().replace('version = "0.1.0"', 'version = "0.2.0"')
            )
        self.publish("0.2.0")
        self.refresh()
        latest = self.cli("updates", "--offline")["items"][0]
        self.assertEqual(latest["cached_candidate"]["version"], "0.2.0")
        cache = self.root / "CACHE/kern/git"
        saved = self.root / "saved-cache"
        cache.rename(saved)
        unknown = self.cli("updates", "--offline")["items"][0]
        self.assertEqual(unknown["status"], "unknown")
        self.assertEqual(unknown.get("cached_candidate"), latest["cached_candidate"])
        saved.rename(cache)
        self.cli("track", "alpha", "--version", "0.1.0", "--yes")
        cache.rename(saved)
        fixed = self.cli("updates", "--offline")["items"][0]
        self.assertEqual(fixed["cached_candidate"]["version"], "0.1.0")
        self.assertFalse(fixed["cached_candidate"]["update_available"])

    def test_warning_allows_install_and_runtime_reports_missing_command(self):
        manifest = self.pkg("alpha") / "package.toml"
        manifest.write_text(
            manifest.read_text().replace('["sh"]', '["kern-test-absent"]')
        )
        self.commit()
        self.refresh()
        self.install("alpha", "--branch", "main")
        review = self.cli("install", "alpha", "--branch", "main", "--dry-run")["params"]
        self.assertEqual(review.get("missing_dependencies"), ["kern-test-absent"])
        run = subprocess.run(
            [BINARY, "--json", "run", "alpha"], env=self.env, capture_output=True
        )
        self.assertNotEqual(run.returncode, 0)
        self.assertIn(b"DEPENDENCY_MISSING", run.stderr)

    def test_artifact_preflight_reports_deferred_manifest_checks(self):
        index = self.repo / "index/alpha.toml"
        with index.open("a") as f:
            f.write(
                "\n[[releases.artifacts]]\nplatform='any-linux'\nprovider='github-release'\n"
                f"asset='alpha.tar.gz'\nsha256='{64 * '0'}'\nsize=123\n"
            )
        self.commit()
        self.refresh()
        plan = self.cli(
            "install", "alpha", "--release", "--distribution", "artifact", "--dry-run"
        )["params"]
        self.assertEqual(plan["dependency_check"], "deferred")
        self.assertIn("manifest", " ".join(plan["warnings"]))
        self.assertEqual(plan["_target"]["artifact"]["size"], 123)

    def test_legacy_operation_times_remain_unknown_after_upgrade(self):
        import uuid

        op = str(uuid.uuid4())
        self.install("alpha", "--branch", "main")
        prior = self.cli("info", "alpha")
        (self.pkg("alpha") / "README.md").write_text("v2")
        self.commit()
        self.cli("update", "alpha", "--yes")
        active = self.cli("info", "alpha")
        history = self.rpc("packages.history", {"id": "alpha"})
        db = self.root / "DATA/kern/kern.db"
        # Restore the v1 transaction schema around genuine installed state,
        # operations and history. Historical times were absent in that schema.
        with sqlite3.connect(db) as con:
            con.executescript("""
                DROP TABLE operation_items;
                DROP TABLE e_branch_checks;
                DROP TABLE e_release_candidates;
                ALTER TABLE operations RENAME TO newer_operations;
                CREATE TABLE operations(id TEXT PRIMARY KEY,plan TEXT NOT NULL UNIQUE REFERENCES plans(id),
                    status TEXT NOT NULL,result TEXT,error TEXT,owner TEXT);
                INSERT INTO operations SELECT id,plan,status,result,error,owner FROM newer_operations;
                DROP TABLE newer_operations;
                PRAGMA user_version=1;
                INSERT INTO plans VALUES('old','packages.update','{"all":true}','[]',0,0);
            """)
            old_result = json.dumps(
                {
                    "partial_failure": True,
                    "items": [
                        {"id": "lab/alpha", "status": "failed", "error": "unavailable"}
                    ],
                }
            )
            con.execute(
                "INSERT INTO operations VALUES(?,'old','succeeded',?,NULL,NULL)",
                [op, old_result],
            )
            for count, items in [
                (
                    1,
                    [
                        {
                            "alias": "a",
                            "error": {"code": "NETWORK_ERROR", "message": "offline"},
                        }
                    ],
                ),
                (
                    2,
                    [
                        {"alias": "b", "status": "ready"},
                        {
                            "alias": "a",
                            "error": {"code": "NETWORK_ERROR", "message": "offline"},
                        },
                    ],
                ),
            ]:
                plan = f"old-refresh-{count}"
                con.execute(
                    "INSERT INTO plans VALUES(?,'repositories.refresh',?,'[]',0,0)",
                    [plan, json.dumps({"all": True})],
                )
                con.execute(
                    "INSERT INTO operations VALUES(?,?,'succeeded',?,NULL,NULL)",
                    [
                        plan,
                        plan,
                        json.dumps(
                            {"failed": 1, "partial_failure": True, "items": items}
                        ),
                    ],
                )
        for plan, expected in [
            ("old-refresh-1", "failed"),
            ("old-refresh-2", "partial"),
        ]:
            old_refresh = self.rpc("transactions.status", {"operation_id": plan})
            self.assertEqual(old_refresh["status"], expected)
            self.assertIsNone(old_refresh["completed_at"])
        status = self.rpc("transactions.status", {"operation_id": op})
        self.assertEqual(status["status"], "failed")
        self.assertIsNone(status["started_at"])
        self.assertIsNone(status["completed_at"])
        self.assertEqual(
            self.cli("info", "alpha")["active_revision"], active["active_revision"]
        )
        self.assertEqual(self.rpc("packages.history", {"id": "alpha"}), history)
        self.assertEqual(
            subprocess.check_output([BINARY, "run", "alpha"], env=self.env), b"alpha\n"
        )
        rollback = self.cli("rollback", "alpha", "--yes")
        self.assertEqual(
            rollback["result"]["active_revision"], prior["active_revision"]
        )
        self.assertIsInstance(rollback["started_at"], int)
        self.assertIsInstance(rollback["completed_at"], int)

    def test_committed_activation_survives_postcommit_failure(self):
        db = self.root / "DATA/kern/kern.db"

        def inject():
            with sqlite3.connect(db) as con:
                con.execute("""
                    CREATE TRIGGER fail_finalization BEFORE UPDATE OF phase ON e_journal
                    WHEN NEW.phase='committed' AND NEW.key LIKE '%/alpha'
                    BEGIN SELECT RAISE(FAIL,'fixture finalization failure'); END
                """)

        def clear():
            with sqlite3.connect(db) as con:
                con.execute("DROP TRIGGER fail_finalization")

        inject()
        try:
            op = self.cli("install", "alpha", "--branch", "main", "--yes")
        finally:
            clear()
        info = self.cli("info", "alpha")
        status = self.rpc("transactions.status", {"operation_id": op["operation_id"]})
        self.assertEqual(status["status"], "succeeded")
        self.assertEqual(status["result"]["revision"], info["active_revision"])
        self.assertTrue(status["result"]["warnings"])
        self.assertIsNone(status["error"])
        self.install("beta", "--branch", "main")
        for name in ("alpha", "beta"):
            (self.pkg(name) / "README.md").write_text("new")
        latest = self.commit()
        inject()
        try:
            batch = self.cli("update", "--all", "--yes")
        finally:
            clear()
        outcomes = self.rpc(
            "transactions.status", {"operation_id": batch["operation_id"]}
        )
        self.assertEqual(outcomes["status"], "succeeded")
        self.assertEqual(
            [row["status"] for row in outcomes["result"]["items"]],
            ["succeeded", "succeeded"],
        )
        self.assertTrue(outcomes["result"]["items"][0]["result"]["warnings"])
        self.assertEqual(self.cli("info", "alpha")["commit"], latest)
        self.assertEqual(self.cli("info", "beta")["commit"], latest)

    def test_failed_mixed_and_interrupted_batches(self):
        for name in ("alpha", "beta"):
            self.install(name, "--branch", "main")
            (self.pkg(name) / "bin" / name).chmod(0o644)
        self.commit()
        for failing in (2, 1):
            if failing == 1:
                (self.pkg("beta") / "bin/beta").chmod(0o755)
                self.commit()
            operation = self.cli("update", "--all", "--yes", exitcode=7)
            expected = "failed" if failing == 2 else "partial"
            status = self.rpc(
                "transactions.status", {"operation_id": operation["operation_id"]}
            )
            self.assertEqual(status["status"], expected)
            self.assertEqual(
                sum(it["status"] == "failed" for it in status["result"]["items"]),
                failing,
            )
            self.assertLessEqual(status["started_at"], status["completed_at"])
        (self.pkg("alpha") / "bin/alpha").chmod(0o755)
        for name in ("alpha", "beta"):
            (self.pkg(name) / "updated").touch()
        self.commit()
        self.refresh()
        # A Git child stops its manager on the first Git read following alpha's commit.
        # This barrier exercises a real SIGKILL between two separate SQLite commits.
        db = self.root / "DATA/kern/kern.db"
        marker = self.root / "between"
        wrapper = self.root / "bin/git"
        wrapper.parent.mkdir(exist_ok=True)
        wrapper.write_text(f"""#!{sys.executable}
import json, os, signal, sqlite3, sys
from pathlib import Path
db = sqlite3.connect({str(db)!r})
raw, = db.execute("SELECT active FROM e_install WHERE key LIKE '%/alpha'").fetchone()
if json.loads(raw)["commit"] == {self.git("rev-parse", "HEAD")!r}:
    os.kill(os.getppid(), signal.SIGSTOP)
    Path({str(marker)!r}).touch()
os.execv({GIT!r}, [{GIT!r}, *sys.argv[1:]])
""")
        wrapper.chmod(0o755)
        env = dict(self.env, PATH=str(wrapper.parent) + os.pathsep + self.env["PATH"])
        proc = subprocess.Popen(
            [BINARY, "update", "--offline", "--all", "--yes"],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:
            until = time.monotonic() + 15
            while (
                not marker.exists() and proc.poll() is None and time.monotonic() < until
            ):
                time.sleep(0.01)
            self.assertTrue(
                marker.exists(), "batch did not reach the interruption boundary"
            )
        finally:
            proc.kill()
            proc.wait(timeout=5)
        with sqlite3.connect(db) as con:
            (op,) = con.execute(
                "SELECT id FROM operations ORDER BY rowid DESC LIMIT 1"
            ).fetchone()
        status = self.rpc("transactions.status", {"operation_id": op})
        self.assertEqual(status["status"], "partial")
        self.assertEqual(
            [(it["id"], it["status"]) for it in status["result"]["items"]],
            [("lab/alpha", "succeeded"), ("lab/beta", "pending")],
        )
        self.assertLessEqual(status["started_at"], status["completed_at"])
        for name in ("alpha", "beta"):
            self.assertEqual(
                self.cli("info", name)["commit"] == self.git("rev-parse", "HEAD"),
                name == "alpha",
            )


if __name__ == "__main__":
    unittest.main()
