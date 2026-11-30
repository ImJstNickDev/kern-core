//! Publisher commands operate only on explicitly supplied working trees.
use crate::{Context, Result, engine, payload, registry};
use anyhow::{Context as _, bail, ensure};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        process::ExitStatusExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use uuid::Uuid;

const DEV: &str = "00000000-0000-4000-8000-000000000001";
fn field<'a>(p: &'a Value, k: &str) -> Result<&'a str> {
    p[k].as_str()
        .with_context(|| format!("INVALID_PARAMS: missing {k}"))
}
fn write_new(path: &Path, contents: &[u8], mode: u32) -> Result<()> {
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(mode)
        .open(path)?;
    f.write_all(contents)?;
    f.sync_all()?;
    Ok(())
}
fn package_init(p: &Value) -> Result<Value> {
    let name = field(p, "name")?;
    ensure!(
        registry::valid_id(name),
        "INVALID_PARAMS: invalid package name"
    );
    let path = Path::new(p["path"].as_str().unwrap_or(name));
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let existing = path.try_exists()?;
    if existing {
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_dir() && fs::read_dir(path)?.next().is_none(),
            "INVALID_PARAMS: package directory must be empty"
        );
    }
    let stage = tempfile::tempdir_in(parent)?;
    let root = stage.path();
    let manifest = format!(
        "schema = 1\n\n[package]\nname = \"{name}\"\nversion = \"0.1.0\"\ndescription = \"{name} utility\"\n\n[compatibility]\nkern = \">=0.1.0, <2.0.0\"\nruntime_api = 1\nos = [\"linux\"]\narchitectures = [\"any\"]\n\n[runtime]\ndefault_command = \"{name}\"\n\n[[commands]]\nname = \"{name}\"\nentrypoint = \"bin/{name}\"\ninteractive = false\n\n[dependencies]\ncommands = [\"sh\"]\n"
    );
    fs::create_dir(root.join("bin"))?;
    write_new(
        &root.join("bin").join(name),
        format!("#!/bin/sh\nprintf '%s\\n' '{name}'\n").as_bytes(),
        0o755,
    )?;
    write_new(&root.join("package.toml"), manifest.as_bytes(), 0o644)?;
    if existing {
        // Keep the existing directory identity: callers may be standing in it.
        let directory = File::open(path)?;
        directory.lock()?;
        let own_stage = stage.path().canonicalize()?;
        for item in fs::read_dir(path)? {
            ensure!(
                item?.path().canonicalize()? == own_stage,
                "INVALID_PARAMS: package directory changed"
            );
        }
        rustix::fs::renameat_with(
            rustix::fs::CWD,
            root.join("bin"),
            rustix::fs::CWD,
            path.join("bin"),
            rustix::fs::RenameFlags::NOREPLACE,
        )?;
        if let Err(err) = fs::hard_link(root.join("package.toml"), path.join("package.toml")) {
            fs::rename(path.join("bin"), root.join("bin"))?;
            return Err(err.into());
        }
        directory.sync_all()?;
    } else {
        rustix::fs::renameat_with(
            rustix::fs::CWD,
            root,
            rustix::fs::CWD,
            path,
            rustix::fs::RenameFlags::NOREPLACE,
        )?;
    }
    Ok(json!({"package":name,"path":path}))
}
fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let mut cmd = Command::new("git");
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(k);
        }
    }
    let mut child = cmd
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()
        .unwrap()
        .take(1048577)
        .read_to_end(&mut bytes)?;
    let status = child.wait()?;
    ensure!(
        status.success() && bytes.len() <= 1048576,
        "CATALOG_INVALID: Git metadata unavailable"
    );
    Ok(bytes)
}
fn tag_commit(root: &Path, tag: &str) -> Result<String> {
    ensure!(
        !tag.starts_with('-') && !tag.starts_with("refs/"),
        "INVALID_PARAMS: invalid tag"
    );
    let r = format!("refs/tags/{tag}");
    git(root, &["check-ref-format", &r])?;
    Ok(String::from_utf8(git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{r}^{{commit}}"),
        ],
    )?)?
    .trim_end()
    .into())
}
fn git_dir(root: &Path) -> Result<PathBuf> {
    let path = String::from_utf8(git(root, &["rev-parse", "--absolute-git-dir"])?)?;
    Ok(PathBuf::from(path.trim_end_matches('\n')))
}

