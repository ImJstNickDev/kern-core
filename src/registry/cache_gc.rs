//! Collect only cache entries with manager provenance. Snapshots and utility directories are separate.
use super::*;
use std::{
    collections::{BTreeSet, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
};
const MARKER: &str = ".kern-cache-owner";

fn owner(meta: &fs::Metadata) -> bool {
    meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0
}
pub(super) fn check_chain(root: &Path, target: &Path) -> Result<()> {
    let suffix = target
        .strip_prefix(root)
        .context("INTEGRITY_ERROR: cache path escapes manager directory")?;
    let mut path = root.to_owned();
    for component in std::iter::once(None).chain(suffix.components().map(Some)) {
        if let Some(component) = component {
            let std::path::Component::Normal(name) = component else {
                bail!("INTEGRITY_ERROR: invalid cache directory component")
            };
            path.push(name);
        }
        match fs::symlink_metadata(&path) {
            Ok(m) => ensure!(
                m.is_dir() && owner(&m),
                "INTEGRITY_ERROR: unsafe cache ancestor"
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
fn marker_value(path: &Path, kind: &str) -> Result<String> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() && owner(&meta),
        "INTEGRITY_ERROR: unsafe cache directory"
    );
    Ok(format!(
        "KERN-CACHE-V1\n{kind}\n{}:{}\n",
        meta.dev(),
        meta.ino()
    ))
}
fn marked(path: &Path, kind: &str) -> Result<bool> {
    let Some(meta) = path.symlink_metadata().ok() else {
        return Ok(false);
    };
    if !meta.is_dir() || !owner(&meta) {
        return Ok(false);
    }
    let marker = path.join(MARKER);
    let Ok(meta) = fs::symlink_metadata(&marker) else {
        return Ok(false);
    };
    if !meta.is_file() || !owner(&meta) || meta.nlink() != 1 || meta.len() > 256 {
        return Ok(false);
    }
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(marker)?;
    let mut saved = String::new();
    f.take(257).read_to_string(&mut saved)?;
    Ok(saved == marker_value(path, kind)?)
}
pub(super) fn mark(path: &Path, kind: &str) -> Result<()> {
    let marker = path.join(MARKER);
    let id = marker_value(path, kind)?;
    match OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(marker)
    {
        Ok(mut f) => {
            f.write_all(id.as_bytes())?;
            f.sync_all()?;
            File::open(path)?.sync_all()?;
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            ensure!(
                marked(path, kind)?,
                "INTEGRITY_ERROR: cache ownership marker mismatch"
            );
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}
pub(super) fn temporary(parent: &Path, kind: &str) -> Result<tempfile::TempDir> {
    let dir = tempfile::Builder::new()
        .prefix(&format!(".kern-{kind}-"))
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    mark(dir.path(), kind)?;
    Ok(dir)
}
fn candidates(params: &Value, keep_git: &mut HashSet<String>, keep_art: &mut HashSet<String>) {
    if let Some(t) = params.get("_target") {
        if let Some(u) = t["uuid"].as_str() {
            keep_git.insert(u.into());
        }
        if let Some(h) = t["artifact"]["sha256"].as_str() {
            keep_art.insert(h.into());
        }
    }
    if let Some(batch) = params["_batch"].as_array() {
        for item in batch {
            if let Some(p) = item.get("plan") {
                candidates(p, keep_git, keep_art);
            }
        }
    }
}
fn collect_dir(p: &Path, kind: &str, dry: bool, items: &mut Vec<Value>) -> Result<()> {
    if !marked(p, kind)? {
        return Ok(());
    }
    if !dry {
        fs::remove_dir_all(p)?;
        File::open(p.parent().expect("cache parent"))?.sync_all()?;
    }
    items.push(json!({"kind":kind,"path":p,"status":if dry{"eligible"}else{"removed"}}));
    Ok(())
}
fn children(path: &Path) -> Result<Vec<PathBuf>> {
    match path.symlink_metadata() {
        Ok(meta) => ensure!(
            meta.is_dir() && owner(&meta),
            "INTEGRITY_ERROR: unsafe cache root"
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    }
    let mut children = fs::read_dir(path)?
        .map(|p| Ok(p?.path()))
        .collect::<Result<Vec<_>>>()?;
    children.sort();
    Ok(children)
}
pub fn gc_cache(ctx: &Context, dry: bool) -> Result<Vec<Value>> {
    check_chain(&ctx.cache, &ctx.cache)?;
    let repos = all(ctx)?;
    let mut keep_git = HashSet::new();
    let mut keep_art = HashSet::new();
    let mut tombstones = BTreeSet::new();
    for r in &repos {
        if r.removed {
            tombstones.insert(r.uuid().to_owned());
            continue;
        }
        keep_git.insert(r.uuid().to_owned());
        for a in r
            .snapshot
            .records
            .iter()
            .flat_map(|p| &p.releases)
            .flat_map(|r| &r.artifacts)
        {
            keep_art.insert(a.sha256.clone());
        }
    }
    let mut stmt=ctx.db.prepare("SELECT p.params FROM plans p LEFT JOIN operations o ON o.plan=p.id WHERE (p.expires>=? AND o.id IS NULL) OR o.status IN ('queued','fetching','verifying','applying')")?;
    let frozen = stmt.query_map([now()], |r| r.get::<_, String>(0))?;
    for p in frozen {
        candidates(&serde_json::from_str(&p?)?, &mut keep_git, &mut keep_art);
    }
    let mut known = BTreeMap::new();
    let mut stmt = ctx.db.prepare("SELECT release FROM release_ledger")?;
    for raw in stmt.query_map([], |r| r.get::<_, String>(0))? {
        let r: Release = serde_json::from_str(&raw?)?;
        for a in r.artifacts {
            known.insert(a.sha256.clone(), a);
        }
    }
    let mut result = Vec::new();
    for p in children(&ctx.cache.join("git"))? {
        let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if tombstones.contains(name) && !keep_git.contains(name) {
            collect_dir(&p, &format!("git-{name}"), dry, &mut result)?;
        } else if name.starts_with(".kern-review-") {
            collect_dir(&p, "review", dry, &mut result)?;
        }
    }
    for p in children(&ctx.cache.join("artifacts"))? {
        let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.starts_with(".kern-download-") {
            collect_dir(&p, "download", dry, &mut result)?;
            continue;
        }
        let Some(hash) = name.strip_suffix(".tar.gz") else {
            continue;
        };
        let Some(a) = known.get(hash) else {
            continue;
        };
        if keep_art.contains(hash) {
            continue;
        }
        let meta = fs::symlink_metadata(&p)?;
        if !meta.is_file()
            || !owner(&meta)
            || meta.nlink() != 1
            || resolver::verify_archive(&p, a, a.size).is_err()
        {
            continue;
        }
        if !dry {
            fs::remove_file(&p)?;
            File::open(p.parent().expect("cache parent"))?.sync_all()?;
        }
        result.push(json!({"kind":"artifact","path":p,"sha256":hash,"bytes":meta.len(),"status":if dry{"eligible"}else{"removed"}}));
    }
    Ok(result)
}
