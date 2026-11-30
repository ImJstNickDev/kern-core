//! Publisher commands operate only on explicitly supplied working trees.
use crate::{Context, Result, engine, payload, registry};
use anyhow::{Context as _, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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
fn index(path: &Path, tag: &str) -> Result<Value> {
    let path = path.canonicalize()?;
    let root = String::from_utf8(git(&path, &["rev-parse", "--show-toplevel"])?)?;
    let root = Path::new(root.trim_end());
    let rel = path
        .strip_prefix(root)?
        .to_str()
        .context("INVALID_PARAMS: path encoding")?;
    registry::safe_path(rel)?;
    let commit = tag_commit(root, tag)?;
    let m = registry::parse_manifest(&git(
        root,
        &["cat-file", "blob", &format!("{commit}:{rel}/package.toml")],
    )?)?;
    let name = &m.package.name;
    let doc = registry::parse_registry(&crate::read_metadata(&root.join("registry.toml"))?)?;
    let dir = root.join(doc.index.path);
    ensure!(
        dir.symlink_metadata()?.is_dir(),
        "INTEGRITY_ERROR: invalid index directory"
    );
    let index_lock = File::open(&dir)?;
    index_lock.lock()?;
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
        .collect::<Vec<_>>();
    let proposed = json!({"version":m.package.version,"tag":tag,"commit":commit,"path":rel,"prerelease":!semver::Version::parse(&m.package.version)?.pre.is_empty(),"yanked":false,"git_source":true,"platforms":platforms,"kern":m.compatibility.kern,"runtime_api":m.compatibility.runtime_api});
    let mut record = match fs::symlink_metadata(&dst) {
        Ok(meta) => {
            ensure!(meta.is_file(), "INTEGRITY_ERROR: unsafe index entry");
            serde_json::to_value(registry::parse_index(name, &crate::read_metadata(&dst)?)?)?
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            json!({"schema":1,"package":{"name":name,"description":m.package.description,"category":m.package.category,"tags":m.package.tags,"path":rel},"tracking":{"default":"release","branches":[],"default_distribution":"git"},"releases":[]})
        }
        Err(e) => return Err(e.into()),
    };
    let releases = record["releases"]
        .as_array_mut()
        .context("CATALOG_INVALID: releases expected")?;
    if let Some(old) = releases.iter().find(|r| r["version"] == m.package.version) {
        ensure!(
            proposed
                .as_object()
                .unwrap()
                .iter()
                .all(|(k, v)| k == "yanked" || old[k] == *v),
            "IMMUTABLE_RELEASE_CHANGED: version already indexed"
        );
    } else {
        releases.push(proposed);
    }
    let body = toml::to_string_pretty(&record)?;
    registry::parse_index(name, body.as_bytes())?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(body.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(&dst)?;
    Ok(json!({"index":dst,"commit":commit,"tag":tag}))
}
fn validate_repo(root: &Path) -> Result<Value> {
    let doc = registry::parse_registry(&crate::read_metadata(&root.join("registry.toml"))?)?;
    let mut records = Vec::new();
    let mut tags = 0;
    let dir = root.join(doc.index.path);
    ensure!(
        dir.symlink_metadata()?.is_dir(),
        "INTEGRITY_ERROR: unsafe index directory"
    );
    let git_available = git(root, &["rev-parse", "--git-dir"]).is_ok();
    for e in fs::read_dir(dir)? {
        let e = e?;
        let path = e.path();
        ensure!(
            e.file_type()?.is_file() && path.extension().is_some_and(|x| x == "toml"),
            "CATALOG_INVALID: unexpected index entry"
        );
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .context("CATALOG_INVALID: invalid filename")?;
        let r = registry::parse_index(name, &crate::read_metadata(&path)?)?;
        let mut package_dir = root.to_path_buf();
        for part in Path::new(&r.package.path).components() {
            package_dir.push(part);
            ensure!(
                package_dir.symlink_metadata()?.is_dir(),
                "INTEGRITY_ERROR: invalid package directory"
            );
        }
        let m = registry::validate_payload(&package_dir)?;
        ensure!(
            m.package.name == name,
            "CATALOG_INVALID: package name mismatch"
        );
        if git_available {
            for release in &r.releases {
                ensure!(
                    tag_commit(root, &release.tag)? == release.commit,
                    "IMMUTABLE_RELEASE_CHANGED: tag mismatch"
                );
                let m = registry::parse_manifest(&git(
                    root,
                    &[
                        "cat-file",
                        "blob",
                        &format!("{}:{}/package.toml", release.commit, release.path),
                    ],
                )?)?;
                registry::check_release_manifest(release, name, &m)?;
                tags += 1;
            }
        }
        records.push(r);
    }
    registry::validate_paths(&records)?;
    Ok(
        json!({"registry_id":doc.registry.id,"packages":records.len(),"verified_tags":tags,"git_available":git_available,"assets_checked":false}),
    )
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
            payload::pack(path, out)?;
            let mut f = File::open(out)?;
            let mut h = Sha256::new();
            let size = io::copy(&mut f, &mut h)?;
            Ok(json!({"path":out,"size":size,"sha256":hex::encode(h.finalize())}))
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
        "dev.repo.validate" => validate_repo(path),
        "dev.repo.index" => index(path, field(p, "tag")?),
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