fn records(dir: &Path) -> Result<Vec<registry::Index>> {
    ensure!(
        dir.symlink_metadata()?.is_dir(),
        "INTEGRITY_ERROR: invalid index directory"
    );
    let mut records = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        ensure!(
            entry.file_type()?.is_file() && path.extension().is_some_and(|x| x == "toml"),
            "CATALOG_INVALID: unexpected index entry"
        );
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .context("CATALOG_INVALID: invalid filename")?;
        records.push(registry::parse_index(name, &crate::read_metadata(&path)?)?);
    }
    records.sort_by(|a, b| a.package.name.cmp(&b.package.name));
    registry::validate_paths(&records)?;
    Ok(records)
}

#[derive(Default)]
struct Evidence {
    verified_tags: usize,
    unchecked_tags: Vec<Value>,
    verified_assets: Vec<Value>,
    unchecked_assets: Vec<Value>,
}

impl Evidence {
    fn check(
        &mut self,
        ctx: &Context,
        root: &Path,
        git_dir: Option<&Path>,
        assets: Option<&Path>,
        name: &str,
        release: &registry::Release,
    ) -> Result<()> {
        let limits = registry::limits(ctx)?;
        if let Some(dir) = git_dir {
            ensure!(
                tag_commit(root, &release.tag)? == release.commit,
                "IMMUTABLE_RELEASE_CHANGED: tag mismatch"
            );
            if release.git_source {
                let m =
                    registry::validated_git_payload(dir, &release.commit, &release.path, limits)?;
                registry::check_release_manifest(release, name, &m, None)?;
            }
            self.verified_tags += 1;
        } else {
            self.unchecked_tags
                .push(json!({"package":name,"tag":release.tag}));
        }
        for a in &release.artifacts {
            let item = json!({"package":name,"tag":release.tag,"platform":a.platform,"asset":a.asset,"sha256":a.sha256});
            let supplied = assets.map(|dir| dir.join(&a.asset));
            let local = match supplied {
                Some(path) if present(&path)? => Some(path),
                _ => None,
            };
            let path = if let Some(path) = local {
                path
            } else {
                registry::check_artifact_cache(ctx)?;
                let cached = ctx
                    .cache
                    .join("artifacts")
                    .join(format!("{}.tar.gz", a.sha256));
                if !present(&cached)? {
                    self.unchecked_assets.push(item);
                    continue;
                }
                cached
            };
            let stage = tempfile::tempdir()?;
            registry::unpack_verified_archive(&path, a, stage.path(), limits)?;
            let m = registry::validate_payload(stage.path())?;
            registry::check_release_manifest(release, name, &m, Some(a))?;
            self.verified_assets.push(item);
        }
        Ok(())
    }

    fn report(self) -> Value {
        json!({"verified_tags":self.verified_tags,"unchecked_tags":self.unchecked_tags,
               "assets_checked":!self.verified_assets.is_empty() && self.unchecked_assets.is_empty(),
               "verified_assets":self.verified_assets,"unchecked_assets":self.unchecked_assets})
    }
}

fn present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn asset_dir(p: &Value) -> Result<Option<&Path>> {
    let Some(value) = p.get("asset_dir") else {
        return Ok(None);
    };
    let path = Path::new(
        value
            .as_str()
            .context("INVALID_PARAMS: asset_dir must be a directory")?,
    );
    ensure!(
        path.symlink_metadata()?.is_dir(),
        "INVALID_PARAMS: invalid asset directory"
    );
    Ok(Some(path))
}

