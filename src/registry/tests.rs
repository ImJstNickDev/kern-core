use super::*;

#[test]
fn path_validation_rejects_ambiguous_names_and_metadata() {
    for path in [
        "/tmp/file",
        "a/./b",
        "../bin",
        "lib//file",
        ".git/config",
        "x\\name",
        "x\ny",
    ] {
        assert!(safe_path(path).is_err(), "{path:?}");
    }
    assert!(safe_path("assets/icons α/file.txt").is_ok());
}

#[test]
fn manifest_schema_and_default_command_must_be_valid() {
    let body = "schema=1\n[package]\nname='a'\nversion='1.0.0'\ndescription='a'\n[compatibility]\nkern='>=0.1.0'\nruntime_api=1\nos=['linux']\narchitectures=['any']\n[runtime]\ndefault_command='a'\n[[commands]]\nname='a'\nentrypoint='bin/a'\n";
    assert!(parse_manifest(body.as_bytes()).is_ok());
    assert!(
        parse_manifest(body.replace("schema=1", "schema=55").as_bytes())
            .unwrap_err()
            .to_string()
            .contains("SCHEMA_UNSUPPORTED")
    );
    assert!(
        parse_manifest(
            body.replace("default_command='a'", "default_command='b'")
                .as_bytes()
        )
        .is_err()
    );
    assert!(parse_manifest(body.replace("bin/a", "../a").as_bytes()).is_err());
}

#[test]
fn public_origin_rejects_embedded_credentials() {
    assert!(transport::Source::new("https://token@github.com/x/y", "public", None).is_err());
    assert!(
        transport::Source::new("https://git.example.org/group/team.git", "public", None).is_ok()
    );
}

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

