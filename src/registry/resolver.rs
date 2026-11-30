use super::*;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek},
    os::unix::fs::OpenOptionsExt,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candidate {
    pub uuid: String,
    pub alias: String,
    pub name: String,
    pub path: String,
    pub policy: String,
    pub selector: String,
    pub distribution: String,
    pub version: String,
    pub source_ref: String,
    pub commit: String,
    pub tree: String,
    pub raw_tag: Option<String>,
    pub artifact: Option<Artifact>,
    pub manifest: Option<Manifest>,
    pub catalog_commit: String,
    #[serde(default)]
    pub offline: bool,
}
fn pick_artifact(release: &Release) -> Option<&Artifact> {
    let platform = current_platform();
    release
        .artifacts
        .iter()
        .find(|a| a.platform == platform)
        .or_else(|| release.artifacts.iter().find(|a| a.platform == "any-linux"))
}
pub fn resolve(ctx: &Context, id: &str, p: &Value) -> Result<Candidate> {
    let (r, i) = package(ctx, id)?;
    if r.stale && p["offline"] != true && p["cached"] != true {
        bail!(
            "{}",
            r.error.as_deref().unwrap_or(
                "NETWORK_ERROR: cached catalog is stale; refresh or explicitly use offline mode"
            )
        );
    }
    let branch = p["branch"].as_str();
    let fixed = p["version"].as_str();
    let rolling = p["release"].as_bool().unwrap_or(false);
    ensure!(
        usize::from(branch.is_some()) + usize::from(fixed.is_some()) + usize::from(rolling) <= 1,
        "INVALID_PARAMS: release, version and branch selectors are mutually exclusive"
    );
    let branch = branch.or_else(|| {
        (!rolling && fixed.is_none() && i.tracking.default == "branch")
            .then_some(i.tracking.default_branch.as_deref())
            .flatten()
    });
    let cache = cache_dir(ctx, r.uuid())?;
    let mut c = Candidate {
        uuid: r.uuid().into(),
        alias: r.alias.clone(),
        name: i.package.name.clone(),
        path: i.package.path.clone(),
        policy: String::new(),
        selector: String::new(),
        distribution: String::new(),
        version: String::new(),
        source_ref: String::new(),
        commit: String::new(),
        tree: String::new(),
        raw_tag: None,
        artifact: None,
        manifest: None,
        catalog_commit: r.snapshot.commit.clone(),
        offline: p["offline"] == true,
    };
    if let Some(b) = branch {
        ensure!(
            p["distribution"].is_null(),
            "INVALID_PARAMS: distribution is selected only for releases"
        );
        ensure!(
            i.tracking.branches.iter().any(|s| s == b),
            "INCOMPATIBLE: branch is not published for this package"
        );
        c.policy = "branch".into();
        c.selector = b.into();
        c.distribution = "git".into();
        c.source_ref = b.into();
        c.commit = r
            .snapshot
            .refs
            .get(&format!("heads/{b}"))
            .context("BRANCH_MISSING: tracked branch is unavailable")?
            .clone();
    } else {
        let distribution = p["distribution"]
            .as_str()
            .unwrap_or(&i.tracking.default_distribution);
        ensure!(
            matches!(distribution, "git" | "artifact"),
            "INVALID_PARAMS: unknown distribution"
        );
        if let Some(f) = fixed {
            semver::Version::parse(f)
                .map_err(|_| anyhow!("INVALID_PARAMS: expected a SemVer version"))?;
        }
        let release=i.releases.iter().filter(|rel|{
            fixed.is_none_or(|v|v==rel.version)
              && (!rel.prerelease || fixed.is_some() || p["prerelease"]==true)
              && (!rel.yanked || fixed.is_some() && p["allow_yanked"]==true)
              && matches_host(&rel.kern,rel.runtime_api) && rel.platforms.iter().any(|s|s=="any-linux" || s==&current_platform())
              && (distribution=="git"&&rel.git_source || distribution=="artifact"&&pick_artifact(rel).is_some())
        }).max_by_key(|r|semver::Version::parse(&r.version).expect("validated version")).context("INCOMPATIBLE: no matching published release for this selector, host and distribution")?;
        c.policy = if fixed.is_some() {
            "fixed".into()
        } else {
            "release".into()
        };
        c.selector = fixed.unwrap_or("").into();
        c.distribution = distribution.into();
        c.source_ref = release.tag.clone();
        c.commit = release.commit.clone();
        c.version = release.version.clone();
        c.path = release.path.clone();
        c.raw_tag = Some(
            r.snapshot
                .refs
                .get(&format!("tags/{}", release.tag))
                .context("PACKAGE_NOT_FOUND: selected release tag is missing from the source")?
                .clone(),
        );
        let raw = c.raw_tag.as_ref().unwrap();
        let peeled = transport::resolve_obj(&cache, &format!("{raw}^{{commit}}"), "commit")?;
        ensure!(
            peeled == c.commit,
            "IMMUTABLE_RELEASE_CHANGED: release tag commit mismatch"
        );
        if distribution == "artifact" {
            c.artifact = pick_artifact(release).cloned();
        }
    }
    let limits = limits(ctx)?;
    if let Some(asset) = &c.artifact {
        ensure!(
            asset.size <= limits.artifact_bytes,
            "INTEGRITY_ERROR: artifact exceeds configured limit"
        );
    }
    if c.distribution == "git" {
        c.tree = transport::resolve_obj(&cache, &format!("{}:{}", c.commit, c.path), "tree")?;
        let m = parse_manifest(&transport::blob(
            &cache,
            &c.tree,
            "package.toml",
            1024 * 1024,
        )?)?;
        ensure!(
            m.package.name == c.name,
            "INTEGRITY_ERROR: index and manifest names differ"
        );
        let files = transport::payload_entries(&cache, &c.tree, limits)?;
        for command in &m.commands {
            ensure!(
                files
                    .iter()
                    .any(|e| e.name == command.entrypoint && e.mode == "100755"),
                "INTEGRITY_ERROR: command entrypoint {} missing or not executable",
                command.entrypoint
            );
        }
        host_compatible(&m)?;
        if c.policy != "branch" {
            let release = i
                .releases
                .iter()
                .find(|r| r.version == c.version)
                .expect("selected release");
            check_release_manifest(release, &c.name, &m, c.artifact.as_ref())?;
        }
        c.version = m.package.version.clone();
        c.manifest = Some(m);
    }
    Ok(c)
}
pub fn recheck(ctx: &Context, c: &Candidate) -> Result<()> {
    let r = by_alias(ctx, &alias(ctx, &c.uuid)?)?;
    enabled(&r)?;
    ensure!(
        !r.stale || c.offline,
        "PLAN_STALE: catalog became stale after planning"
    );
    ensure!(
        r.snapshot.commit == c.catalog_commit,
        "PLAN_STALE: catalog changed since planning"
    );
    if c.policy == "branch" {
        let current = r
            .snapshot
            .refs
            .get(&format!("heads/{}", c.source_ref))
            .context("PLAN_STALE: branch removed after planning")?;
        ensure!(
            current == &c.commit || is_ancestor(ctx, &c.uuid, &c.commit, current)?,
            "PLAN_STALE: branch was rewritten after planning"
        );
    } else {
        ensure!(
            r.snapshot.refs.get(&format!("tags/{}", c.source_ref)) == c.raw_tag.as_ref(),
            "IMMUTABLE_RELEASE_CHANGED: tag changed since planning"
        );
    }
    Ok(())
}
pub(super) fn verify_archive(path: &Path, a: &Artifact, max: u64) -> Result<File> {
    ensure!(
        a.size <= max,
        "INTEGRITY_ERROR: artifact exceeds configured limit"
    );
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = f.metadata()?;
    ensure!(
        m.is_file() && m.len() == a.size,
        "INTEGRITY_ERROR: artifact size mismatch"
    );
    let mut digest = Sha256::new();
    ensure!(
        io::copy(&mut f.by_ref().take(a.size.saturating_add(1)), &mut digest)? == a.size
            && hex::encode(digest.finalize()) == a.sha256,
        "INTEGRITY_ERROR: artifact SHA-256 mismatch"
    );
    f.rewind()?;
    Ok(f)
}
pub(crate) fn unpack_verified_archive(
    path: &Path,
    a: &Artifact,
    dest: &Path,
    limits: Limits,
) -> Result<()> {
    let file = verify_archive(path, a, limits.artifact_bytes)?;
    crate::payload::unpack_file(file, dest, limits.payload_bytes, limits.files)
}
fn artifact(
    ctx: &Context,
    source: &Source,
    c: &Candidate,
    a: &Artifact,
    offline: bool,
    dest: &Path,
    l: Limits,
) -> Result<()> {
    ensure!(
        a.size <= l.artifact_bytes,
        "INTEGRITY_ERROR: artifact exceeds configured limit"
    );
    let dir = ctx.cache.join("artifacts");
    cache_gc::check_chain(&ctx.cache, &dir)?;
    crate::private_dir(&dir)?;
    let stored = dir.join(format!("{}.tar.gz", a.sha256));
    if !stored.try_exists()? {
        ensure!(
            !offline,
            "NETWORK_ERROR: requested artifact is not available offline"
        );
        let staging = cache_gc::temporary(&dir, "download")?;
        let tmp = tempfile::NamedTempFile::new_in(staging.path())?;
        let login = transport::download(
            source,
            &c.source_ref,
            &a.asset,
            tmp.reopen()?,
            a.size,
            l.timeout_seconds,
        )?;
        verify_archive(tmp.path(), a, l.artifact_bytes)?;
        if source.account.is_none() {
            let mut repo = by_alias(ctx, &alias(ctx, &c.uuid)?)?;
            repo.source.account = Some(login);
            save(&ctx.db, &repo)?;
        }
        tmp.as_file().sync_all()?;
        match tmp.persist_noclobber(&stored) {
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {}
            other => {
                other?;
            }
        }
        File::open(&dir)?.sync_all()?;
    }
    unpack_verified_archive(&stored, a, dest, l)
}
pub fn materialize(ctx: &Context, c: &Candidate, dest: &Path, offline: bool) -> Result<Manifest> {
    recheck(ctx, c)?;
    let r = by_alias(ctx, &alias(ctx, &c.uuid)?)?;
    let l = limits(ctx)?;
    ensure!(
        fs::symlink_metadata(dest).is_ok_and(|m| m.is_dir())
            && fs::read_dir(dest)?.next().is_none(),
        "INTEGRITY_ERROR: staging must be an empty private directory"
    );
    match &c.artifact {
        Some(a) => artifact(ctx, &r.source, c, a, offline, dest, l)?,
        None => transport::extract(&cache_dir(ctx, &c.uuid)?, &c.tree, dest, l)?,
    }
    let m = validate_payload(dest)?;
    ensure!(
        m.package.name == c.name && m.package.version == c.version,
        "INTEGRITY_ERROR: final package identity differs from plan"
    );
    host_compatible(&m)?;
    if c.policy != "branch" {
        let release = r
            .snapshot
            .records
            .iter()
            .find(|i| i.package.name == c.name)
            .and_then(|i| i.releases.iter().find(|v| v.version == c.version))
            .context("PLAN_STALE: release no longer published")?;
        check_release_manifest(release, &c.name, &m, c.artifact.as_ref())?;
    }
    Ok(m)
}