fn index(ctx: &Context, path: &Path, tag: &str, assets: Option<&Path>) -> Result<Value> {
    // An asset-only source tree can have no directory at its historical package path.
    let path = std::path::absolute(path)?;
    let parent = path
        .ancestors()
        .find(|p| p.is_dir())
        .context("INVALID_PARAMS: path has no parent")?;
    let root = String::from_utf8(git(parent, &["rev-parse", "--show-toplevel"])?)?;
    let root = Path::new(root.trim_end_matches('\n'));
    let path = parent.canonicalize()?.join(path.strip_prefix(parent)?);
    let rel = path
        .strip_prefix(root)?
        .to_str()
        .context("INVALID_PARAMS: path encoding")?
        .trim_end_matches('/');
    registry::safe_path(rel)?;
    let commit = tag_commit(root, tag)?;
    let objects = git_dir(root)?;
    let doc = registry::parse_registry(&crate::read_metadata(&root.join("registry.toml"))?)?;
    let dir = root.join(doc.index.path);
    ensure!(
        dir.symlink_metadata()?.is_dir(),
        "INTEGRITY_ERROR: invalid index directory"
    );
    let index_lock = File::open(&dir)?;
    index_lock.lock()?;
    let mut catalog = records(&dir)?;
    if let Some((name, existing)) = catalog.iter().find_map(|r| {
        r.releases
            .iter()
            .find(|v| v.tag == tag && v.path == rel)
            .map(|release| (&r.package.name, release))
    }) {
        let mut evidence = Evidence::default();
        evidence.check(ctx, root, Some(&objects), assets, name, existing)?;
        let mut report = evidence.report();
        report["index"] = json!(dir.join(format!("{name}.toml")));
        report["commit"] = json!(commit);
        report["tag"] = json!(tag);
        return Ok(report);
    }

    let m = registry::validated_git_payload(&objects, &commit, rel, registry::limits(ctx)?)?;
    let name = &m.package.name;
    let dst = dir.join(format!("{name}.toml"));
    let platforms = m
        .compatibility
        .architectures
        .iter()
        .map(|a| {
            if a == "any" {
                "any-linux".into()
            } else {
                format!("linux-{a}")
            }
        })
        .collect();
    let release = registry::Release {
        version: m.package.version.clone(),
        tag: tag.into(),
        commit: commit.clone(),
        path: rel.into(),
        prerelease: !semver::Version::parse(&m.package.version)?.pre.is_empty(),
        yanked: false,
        git_source: true,
        platforms,
        kern: m.compatibility.kern.clone(),
        runtime_api: m.compatibility.runtime_api,
        artifacts: vec![],
    };
    registry::check_release_manifest(&release, name, &m, None)?;
    let mut record = if let Some(position) = catalog.iter().position(|r| &r.package.name == name) {
        let existing = catalog.remove(position);
        ensure!(
            existing
                .releases
                .iter()
                .all(|v| v.version != release.version && v.tag != tag),
            "IMMUTABLE_RELEASE_CHANGED: version or tag already indexed"
        );
        toml::from_str::<toml::Table>(std::str::from_utf8(&crate::read_metadata(&dst)?)?)?
    } else {
        toml::Table::try_from(json!({
            "schema":1,"package":{"name":name,"description":m.package.description,"category":m.package.category,
                "tags":m.package.tags,"path":rel},"tracking":{"default":"release","branches":[],"default_distribution":"git"}
        }))?
    };
    let mut entry = toml::Table::try_from(&release)?;
    entry.remove("artifacts");
    record
        .entry("releases")
        .or_insert_with(|| toml::Value::Array(vec![]))
        .as_array_mut()
        .context("CATALOG_INVALID: releases expected")?
        .push(toml::Value::Table(entry));
    let body = toml::to_string_pretty(&record)?;
    catalog.push(registry::parse_index(name, body.as_bytes())?);
    registry::validate_paths(&catalog)?;
    let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
    tmp.write_all(body.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(&dst)?;
    index_lock.sync_all()?;
    Ok(json!({"index":dst,"commit":commit,"tag":tag}))
}

fn validate_repo(ctx: &Context, root: &Path, assets: Option<&Path>) -> Result<Value> {
    let doc = registry::parse_registry(&crate::read_metadata(&root.join("registry.toml"))?)?;
    let records = records(&root.join(doc.index.path))?;
    let objects = if root.join(".git").try_exists()? {
        Some(git_dir(root)?)
    } else {
        None
    };
    let mut evidence = Evidence::default();
    for r in &records {
        let name = &r.package.name;
        if !r.tracking.branches.is_empty() {
            let mut dir = root.to_path_buf();
            for component in Path::new(&r.package.path).components() {
                dir.push(component);
                ensure!(
                    dir.symlink_metadata()?.is_dir(),
                    "INTEGRITY_ERROR: invalid package directory"
                );
            }
            payload::check_limits(&dir, registry::limits(ctx)?)?;
            let m = registry::validate_payload(&dir)?;
            ensure!(
                &m.package.name == name,
                "CATALOG_INVALID: package name mismatch"
            );
        }
        for release in &r.releases {
            evidence.check(ctx, root, objects.as_deref(), assets, name, release)?;
        }
    }
    let mut report = evidence.report();
    report["registry_id"] = json!(doc.registry.id);
    report["packages"] = json!(records.len());
    report["git_available"] = json!(objects.is_some());
    Ok(report)
}
pub fn plan_install(ctx: &Context, p: &Value) -> Result<Value> {
    let path = Path::new(field(p, "path")?).canonicalize()?;
    payload::check_limits(&path, registry::limits(ctx)?)?;
    let manifest = registry::validate_payload(&path)?;
    let mut plan =
        json!({"path":path,"name":manifest.package.name,"digest":payload::digest(&path)?});
    engine::review_dev(ctx, &manifest, &mut plan)?;
    Ok(plan)
}
pub fn install(ctx: &Context, p: &Value) -> Result<Value> {
    let src = Path::new(field(p, "path")?);
    engine::install_dev_verified(ctx, src, field(p, "digest")?)
}
pub fn call(ctx: &Context, method: &str, p: &Value) -> Result<Value> {
    let path = Path::new(p["path"].as_str().unwrap_or("."));
    if matches!(method, "dev.pack" | "dev.validate") {
        payload::check_limits(path, registry::limits(ctx)?)?;
    }
    match method {
        "dev.init" => package_init(p),
        "dev.validate" => {
            let m = registry::validate_payload(path)?;
            Ok(json!({"package":m.package,"digest":payload::digest(path)?}))
        }
        "dev.pack" => {
            registry::validate_payload(path)?;
            let out = Path::new(field(p, "output")?);
            payload::pack_validated(path, out, registry::limits(ctx)?)
        }
        "dev.repo.init" => {
            fs::create_dir_all(path)?;
            ensure!(
                path.symlink_metadata()?.is_dir(),
                "INTEGRITY_ERROR: invalid registry directory"
            );
            let dir = path.join("index");
            if dir.exists() {
                ensure!(
                    dir.symlink_metadata()?.is_dir(),
                    "INTEGRITY_ERROR: unsafe index directory"
                )
            } else {
                fs::create_dir(&dir)?
            }
            let id = Uuid::new_v4().to_string();
            write_new(&path.join("registry.toml"), format!("schema = 1\n\n[registry]\nid = \"{id}\"\nname = \"Local utilities\"\n\n[index]\npath = \"index\"\n").as_bytes(),0o644)?;
            Ok(json!({"path":path,"registry_id":id}))
        }
        "dev.repo.validate" => validate_repo(ctx, path, asset_dir(p)?),
        "dev.repo.index" => index(ctx, path, field(p, "tag")?, asset_dir(p)?),
        _ => bail!("METHOD_NOT_FOUND: unknown developer command"),
    }
}

pub fn run(ctx: &Context, path: &Path, args: &[OsString]) -> Result<i32> {
    let path = path.canonicalize()?;
    let m = registry::validate_payload(&path)?;
    registry::host_compatible(&m)?;
    let c = m
        .commands
        .iter()
        .find(|c| c.name == m.runtime.default_command)
        .context("CATALOG_INVALID: missing default command")?;
    let paths = std::env::var_os("PATH").unwrap_or_default();
    for dep in m.dependencies.commands {
        ensure!(
            std::env::split_paths(&paths)
                .map(|p| p.join(&dep))
                .any(|p| p.is_file()
                    && fs::metadata(p).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)),
            "DEPENDENCY_MISSING: {dep}"
        );
    }
    let mut cmd = Command::new(path.join(&c.entrypoint));
    cmd.args(args);
    for (k, _) in std::env::vars_os() {
        let s = k.to_string_lossy();
        if s.starts_with("KERN_")
            || matches!(
                s.as_ref(),
                "GH_TOKEN" | "GITHUB_TOKEN" | "GH_ENTERPRISE_TOKEN" | "GITHUB_ENTERPRISE_TOKEN"
            )
        {
            cmd.env_remove(k);
        }
    }
    cmd.env("KERN_VERSION", env!("CARGO_PKG_VERSION"))
        .env("KERN_RUNTIME_API", "1")
        .env("KERN_PACKAGE_ID", format!("{DEV}/{}", m.package.name))
        .env("KERN_PACKAGE_NAME", &m.package.name)
        .env("KERN_PACKAGE_VERSION", &m.package.version)
        .env("KERN_COMMAND", &c.name)
        .env("KERN_TRACKING", "dev")
        .env("KERN_REVISION_ID", payload::digest(&path)?)
        .env("KERN_SOURCE_COMMIT", "")
        .env("KERN_SOURCE_REF", "working-tree")
        .env("KERN_PACKAGE_DIR", &path);
    for (key, base) in [
        ("CONFIG", &ctx.config),
        ("DATA", &ctx.data),
        ("CACHE", &ctx.cache),
        ("STATE", &ctx.state),
    ] {
        let mut dir = PathBuf::from(base);
        for component in ["utilities", DEV, &m.package.name] {
            dir.push(component);
            crate::private_dir(&dir)?;
        }
        cmd.env(format!("KERN_{key}_DIR"), dir);
    }
    let s = cmd.status()?;
    Ok(s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)))
}