const REG_ID: &str = "de2a34f0-1411-43f9-be5b-529376aa5152";
fn git(wd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(wd)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{:?}: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}
fn manifest(name: &str, v: &str) -> String {
    format!(
        "schema=1\n[package]\nname='{name}'\nversion='{v}'\ndescription='test'\n[compatibility]\nkern='>=0.1.0'\nruntime_api=1\nos=['linux']\narchitectures=['any']\n[runtime]\ndefault_command='{name}'\n[[commands]]\nname='{name}'\nentrypoint='bin/run'\n"
    )
}
fn index(name: &str) -> String {
    format!(
        "schema=1\n[package]\nname='{name}'\npath='packages/{name}'\ndescription='test'\n[tracking]\ndefault='branch'\nbranches=['main','edge']\ndefault_branch='main'\n"
    )
}
fn commit(wd: &Path) {
    git(wd, &["add", "-A"]);
    git(wd, &["commit", "-m", "fixture"]);
}
fn create_fixture(wd: &Path, uuid: &str, hash: &str) -> PathBuf {
    fs::create_dir_all(wd).unwrap();
    git(
        wd,
        &[
            "init",
            "--quiet",
            "--template=",
            "--initial-branch=main",
            &format!("--object-format={hash}"),
        ],
    );
    fs::create_dir(wd.join("index")).unwrap();
    fs::write(
        wd.join("registry.toml"),
        format!("schema=1\n[registry]\nid='{uuid}'\nname='Fixture'\n[index]\npath='index'\n"),
    )
    .unwrap();
    for name in ["a", "b"] {
        let p = wd.join("packages").join(name);
        fs::create_dir_all(p.join("bin")).unwrap();
        fs::write(p.join("package.toml"), manifest(name, "1.0.0")).unwrap();
        fs::write(p.join("bin/run"), "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(p.join("bin/run"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(wd.join("index").join(format!("{name}.toml")), index(name)).unwrap();
    }
    commit(wd);
    git(wd, &["branch", "edge"]);
    wd.into()
}
fn context(dir: &Path) -> Context {
    let ctx = Context {
        db: Connection::open_in_memory().unwrap(),
        cache: dir.join("cache"),
        state: dir.join("state"),
        data: dir.join("data"),
        config: dir.join("config"),
        bin: dir.join("bin"),
    };
    for d in [&ctx.cache, &ctx.state, &ctx.data, &ctx.config] {
        crate::private_dir(d).unwrap();
    }
    init(&ctx.db).unwrap();
    ctx
}
fn add(ctx: &Context, alias: &str, src: &Path) -> Result<Value> {
    let p = plan(
        ctx,
        "repositories.add",
        &json!({"alias":alias,"url":src,"auth":"local","trust":true}),
    )?;
    call(ctx, "repositories.add", &p)
}
#[test]
fn git_sha256_snapshots_isolate_packages_and_read_only_committed_content() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    let source = create_fixture(&temp.path().join("source"), REG_ID, "sha256");
    fs::write(source.join("packages/a/bin/run"), "uncommitted\n").unwrap();
    add(&ctx, "local", &source).unwrap();
    let before = resolve(&ctx, "a", &json!({})).unwrap();
    assert_eq!(before.tree.len(), 64);
    let b_before = resolve(&ctx, "b", &json!({})).unwrap();
    let staged = tempfile::tempdir_in(temp.path()).unwrap();
    materialize(&ctx, &before, staged.path(), true).unwrap();
    assert_eq!(
        fs::read_to_string(staged.path().join("bin/run")).unwrap(),
        "#!/bin/sh\nexit 0\n"
    );
    commit(&source);
    refresh(&ctx, "local").unwrap();
    let a = resolve(&ctx, "a", &json!({})).unwrap();
    let b = resolve(&ctx, "b", &json!({})).unwrap();
    assert_ne!(a.tree, before.tree);
    assert_eq!(b.tree, b_before.tree);
    assert!(is_ancestor(&ctx, REG_ID, &before.commit, &b.commit).unwrap());
    assert_eq!(a.version, before.version);
    git(&source, &["branch", "-D", "edge"]);
    refresh(&ctx, "local").unwrap();
    assert!(
        resolve(&ctx, "a", &json!({"branch":"edge"}))
            .unwrap_err()
            .to_string()
            .contains("BRANCH_MISSING")
    );
}
#[test]
fn source_tombstone_blocks_uuid_rebinding_and_preserves_stale_catalog() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    let source = create_fixture(&temp.path().join("source"), REG_ID, "sha1");
    add(&ctx, "one", &source).unwrap();
    call(
        &ctx,
        "repositories.rename",
        &json!({"alias":"one","new_alias":"renamed"}),
    )
    .unwrap();
    assert_eq!(alias(&ctx, REG_ID).unwrap(), "renamed");
    let old = resolve(&ctx, "renamed/a", &json!({})).unwrap();
    fs::write(source.join("index/a.toml"), "bad = true").unwrap();
    commit(&source);
    assert!(refresh(&ctx, "renamed").is_err());
    assert!(resolve(&ctx, "a", &json!({})).is_err());
    assert_eq!(
        resolve(&ctx, "a", &json!({"offline":true})).unwrap().tree,
        old.tree
    );
    call(&ctx, "repositories.remove", &json!({"alias":"renamed"})).unwrap();
    let other = create_fixture(&temp.path().join("other"), REG_ID, "sha1");
    assert!(
        add(&ctx, "another", &other)
            .unwrap_err()
            .to_string()
            .contains("REGISTRY_ID_CONFLICT")
    );
    git(&source, &["revert", "--no-edit", "HEAD"]);
    assert!(add(&ctx, "new", &source).is_ok());
}
fn release(v: &str, oid: &str) -> String {
    format!(
        "\n[[releases]]\nversion='{v}'\ntag='a/v{v}'\ncommit='{oid}'\npath='packages/a'\ngit_source=true\nkern='>=0.1.0'\nruntime_api=1\nplatforms=['any-linux']\n"
    )
}
#[test]
fn release_selector_orders_semver_and_ledger_rejects_moved_annotated_tag() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    let source = create_fixture(&temp.path().join("source"), REG_ID, "sha1");
    let mut idx = index("a");
    for v in ["1.9.0", "1.10.0"] {
        fs::write(source.join("packages/a/package.toml"), manifest("a", v)).unwrap();
        commit(&source);
        let id = git(&source, &["rev-parse", "HEAD"]);
        git(
            &source,
            &["tag", "-a", &format!("a/v{v}"), "-m", "original"],
        );
        idx += &release(v, &id);
    }
    fs::write(source.join("index/a.toml"), idx).unwrap();
    commit(&source);
    add(&ctx, "test", &source).unwrap();
    let c = resolve(&ctx, "a", &json!({"release":true})).unwrap();
    assert_eq!(c.version, "1.10.0");
    assert_ne!(c.raw_tag.as_deref(), Some(c.commit.as_str()));
    assert_eq!(
        resolve(&ctx, "a", &json!({"version":"1.9.0"}))
            .unwrap()
            .version,
        "1.9.0"
    );
    git(
        &source,
        &["tag", "-fa", "a/v1.10.0", &c.commit, "-m", "replacement"],
    );
    assert!(
        refresh(&ctx, "test")
            .unwrap_err()
            .to_string()
            .contains("IMMUTABLE_RELEASE_CHANGED")
    );
}
#[test]
fn add_rejects_uuid_reserved_for_dev_snapshots() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    let source = create_fixture(
        &temp.path().join("source"),
        "00000000-0000-4000-8000-000000000001",
        "sha1",
    );
    assert!(add(&ctx, "test", &source).is_err());
}

