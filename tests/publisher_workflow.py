"""Local publishing and installation against real Git objects and offline release assets."""

import hashlib
import io
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import unittest
from contextlib import closing
from pathlib import Path

BINARY = str(Path(sys.argv.pop(1)).resolve())


class Publisher(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.repo = self.root / "source"
        self.env = dict(
            os.environ,
            HOME=temp.name,
            GIT_CONFIG_GLOBAL="/dev/null",
            GIT_CONFIG_NOSYSTEM="1",
            GIT_AUTHOR_NAME="Fixture",
            GIT_COMMITTER_NAME="Fixture",
            GIT_AUTHOR_EMAIL="test@example.invalid",
            GIT_COMMITTER_EMAIL="test@example.invalid",
            KERN_BIN_DIR=str(self.root / "bin"),
        )
        for key in ("CACHE", "STATE", "CONFIG", "DATA"):
            self.env["XDG_" + key + "_HOME"] = str(self.root / key.lower())
        self.repo.mkdir()
        self.git("init", "--template=", "-qb", "main")
        self.cli("dev", "repo", "init", self.repo)
        self.pkg = self.repo / "packages" / "tool"
        self.cli("dev", "init", "tool", "--path", self.pkg)
        self.index = self.repo / "index" / "tool.toml"
        self.exe = self.pkg / "bin" / "tool"

    def git(self, *args):
        return subprocess.check_output(
            ["git", "-C", self.repo, *args], env=self.env, text=True, stderr=subprocess.PIPE
        ).strip()

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-qm", "fixture")
        return self.git("rev-parse", "HEAD")

    def cli(self, *args, error=None):
        output = subprocess.run(
            [BINARY, "--json", *args],
            check=False,
            cwd=self.root,
            env=self.env,
            text=True,
            capture_output=True,
        )
        self.assertTrue(output.stdout, (args, output.stderr))
        v = json.loads(output.stdout)
        if error:
            self.assertFalse(v["ok"], (args, v))
            self.assertEqual(v["error"]["code"], error, (args, v))
            return
        self.assertTrue(v["ok"], (args, v))
        result = v["result"]
        return result.get("result", result)

    def publish(self, version="0.1.0"):
        tag = "tool/v" + version
        self.commit()
        self.git("tag", tag)
        self.cli("dev", "repo", "index", self.pkg, "--tag", tag)

    def add_repo(self):
        self.commit()
        self.cli("repo", "add", "lab", self.repo, "--auth", "local", "--trust", "--yes")

    def asset(self, archive, platform):
        data = archive.read_bytes()
        digest = hashlib.sha256(data).hexdigest()
        cache = self.root / "cache" / "kern" / "artifacts"
        cache.mkdir(mode=0o700, parents=True, exist_ok=True)
        shutil.copyfile(archive, cache / (digest + ".tar.gz"))
        return f'''
[[releases.artifacts]]
platform = "{platform}"
provider = "github-release"
asset = "{archive.name}"
sha256 = "{digest}"
size = {len(data)}
'''

    def current(self):
        return self.cli("info", "lab/tool")["revision"]

    def test_repeat_index_preserves_existing_artifacts_and_versions(self):
        self.publish()
        original = self.index.read_bytes()
        self.cli("dev", "repo", "index", self.pkg, "--tag", "tool/v0.1.0")
        self.assertEqual(self.index.read_bytes(), original)
        archive = self.root / "tool.tar.gz"
        self.cli("dev", "pack", self.pkg, "--output", archive)
        with self.index.open("a") as f:
            f.write(self.asset(archive, "any-linux"))
        first = tomllib.loads(self.index.read_text())["releases"][0]
        manifest = self.pkg / "package.toml"
        manifest.write_text(manifest.read_text().replace('version = "0.1.0"', 'version = "0.2.0"'))
        self.publish("0.2.0")
        parsed = tomllib.loads(self.index.read_text())
        self.assertEqual(parsed["releases"][0], first)
        self.assertEqual(parsed["releases"][1]["tag"], "tool/v0.2.0")
        self.assertNotIn("default_branch", parsed["tracking"])

    def test_index_rejects_broken_historical_git_payload(self):
        self.exe.chmod(0o644)
        self.commit()
        self.git("tag", "tool/v0.1.0")
        self.exe.chmod(0o755)
        self.cli("dev", "repo", "index", self.pkg, "--tag", "tool/v0.1.0", error="INTEGRITY_ERROR")
        self.assertFalse(self.index.exists())

    def test_validate_rejects_broken_tag_even_after_worktree_repair(self):
        self.publish()
        old = self.git("rev-parse", "HEAD")
        self.exe.chmod(0o644)
        broken = self.commit()
        self.git("tag", "-f", "tool/v0.1.0")
        self.index.write_text(self.index.read_text().replace(old, broken))
        self.exe.chmod(0o755)
        self.cli("dev", "repo", "validate", self.repo, error="INTEGRITY_ERROR")

    def test_asset_only_tag_requires_provenance_and_reports_local_evidence(self):
        self.publish()
        archive = self.root / "tool.tar.gz"
        self.cli("dev", "pack", self.pkg, "--output", archive)
        old = self.git("rev-parse", "HEAD")
        shutil.rmtree(self.pkg)
        source_only = self.commit()
        self.git("tag", "-f", "tool/v0.1.0")
        self.index.write_text(
            self.index.read_text()
            .replace(old, source_only)
            .replace("git_source = true", "git_source = false")
            + self.asset(archive, "any-linux")
        )
        cached = self.cli("dev", "repo", "index", self.pkg, "--tag", "tool/v0.1.0")
        self.assertEqual(cached["verified_assets"][0]["asset"], archive.name)
        cache = self.root / "cache" / "kern" / "artifacts"
        shutil.rmtree(cache)
        report = self.cli("dev", "repo", "validate", self.repo)
        self.assertEqual(report["verified_tags"], 1)
        self.assertEqual(report["unchecked_assets"][0]["asset"], archive.name)
        report = self.cli("dev", "repo", "validate", self.repo, "--asset-dir", self.root)
        self.assertTrue(report["assets_checked"])
        self.assertEqual(report["verified_assets"][0]["platform"], "any-linux")
        self.assertEqual(report["unchecked_assets"], [])
        archive.write_bytes(b"ordinary changed fixture")
        self.cli(
            "dev", "repo", "validate", self.repo, "--asset-dir", self.root, error="INTEGRITY_ERROR"
        )
        self.git("tag", "-d", "tool/v0.1.0")
        self.cli("dev", "repo", "validate", self.repo, error="CATALOG_INVALID")
        exported = self.root / "export"
        shutil.copytree(self.repo, exported, ignore=shutil.ignore_patterns(".git"))
        report = self.cli("dev", "repo", "validate", exported)
        self.assertFalse(report["git_available"])
        self.assertEqual(report["unchecked_tags"][0]["tag"], "tool/v0.1.0")

    def test_pack_reports_archive_and_installed_payload_digests(self):
        self.publish()
        archive = self.root / "tool.tar.gz"
        pack = self.cli("dev", "pack", self.pkg, "--output", archive)
        self.index.write_text(self.index.read_text() + self.asset(archive, "any-linux"))
        self.add_repo()
        self.cli("install", "lab/tool", "--distribution", "artifact", "--offline", "--yes")
        with closing(sqlite3.connect(self.root / "data" / "kern" / "kern.db")) as db:
            installed = json.loads(db.execute("SELECT active FROM e_install").fetchone()[0])
        self.assertEqual(pack.get("payload_sha256_v1"), installed["digest"])
        self.assertEqual(pack["sha256"], hashlib.sha256(archive.read_bytes()).hexdigest())
        self.assertEqual(pack["size"], archive.stat().st_size)
        self.assertTrue(self.cli("doctor", "lab/tool")["healthy"])

    def test_pack_and_install_enforce_same_compressed_limit(self):
        self.publish()
        archive = self.root / "tool.tar.gz"
        self.cli("dev", "pack", self.pkg, "--output", archive)
        self.index.write_text(self.index.read_text() + self.asset(archive, "any-linux"))
        self.add_repo()
        self.cli("install", "lab/tool", "--distribution", "git", "--yes")
        installed = self.current()
        config = self.root / "config" / "kern" / "config.toml"
        config.write_text(f"[limits]\nmax_artifact_bytes={archive.stat().st_size - 1}\n")
        out = self.root / "too-big.tar.gz"
        self.cli(
            "track",
            "lab/tool",
            "--version",
            "0.1.0",
            "--distribution",
            "artifact",
            "--offline",
            "--yes",
            error="INTEGRITY_ERROR",
        )
        self.assertEqual(installed, self.current())
        self.cli("dev", "pack", self.pkg, "--output", out, error="INTEGRITY_ERROR")
        self.assertFalse(out.exists())
        config.write_text(f"[limits]\nmax_artifact_bytes={archive.stat().st_size}\n")
        self.cli("dev", "pack", self.pkg, "--output", out)
        self.cli(
            "track",
            "lab/tool",
            "--version",
            "0.1.0",
            "--distribution",
            "artifact",
            "--offline",
            "--yes",
        )

    def test_append_second_architecture_keeps_first_offline_archive_installable(self):
        self.publish()
        host = os.uname().machine
        other = "aarch64" if host == "x86_64" else "x86_64"
        mf = self.pkg / "package.toml"
        generic = mf.read_text()
        mf.write_text(generic.replace('["any"]', f'["{host}"]'))
        archive = self.root / "host.tar.gz"
        self.cli("dev", "pack", self.pkg, "--output", archive)
        self.index.write_text(
            self.index.read_text()
            .replace("git_source = true", "git_source = false")
            .replace('"any-linux"', f'"linux-{host}"')
            + self.asset(archive, "linux-" + host)
        )
        self.add_repo()
        self.cli("install", "lab/tool", "--distribution", "artifact", "--offline", "--yes")
        rev = self.current()
        mf.write_text(generic.replace('["any"]', f'["{other}"]'))
        other_archive = self.root / "other.tar.gz"
        self.cli("dev", "pack", self.pkg, "--output", other_archive)
        self.index.write_text(
            self.index.read_text().replace(
                f'platforms = ["linux-{host}"]', f'platforms = ["linux-{host}", "linux-{other}"]'
            )
            + self.asset(other_archive, "linux-" + other)
        )
        self.commit()
        self.cli("repo", "refresh", "lab", "--yes")
        self.cli("uninstall", "lab/tool", "--yes")
        self.cli("install", "lab/tool", "--distribution", "artifact", "--offline", "--yes")
        self.assertEqual(self.current(), rev)

    def test_wrong_host_archive_is_rejected_by_publisher_and_installer(self):
        self.publish()
        host = os.uname().machine
        other = "aarch64" if host == "x86_64" else "x86_64"
        mf = self.pkg / "package.toml"
        mf.write_text(mf.read_text().replace('["any"]', f'["{other}"]'))
        archive = self.root / "mistargeted.tar.gz"
        self.cli("dev", "pack", self.pkg, "--output", archive)
        self.index.write_text(self.index.read_text() + self.asset(archive, "linux-" + host))
        self.cli("dev", "repo", "validate", self.repo, error="INTEGRITY_ERROR")
        self.add_repo()
        self.cli("install", "lab/tool", "--distribution", "git", "--yes")
        rev = self.current()
        self.cli(
            "track",
            "lab/tool",
            "--version",
            "0.1.0",
            "--distribution",
            "artifact",
            "--offline",
            "--yes",
            error="INCOMPATIBLE",
        )
        self.assertEqual(self.current(), rev)

    def verify_import_rejection(self, revision, args, expected):
        self.cli(*args, error=expected)
        self.assertEqual(self.current(), revision)
        self.assertTrue(self.cli("doctor", "lab/tool")["healthy"])
        self.assertEqual((self.root / "personal.txt").read_bytes(), b"private fixture")

    def test_git_import_limits_and_modes_keep_active_installation(self):
        self.publish()
        self.index.write_text(
            self.index.read_text().replace("branches = []", 'branches = ["main"]')
        )
        self.add_repo()
        self.cli("install", "lab/tool", "--branch", "main", "--yes")
        rev = self.current()
        (self.root / "personal.txt").write_bytes(b"private fixture")
        config = self.root / "config" / "kern" / "config.toml"
        fixture = self.pkg / "fixture"
        for case in ("files", "bytes", "name", "link", "gitlink", "length"):
            with self.subTest(case=case):
                (self.pkg / "generation").write_text(case)
                config.write_text(
                    "[limits]\n"
                    + {
                        "files": "max_package_files=2",
                        "bytes": "max_payload_bytes=1024",
                    }.get(case, "")
                    + "\n"
                )
                if case == "bytes":
                    (self.pkg / "generation").write_bytes(b"x" * 8192)
                if case == "name":
                    (self.pkg / "notes:fixture").write_text("ordinary file")
                if case == "link":
                    fixture.symlink_to("generation")
                if case == "gitlink":
                    # Use a normal, empty nested Git repository with a single commit.
                    fixture.mkdir()
                    self.git("-C", str(fixture), "init", "--template=", "-qb", "main")
                    self.git("-C", str(fixture), "commit", "--allow-empty", "-qm", "nested")
                self.commit()
                if case == "length":
                    blob = self.git("rev-parse", "HEAD:packages/tool/generation")
                    long_name = "packages/tool/" + "a" * 256
                    self.git("update-index", "--add", "--cacheinfo", "100644", blob, long_name)
                    self.git("commit", "-qm", "ordinary long component in Git object")
                self.cli("repo", "refresh", "lab", "--yes")
                self.verify_import_rejection(
                    rev,
                    ("update", "lab/tool", "--offline", "--yes"),
                    "CATALOG_INVALID" if case in ("name", "length") else "INTEGRITY_ERROR",
                )
                if case == "gitlink":
                    self.git("rm", "--cached", "packages/tool/fixture")
                    shutil.rmtree(fixture)
                if case == "name":
                    (self.pkg / "notes:fixture").unlink()
                if case == "link":
                    fixture.unlink()

    def test_archive_import_limits_and_types_keep_active_installation(self):
        self.publish()
        self.add_repo()
        self.cli("install", "lab/tool", "--distribution", "git", "--yes")
        rev = self.current()
        (self.root / "personal.txt").write_bytes(b"private fixture")
        config = self.root / "config" / "kern" / "config.toml"
        original_manifest = (self.pkg / "package.toml").read_text()
        cases = (
            "bytes",
            "files",
            "name",
            "length",
            "dot",
            "symlink",
            "hardlink",
            "fifo",
            "mode",
            "duplicate",
            "conflict",
        )
        for idx, case in enumerate(cases, 1):
            with self.subTest(case=case):
                version = f"0.2.{idx}"
                tag = "tool/v" + version
                archive = self.root / (case + ".tar.gz")
                with tarfile.open(archive, "w:gz", format=tarfile.GNU_FORMAT) as tar:

                    def append(name, data, kind=tarfile.REGTYPE, mode=0o644):
                        item = tarfile.TarInfo(name)
                        item.type, item.mode, item.size = kind, mode, len(data)
                        if kind in (tarfile.SYMTYPE, tarfile.LNKTYPE):
                            item.linkname = "bin/tool"
                        tar.addfile(item, io.BytesIO(data))

                    append(
                        "package.toml",
                        original_manifest.replace(
                            'version = "0.1.0"', f'version = "{version}"'
                        ).encode(),
                    )
                    append("bin/tool", self.exe.read_bytes(), mode=0o755)
                    kind = {
                        "symlink": tarfile.SYMTYPE,
                        "hardlink": tarfile.LNKTYPE,
                        "fifo": tarfile.FIFOTYPE,
                    }.get(case, tarfile.REGTYPE)
                    name = {
                        "duplicate": "bin/tool",
                        "name": "ordinary:note",
                        "length": "a" * 256,
                        "dot": "./note",
                        "conflict": "bin/tool/extra",
                    }.get(case, "note")
                    append(
                        name,
                        b"x" * 8192 if case == "bytes" else b"",
                        kind,
                        0o4755 if case == "mode" else 0o644,
                    )
                config.write_text(
                    "[limits]\n"
                    + {
                        "files": "max_package_files=2",
                        "bytes": "max_payload_bytes=1024",
                    }.get(case, "")
                    + "\n"
                )
                oid = self.git("rev-parse", "HEAD")
                self.git("tag", tag)
                with self.index.open("a") as f:
                    f.write(
                        f'\n[[releases]]\nversion="{version}"\ntag="{tag}"\ncommit="{oid}"\n'
                        'path="packages/tool"\ngit_source=false\nkern=">=0.1.0, <2.0.0"\n'
                        'runtime_api=1\nplatforms=["any-linux"]\n'
                        + self.asset(archive, "any-linux")
                    )
                self.commit()
                self.cli("repo", "refresh", "lab", "--yes")
                self.verify_import_rejection(
                    rev,
                    (
                        "track",
                        "lab/tool",
                        "--version",
                        version,
                        "--distribution",
                        "artifact",
                        "--offline",
                        "--yes",
                    ),
                    "CATALOG_INVALID" if case in ("name", "dot", "length") else "INTEGRITY_ERROR",
                )


if __name__ == "__main__":
    unittest.main()