#[test]
fn simulated_public_ssh_gh_and_hybrid_asset_providers() {
    const CHILD: &str = "KERN_ISOLATED_TRANSPORT_FIXTURE";
    let Some(root) = std::env::var_os(CHILD) else {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let source = create_fixture(&root.join("source"), REG_ID, "sha1");
        let archive = root.join("a.tar.gz");
        crate::payload::pack(&source.join("packages/a"), &archive).unwrap();
        let id = git(&source, &["rev-parse", "HEAD"]);
        git(&source, &["tag", "a/v1.0.0"]);
        let bytes = fs::read(&archive).unwrap();
        use sha2::{Digest, Sha256};
        let record = format!(
            "{}{}\n[[releases.artifacts]]\nplatform='any-linux'\nprovider='github-release'\nasset='a.tar.gz'\nsha256='{}'\nsize={}\n",
            index("a"),
            release("1.0.0", &id),
            hex::encode(Sha256::digest(&bytes)),
            bytes.len()
        );
        fs::write(source.join("index/a.toml"), record).unwrap();
        commit(&source);
        let bin = root.join("tools");
        fs::create_dir(&bin).unwrap();
        let helper = |name: &str, body: &str| {
            let p = bin.join(name);
            fs::write(&p, body).unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
        };
        let real_git = Command::new("git").arg("--exec-path").output().unwrap();
        let git_path =
            PathBuf::from(String::from_utf8(real_git.stdout).unwrap().trim()).join("git");
        assert!(git_path.is_file());
        fs::write(root.join("real_git"), git_path.to_str().unwrap()).unwrap();
        helper(
            "git",
            r#"#!/usr/bin/env python3
import os, sys
from pathlib import Path
root = Path(__file__).resolve().parent.parent
args = sys.argv[1:]
for i, a in enumerate(args):
    if a.startswith('https://'):
        if a == 'https://github.com/owner/source.git':
            assert 'credential.https://github.com.helper=!gh auth git-credential' in args
            assert os.environ.get('GH_TOKEN') == 'fixture-only'
        else:
            assert a == 'https://example.invalid/group/source.git'
            assert 'GH_TOKEN' not in os.environ
        assert os.environ['GIT_ALLOW_PROTOCOL'] == 'https'
        assert 'http.followRedirects=false' in args
        os.environ['GIT_ALLOW_PROTOCOL'] = 'file'
        args[i] = str(root / 'source')
real = (root / 'real_git').read_text()
os.execv(real, [real, *args])
"#,
        );
        helper(
            "ssh",
            r#"#!/usr/bin/env python3
import os, sys
from pathlib import Path
root=Path(__file__).resolve().parent.parent
assert 'BatchMode=yes' in sys.argv and 'StrictHostKeyChecking=yes' in sys.argv
assert 'GH_TOKEN' not in os.environ
if '-G' in sys.argv: sys.exit(0)
assert sys.argv[-2:] == ['git@github.com', "git-upload-pack 'owner/source.git'"], sys.argv
real=(root/'real_git').read_text()
os.execv(real,[real,'upload-pack',str(root/'source')])
"#,
        );
        helper(
            "gh",
            r#"#!/usr/bin/env python3
import sys
from pathlib import Path
root=Path(__file__).resolve().parent.parent
if (root/'revoked').exists():sys.exit(1)
if sys.argv[1:] == ['api','--hostname','github.com','user','--jq','.login']:
    print((root/'account').read_text());sys.exit(0)
assert sys.argv[1:] == ['release','download','a/v1.0.0','--repo','github.com/owner/source','--pattern','a.tar.gz','--output','-']
sys.stdout.buffer.write((root/'a.tar.gz').read_bytes())
"#,
        );
        let mut path = vec![bin];
        path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        let isolated_home = root.join("home");
        fs::create_dir(&isolated_home).unwrap();
        fs::write(root.join("account"), "fixture-user").unwrap();
        let out = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "registry::tests::simulated_public_ssh_gh_and_hybrid_asset_providers",
                "--nocapture",
            ])
            .env_clear()
            .env("PATH", std::env::join_paths(path).unwrap())
            .env("HOME", isolated_home)
            .env("GH_TOKEN", "fixture-only")
            .env(CHILD, root)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    };
    let root = PathBuf::from(root);
    for (auth, url, asset, group) in [
        (
            "public",
            "https://example.invalid/group/source.git",
            None,
            "public",
        ),
        ("ssh", "git@github.com:owner/source.git", None, "ssh"),
        ("gh", "https://github.com/owner/source.git", None, "gh"),
        (
            "ssh",
            "git@github.com:owner/source.git",
            Some("gh"),
            "hybrid",
        ),
    ] {
        let ctx = context(&root.join(group));
        let mut p = json!({"alias":"test","auth":auth,"asset_auth":asset,"url":url,"trust":true});
        p = plan(&ctx, "repositories.add", &p).unwrap();
        call(&ctx, "repositories.add", &p).unwrap();
        let git_release = resolve(&ctx, "a", &json!({"release":true})).unwrap();
        let tree = tempfile::tempdir_in(&root).unwrap();
        materialize(&ctx, &git_release, tree.path(), false).unwrap();
        let a = resolve(
            &ctx,
            "a",
            &json!({"release":true,"distribution":"artifact"}),
        )
        .unwrap();
        let stage = tempfile::tempdir_in(&root).unwrap();
        if group == "public" || group == "ssh" {
            assert!(
                materialize(&ctx, &a, stage.path(), false)
                    .unwrap_err()
                    .to_string()
                    .contains("AUTH_REQUIRED")
            );
            continue;
        }
        materialize(&ctx, &a, stage.path(), false).unwrap();
        assert!(stage.path().join("bin/run").is_file());
        let offline = tempfile::tempdir_in(&root).unwrap();
        fs::write(root.join("revoked"), "").unwrap();
        materialize(&ctx, &a, offline.path(), true).unwrap();
        let a_file = ctx
            .cache
            .join("artifacts")
            .join(format!("{}.tar.gz", a.artifact.as_ref().unwrap().sha256));
        fs::remove_file(a_file).unwrap();
        let stage = tempfile::tempdir_in(&root).unwrap();
        assert!(
            materialize(&ctx, &a, stage.path(), false)
                .unwrap_err()
                .to_string()
                .contains("AUTH_FAILED")
        );
        if group == "hybrid" {
            refresh(&ctx, "test")
                .expect("SSH catalog access must remain independent from GitHub asset credentials");
        } else {
            assert!(refresh(&ctx, "test").is_err());
        }
        fs::remove_file(root.join("revoked")).unwrap();
        refresh(&ctx, "test").unwrap();
        fs::write(root.join("account"), "different-user").unwrap();
        assert!(
            materialize(&ctx, &a, stage.path(), false)
                .unwrap_err()
                .to_string()
                .contains("AUTH_REQUIRED")
        );
        fs::write(root.join("account"), "fixture-user").unwrap();
    }
}

#[test]
fn package_info_exposes_cached_safe_readme_and_manifest() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    let source = create_fixture(&temp.path().join("source"), REG_ID, "sha1");
    fs::write(source.join("packages/a/README.md"), "Alpha\n\x1b[0m\r").unwrap();
    commit(&source);
    add(&ctx, "lab", &source).unwrap();
    let info = call(&ctx, "packages.info", &json!({"id":"lab/a"})).unwrap();
    assert_eq!(info["manifest"]["runtime"]["default_command"], "a");
    let readme = info["readme"].as_str().unwrap();
    assert!(readme.contains("Alpha\n") && !readme.contains(['\x1b', '\r']));
    assert_eq!(
        call(&ctx, "packages.search", &json!({"query":"lab"})).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn gc_cache_preserves_published_assets_foreign_files_and_pending_plans() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    crate::transactions::init(&ctx.db).unwrap();
    let source = create_fixture(&temp.path().join("source"), REG_ID, "sha1");
    let id = git(&source, &["rev-parse", "HEAD"]);
    git(&source, &["tag", "a/v1.0.0"]);
    let content = b"cached release archive";
    use sha2::{Digest, Sha256};
    let hash = hex::encode(Sha256::digest(content));
    let record = format!(
        "{}{}\n[[releases.artifacts]]\nplatform='any-linux'\nprovider='github-release'\nasset='a.tar.gz'\nsha256='{hash}'\nsize={}\n",
        index("a"),
        release("1.0.0", &id),
        content.len()
    );
    fs::write(source.join("index/a.toml"), record).unwrap();
    commit(&source);
    add(&ctx, "test", &source).unwrap();
    let dir = ctx.cache.join("artifacts");
    crate::private_dir(&dir).unwrap();
    let artifact = dir.join(format!("{hash}.tar.gz"));
    fs::write(&artifact, content).unwrap();
    fs::set_permissions(&artifact, fs::Permissions::from_mode(0o600)).unwrap();
    let foreign = dir.join("notes.txt");
    fs::write(&foreign, "keep").unwrap();
    assert!(gc_cache(&ctx, false).unwrap().is_empty());
    let c = resolve(
        &ctx,
        "a",
        &json!({"release":true,"distribution":"artifact"}),
    )
    .unwrap();
    ctx.db
        .execute(
            "INSERT INTO plans VALUES('test','packages.install',?,'[]',0,?)",
            params![json!({"_target":c}).to_string(), now() + 600],
        )
        .unwrap();
    call(&ctx, "repositories.remove", &json!({"alias":"test"})).unwrap();
    assert!(gc_cache(&ctx, false).unwrap().is_empty());
    ctx.db.execute("DELETE FROM plans", []).unwrap();
    let dry = gc_cache(&ctx, true).unwrap();
    assert_eq!(dry.len(), 2);
    assert!(artifact.is_file());
    assert!(ctx.cache.join("git").join(REG_ID).exists());
    assert_eq!(gc_cache(&ctx, false).unwrap().len(), 2);
    assert!(!artifact.exists());
    assert!(!ctx.cache.join("git").join(REG_ID).exists());
    assert!(foreign.is_file());
}

#[test]
fn unpublished_release_does_not_permit_retargeting_a_previously_observed_tag() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    let source = create_fixture(&temp.path().join("source"), REG_ID, "sha1");
    let id = git(&source, &["rev-parse", "HEAD"]);
    git(&source, &["tag", "a/v1.0.0"]);
    fs::write(
        source.join("index/a.toml"),
        index("a") + &release("1.0.0", &id),
    )
    .unwrap();
    commit(&source);
    add(&ctx, "test", &source).unwrap();
    fs::write(source.join("index/a.toml"), index("a")).unwrap();
    commit(&source);
    git(&source, &["tag", "-f", "a/v1.0.0"]);
    assert!(
        refresh(&ctx, "test")
            .unwrap_err()
            .to_string()
            .contains("IMMUTABLE_RELEASE_CHANGED")
    );
}

#[test]
fn local_fetch_ignores_executable_config_in_source_repository() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    let source = create_fixture(&temp.path().join("source"), REG_ID, "sha1");
    // If honored, the benign failing command would prevent a successful transfer.
    git(
        &source,
        &["config", "--local", "uploadpack.packObjectsHook", "false"],
    );
    add(&ctx, "test", &source).unwrap();
    let c = resolve(&ctx, "test/a", &json!({})).unwrap();
    assert_eq!(c.version, "1.0.0");
}

#[test]
fn cached_queries_and_collection_reject_replaced_manager_ancestors() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path());
    crate::transactions::init(&ctx.db).unwrap();
    let source = create_fixture(&temp.path().join("source"), REG_ID, "sha1");
    add(&ctx, "test", &source).unwrap();
    let copy = temp.path().join("moved");
    fs::rename(&ctx.cache, &copy).unwrap();
    std::os::unix::fs::symlink(&copy, &ctx.cache).unwrap();
    assert!(
        resolve(&ctx, "a", &json!({}))
            .unwrap_err()
            .to_string()
            .contains("INTEGRITY_ERROR")
    );
    assert!(gc_cache(&ctx, false).is_err());
    assert!(copy.join("git").join(REG_ID).is_dir());
}

#[test]
fn git_materialization_keeps_the_open_staging_root_for_nested_files() {
    // A caller can move the staging directory while retaining its directory handle.
    // The writer must continue to create ordinary descendants of that same inode.
    let temp = tempfile::tempdir().unwrap();
    let original = temp.path().join("stage");
    let moved = temp.path().join("moved");
    fs::create_dir(&original).unwrap();
    let stage = crate::payload::StagingRoot::open(&original).unwrap();
    fs::rename(&original, &moved).unwrap();
    fs::create_dir(&original).unwrap();
    use std::io::Write;
    stage
        .file("ordinary/nested/file", false)
        .unwrap()
        .write_all(b"sample")
        .unwrap();
    assert_eq!(
        fs::read(moved.join("ordinary/nested/file")).unwrap(),
        b"sample"
    );
    assert_eq!(fs::read_dir(original).unwrap().count(), 0);
}

#[test]
fn pages_are_bounded_and_invalid_args_fail_even_for_empty_results() {
    assert!(page(vec![], &json!({"limit":0})).is_err());
    assert!(page(vec![], &json!({"limit":1001})).is_err());
    assert!(page(vec![], &json!({"cursor":"-1"})).is_err());
    let end = page(
        vec![json!("only")],
        &json!({"cursor":"999999999999999999999999999999999999999"}),
    )
    .unwrap();
    assert_eq!(end, json!({"items":[],"next_cursor":null}));
    let first = page((0..101).map(|n| json!(n)).collect(), &json!({})).unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(), 100);
    assert_eq!(first["next_cursor"], "100");
}
