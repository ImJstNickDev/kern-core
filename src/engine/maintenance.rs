use super::*;
pub(super) fn readme(ctx: &Context, a: &Active) -> Result<Option<String>> {
    let payload = a.payload(ctx);
    check_dir(&ctx.data, &payload)?;
    let path = payload.join("README.md");
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        file.metadata()?.is_file(),
        "INTEGRITY_ERROR: README is not a regular file"
    );
    let mut bytes = Vec::new();
    file.take(65536).read_to_end(&mut bytes)?;
    Ok(Some(
        String::from_utf8_lossy(&bytes)
            .chars()
            .map(|c| {
                if c.is_control() && !matches!(c, '\n' | '\t') {
                    '�'
                } else {
                    c
                }
            })
            .collect(),
    ))
}
use std::{
    collections::{HashMap, HashSet},
    io::{self, Read},
    os::fd::AsRawFd,
    path::Component,
};

fn slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.' | b'_')
        })
}
pub(super) fn safe_key(uuid: &str, name: &str) -> Result<()> {
    ensure!(
        Uuid::parse_str(uuid).is_ok_and(|u| u.to_string() == uuid) && slug(name),
        "INTEGRITY_ERROR: invalid installed package identity"
    );
    Ok(())
}
fn parse_key(key: &str) -> Result<(&str, &str)> {
    let (uuid, name) = key
        .split_once('/')
        .context("INTEGRITY_ERROR: invalid package ID")?;
    safe_key(uuid, name)?;
    Ok((uuid, name))
}
fn revision(s: &str) -> Result<()> {
    ensure!(
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "INTEGRITY_ERROR: invalid revision ID"
    );
    Ok(())
}
fn managed_dir(p: &Path) -> Result<()> {
    ensure!(
        p.symlink_metadata()?.is_dir(),
        "INTEGRITY_ERROR: managed path must be a directory"
    );
    Ok(())
}
pub(super) fn check_dir(root: &Path, path: &Path) -> Result<()> {
    let mut current = root.to_owned();
    managed_dir(&current)?;
    for part in path.strip_prefix(root)?.components() {
        let Component::Normal(name) = part else {
            bail!("INTEGRITY_ERROR: invalid managed path")
        };
        current.push(name);
        managed_dir(&current)?;
    }
    Ok(())
}
pub(super) fn ensure_area(root: &Path, sub: &Path) -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    if !root.try_exists()? {
        builder.recursive(true).create(root)?;
        builder.recursive(false);
    }
    managed_dir(root)?;
    let mut p = root.to_owned();
    for c in sub.components() {
        let Component::Normal(n) = c else {
            bail!("INTEGRITY_ERROR: invalid managed path")
        };
        p.push(n);
        match builder.create(&p) {
            Ok(()) => {
                if let Some(d) = p.parent() {
                    File::open(d)?.sync_all()?;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => managed_dir(&p)?,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(p)
}
pub(super) fn sync_tree(dir: &Path) -> Result<()> {
    for e in walkdir::WalkDir::new(dir)
        .contents_first(true)
        .follow_links(false)
    {
        let e = e?;
        ensure!(
            e.file_type().is_dir() || e.file_type().is_file(),
            "INTEGRITY_ERROR: unexpected staged entry"
        );
        File::open(e.path())?.sync_all()?;
    }
    Ok(())
}
pub(super) fn verify(ctx: &Context, a: &Active) -> Result<()> {
    safe_key(&a.uuid, &a.name)?;
    revision(&a.revision)?;
    check_dir(&ctx.data, &a.payload(ctx))?;
    ensure!(
        payload::digest(&a.payload(ctx))? == a.digest,
        "INTEGRITY_ERROR: snapshot digest mismatch"
    );
    Ok(())
}
pub(super) fn lease(ctx: &Context, key: &str, rev: &str, exclusive: bool) -> Result<Option<File>> {
    parse_key(key)?;
    revision(rev)?;
    // These lock inodes remain permanently tied to the SQLite data directory.
    let path = ensure_area(&ctx.data, Path::new("locks/revisions"))?
        .join(digest_string(&format!("{key}/{rev}")));
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let op = if exclusive {
        libc::LOCK_EX
    } else {
        libc::LOCK_SH
    };
    if unsafe { libc::flock(f.as_raw_fd(), op | libc::LOCK_NB) } < 0 {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::WouldBlock {
            return Ok(None);
        }
        return Err(err.into());
    }
    Ok(Some(f))
}
fn remove_owned_tree(root: &Path, dir: &Path) -> Result<()> {
    if !root.try_exists()? {
        return Ok(());
    }
    let parent = dir
        .parent()
        .context("INTEGRITY_ERROR: missing managed parent")?;
    if !parent.try_exists()? {
        return Ok(());
    }
    check_dir(root, parent)?;
    match dir.symlink_metadata() {
        Ok(m) => {
            ensure!(
                m.is_dir(),
                "INTEGRITY_ERROR: refusing to remove unexpected filesystem entry"
            );
            fs::remove_dir_all(dir)?;
            File::open(parent)?.sync_all()?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}
pub(super) fn recover_ops(ctx: &Context) -> Result<()> {
    let mut s=ctx.db.prepare("SELECT op,phase,key,revision FROM e_journal WHERE phase NOT IN ('committed','failed','cancelled')")?;
    let rows = s
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (op, phase, key, rev) in rows {
        ensure!(
            Uuid::parse_str(&op).is_ok_and(|u| u.to_string() == op),
            "INTEGRITY_ERROR: invalid journal ID"
        );
        if let (Some(key), Some(rev)) = (key, rev) {
            let (uuid, name) = parse_key(&key)?;
            revision(&rev)?;
            let dir = ctx.data.join("packages").join(uuid).join(name).join(&rev);
            if dir.try_exists()? {
                check_dir(&ctx.data, &dir)?;
                ctx.db.execute(
                    "INSERT OR IGNORE INTO e_revisions(key,revision) VALUES(?,?)",
                    params![key, rev],
                )?;
            }
        }
        remove_owned_tree(&ctx.data, &ctx.data.join("staging").join(&op))?;
        let end = if phase == "activated" {
            "committed"
        } else {
            "failed"
        };
        ctx.db
            .execute("UPDATE e_journal SET phase=? WHERE op=?", params![end, op])?;
    }
    Ok(())
}
pub(super) fn history(ctx: &Context, method: &str, p: &Value) -> Result<Value> {
    let i = lookup(ctx, field(p, "id")?)?;
    let a = &i.active;
    let mut s = ctx
        .db
        .prepare("SELECT active,seq,at FROM e_history WHERE key=? ORDER BY seq DESC")?;
    let rows = s.query_map([a.key()], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    let mut items = Vec::new();
    for row in rows {
        let (raw, seq, at) = row?;
        let prev: Active = serde_json::from_str(&raw)?;
        let available = prev.dir(ctx).try_exists()?;
        if matches!(method, "packages.rollback" | "plan.rollback") {
            if (prev.revision != a.revision || prev.policy != a.policy) && available {
                verify(ctx, &prev)?;
                check_exports(ctx, &a.key(), &prev.typed()?)?;
                let warnings = yanked_warnings(ctx, &prev)?;
                let target = json!({"warnings":warnings,"pinned":true,"revision":prev.revision,"policy":prev.policy,"version":prev.version,"commit":prev.commit});
                if method == "plan.rollback" {
                    return Ok(target);
                }
                ensure!(
                    p.get("_rollback").is_none_or(|v| v == &target),
                    "PLAN_STALE: rollback target changed"
                );
                activate(ctx, &prev, true, None)?;
                let mut result = snapshot_info(ctx, &lookup(ctx, &a.key())?)?;
                result["warnings"] = json!(warnings);
                return Ok(result);
            }
        } else {
            items.push(json!({"revision":prev.revision,"version":prev.version,"commit":prev.commit,"tree":prev.tree,"policy":prev.policy,"sequence":seq,"timestamp":at,"available":available,"raw_tag":prev.raw_tag,"artifact":prev.artifact}));
        }
    }
    if matches!(method, "packages.rollback" | "plan.rollback") {
        bail!("REVISION_NOT_FOUND: no retained previous revision")
    }
    let mut out = registry::page(items, p)?;
    out["id"] = json!(a.id(ctx)?);
    Ok(out)
}

struct Shim {
    name: String,
    key: String,
    command: String,
    fingerprint: String,
    dev: String,
    inode: String,
    dir: PathBuf,
    temp: Option<String>,
    removing: bool,
}
fn entries(ctx: &Context) -> Result<Vec<Shim>> {
    let mut s=ctx.db.prepare("SELECT name,key,command,fingerprint,dev,inode,dir,temp,removing FROM e_shims ORDER BY name")?;
    Ok(s.query_map([], |r| {
        Ok(Shim {
            name: r.get(0)?,
            key: r.get(1)?,
            command: r.get(2)?,
            fingerprint: r.get(3)?,
            dev: r.get(4)?,
            inode: r.get(5)?,
            dir: PathBuf::from(r.get::<_, String>(6)?),
            temp: r.get(7)?,
            removing: r.get(8)?,
        })
    })?
    .collect::<rusqlite::Result<Vec<_>>>()?)
}
fn matches_shim(s: &Shim, path: &Path) -> Result<bool> {
    let meta = match path.symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    if !meta.is_file()
        || meta.len() > 4096
        || meta.mode() & 0o111 == 0
        || meta.dev().to_string() != s.dev
        || meta.ino().to_string() != s.inode
    {
        return Ok(false);
    }
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let mut bytes = Vec::new();
    f.take(4097).read_to_end(&mut bytes)?;
    Ok(format!("{:x}", Sha256::digest(bytes)) == s.fingerprint)
}
fn finish_shims(ctx: &Context) -> Result<()> {
    for s in entries(ctx)? {
        if !s.removing && s.temp.is_none() {
            continue;
        }
        ensure!(
            slug(&s.name) && s.dir.is_absolute(),
            "INTEGRITY_ERROR: invalid shim path"
        );
        if s.dir.try_exists()? {
            managed_dir(&s.dir)?;
        }
        let path = s.dir.join(&s.name);
        if let Some(temp) = &s.temp {
            ensure!(
                temp.starts_with(".kern-shim-") && !temp.contains('/'),
                "INTEGRITY_ERROR: bad shim staging path"
            );
            let temp = s.dir.join(temp);
            if matches_shim(&s, &temp)? {
                fs::remove_file(temp)?;
            }
        }
        let owns = matches_shim(&s, &path)?;
        if s.removing && owns {
            fs::remove_file(&path)?;
            File::open(&s.dir)?.sync_all()?;
        }
        if s.removing || !owns {
            ctx.db
                .execute("DELETE FROM e_shims WHERE name=?", [&s.name])?;
        } else {
            ctx.db
                .execute("UPDATE e_shims SET temp=NULL WHERE name=?", [&s.name])?;
        }
    }
    Ok(())
}
pub(super) fn finish_cleanup(ctx: &Context) -> Result<()> {
    finish_shims(ctx)?;
    let mut s = ctx.db.prepare("SELECT key FROM e_purge")?;
    let keys = s
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for key in keys {
        let (uuid, name) = parse_key(&key)?;
        let _locks = all_leases(ctx, &key)?;
        for base in [&ctx.config, &ctx.data, &ctx.state, &ctx.cache] {
            remove_owned_tree(base, &base.join("utilities").join(uuid).join(name))?;
        }
        ctx.db.execute("DELETE FROM e_purge WHERE key=?", [key])?;
    }
    Ok(())
}
fn all_leases(ctx: &Context, key: &str) -> Result<Vec<File>> {
    let mut s = ctx
        .db
        .prepare("SELECT revision FROM e_revisions WHERE key=?")?;
    let revs = s.query_map([key], |r| r.get::<_, String>(0))?;
    revs.map(|r| lease(ctx, key, &r?, true)?.context("BUSY: running utility prevents purge"))
        .collect()
}
pub(super) fn uninstall_impact(ctx: &Context, a: &Active, purge: bool) -> Result<Value> {
    let shims = entries(ctx)?
        .into_iter()
        .filter(|s| s.key == a.key())
        .map(|s| s.dir.join(s.name))
        .collect::<Vec<_>>();
    let dirs = if purge {
        [&ctx.config, &ctx.data, &ctx.cache, &ctx.state]
            .iter()
            .map(|d| d.join("utilities").join(&a.uuid).join(&a.name))
            .collect::<Vec<_>>()
    } else {
        vec![]
    };
    Ok(json!({"deactivate":a.revision,"registered_shims":shims,"purge_dirs":dirs}))
}
pub(super) fn uninstall(ctx: &Context, p: &Value) -> Result<Value> {
    let i = resolve_installed(ctx, field(p, "id")?, yes(p, "purge"))?;
    let key = i.active.key();
    let purge = yes(p, "purge");
    if purge {
        ensure!(
            yes(p, "confirm_purge"),
            "PURGE_CONFIRMATION_REQUIRED: confirm data removal"
        );
        let _check = all_leases(ctx, &key)?;
    }
    let mut preserved = Vec::new();
    for s in entries(ctx)?.into_iter().filter(|s| s.key == key) {
        let path = s.dir.join(&s.name);
        if path.symlink_metadata().is_ok() && !matches_shim(&s, &path)? {
            preserved.push(path);
        }
    }
    let tx = ctx.db.unchecked_transaction()?;
    tx.execute(
        "UPDATE e_install SET active=NULL,hold=0,generation=generation+1 WHERE key=?",
        [&key],
    )?;
    tx.execute("UPDATE e_shims SET removing=1 WHERE key=?", [&key])?;
    if purge {
        tx.execute("INSERT OR IGNORE INTO e_purge VALUES(?)", [&key])?;
    }
    let result = json!({"id":i.active.id(ctx)?,"uninstalled":true,"purged":purge,"preserved_modified_shims":preserved});
    crate::transactions::receipt(&tx, &result)?;
    tx.commit()?;
    finish_cleanup(ctx)?;
    Ok(result)
}
const RESERVED: &[&str] = &[
    "kern",
    "tui",
    "search",
    "list",
    "info",
    "versions",
    "install",
    "track",
    "uninstall",
    "updates",
    "update",
    "pin",
    "unpin",
    "rollback",
    "run",
    "expose",
    "unexpose",
    "shims",
    "repo",
    "doctor",
    "gc",
    "completion",
    "api",
    "dev",
    "help",
    "history",
];
fn shim_info(ctx: &Context) -> Result<Vec<Value>> {
    entries(ctx)?.into_iter().map(|shim| {
        let path = shim.dir.join(&shim.name);
        Ok(json!({"name":shim.name,"key":shim.key,"command":shim.command,"intact":matches_shim(&shim,&path)?,"path":path}))
    }).collect()
}
pub(super) fn shims(ctx: &Context, method: &str, p: &Value) -> Result<Value> {
    if method == "shims.list" {
        return registry::page(shim_info(ctx)?, p);
    }
    if matches!(method, "shims.unexpose" | "plan.unexpose") {
        let name = field(p, "name")?;
        let s = entries(ctx)?
            .into_iter()
            .find(|s| s.name == name)
            .context("SHIM_NOT_FOUND: unknown shim")?;
        let path = s.dir.join(name);
        let preserved = path.symlink_metadata().is_ok() && !matches_shim(&s, &path)?;
        let result = json!({"name":name,"path":path,"preserved_modified_file":preserved});
        if method == "plan.unexpose" {
            return Ok(result);
        }
        let tx = ctx.db.unchecked_transaction()?;
        tx.execute("UPDATE e_shims SET removing=1 WHERE name=?", [name])?;
        crate::transactions::receipt(&tx, &result)?;
        tx.commit()?;
        finish_shims(ctx)?;
        return Ok(result);
    }
    let i = lookup(ctx, field(p, "id")?)?;
    let a = &i.active;
    let m = a.typed()?;
    let cmd = p["command"].as_str().unwrap_or(&m.runtime.default_command);
    let name = p["as"].as_str().unwrap_or(cmd);
    ensure!(
        m.commands.iter().any(|c| c.name == cmd),
        "COMMAND_NOT_FOUND: {cmd}"
    );
    ensure!(
        slug(name) && !RESERVED.contains(&name),
        "SHIM_CONFLICT: invalid or reserved shim name"
    );
    let dir = ctx.bin.clone();
    let path = dir.join(name);
    if let Some(s) = entries(ctx)?.into_iter().find(|s| s.name == name) {
        if s.key == a.key() && s.command == cmd && matches_shim(&s, &path)? {
            return Ok(json!({"name":name,"path":path,"unchanged":true}));
        }
        bail!("SHIM_CONFLICT: {name} already registered")
    }
    ensure!(
        path.symlink_metadata().is_err() && !runtime::in_path(name),
        "SHIM_CONFLICT: {name} already exists in the export directory or PATH"
    );
    if method == "plan.expose" {
        return Ok(json!({"name":name,"path":path,"command":cmd,"key":a.key()}));
    }
    ensure_area(&dir, Path::new(""))?;
    // IDs are validated slugs/UUIDs. POSIX exec and "$@" preserve every argument.
    safe_key(&a.uuid, &a.name)?;
    ensure!(slug(cmd), "INTEGRITY_ERROR: invalid command ID");
    let body = format!(
        "#!/bin/sh\nexec kern run '{}' --command '{}' -- \"$@\"\n",
        a.key(),
        cmd
    );
    let tmp = format!(".kern-shim-{}", Uuid::new_v4());
    let temp = dir.join(&tmp);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&temp)?;
    f.write_all(body.as_bytes())?;
    f.sync_all()?;
    let meta = f.metadata()?;
    ctx.db.execute("INSERT INTO e_shims(name,key,command,fingerprint,dev,inode,dir,temp) VALUES(?,?,?,?,?,?,?,?)",params![name,a.key(),cmd,digest_string(&body),meta.dev().to_string(),meta.ino().to_string(),dir.to_str().context("IO_ERROR: non-UTF8 export directory")?,tmp])?;
    let published = fs::hard_link(&temp, &path);
    File::open(&dir)?.sync_all()?;
    finish_shims(ctx)?;
    published
        .context("SHIM_CONFLICT: could not publish shim without replacing an existing file")?;
    let result = json!({"name":name,"path":path});
    crate::transactions::receipt(&ctx.db, &result)?;
    Ok(result)
}
pub(super) fn gc(ctx: &Context, p: &Value) -> Result<Value> {
    let dry = yes(p, "dry_run");
    let reviewed = p.get("_impact");
    if let Some(impact) = reviewed {
        ensure!(
            !dry && &gc(ctx, &json!({"dry_run":true}))? == impact,
            "PLAN_STALE: garbage collection candidates changed"
        );
    }
    let mut keep: HashMap<String, HashSet<String>> = HashMap::new();
    let settings = ctx.settings()?;
    let retention = settings
        .get("manager")
        .and_then(|g| g.get("retain_previous_revisions"))
        .and_then(toml::Value::as_integer)
        .unwrap_or(2)
        .max(2) as usize;
    for i in load_all(ctx)? {
        let key = i.active.key();
        let set = keep.entry(key.clone()).or_default();
        set.insert(i.active.revision.clone());
        let mut s = ctx.db.prepare(
            "SELECT revision FROM e_history WHERE key=? GROUP BY revision ORDER BY MAX(seq) DESC",
        )?;
        for rev in s.query_map([key], |r| r.get::<_, String>(0))? {
            if set.len() > retention {
                break;
            }
            set.insert(rev?);
        }
    }
    let mut s = ctx
        .db
        .prepare("SELECT key,revision FROM e_revisions ORDER BY key,revision")?;
    let rows = s
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut items = Vec::new();
    for (key, rev) in rows {
        if keep.get(&key).is_some_and(|set| set.contains(&rev)) {
            continue;
        }
        if let Some(impact) = reviewed
            && !impact["items"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|entry| {
                    entry["key"] == key && entry["revision"] == rev && entry["status"] == "eligible"
                })
        {
            continue;
        }
        let Some(_lease) = lease(ctx, &key, &rev, true)? else {
            items.push(json!({"key":key,"revision":rev,"status":"busy"}));
            continue;
        };
        let (uuid, name) = parse_key(&key)?;
        let dir = ctx.data.join("packages").join(uuid).join(name).join(&rev);
        if !dry {
            remove_owned_tree(&ctx.data, &dir)?;
            ctx.db.execute(
                "DELETE FROM e_revisions WHERE key=? AND revision=?",
                params![key, rev],
            )?;
        }
        items.push(json!({"key":key,"revision":rev,"status":if dry{"eligible"}else{"removed"}}));
    }
    let cache = registry::gc_cache(ctx, dry)?;
    let result = json!({"items":items,"cache":cache,"dry_run":dry});
    if !dry {
        crate::transactions::receipt(&ctx.db, &result)?;
    }
    Ok(result)
}
pub(super) fn doctor(ctx: &Context, p: &Value) -> Result<Value> {
    let result: String = ctx.db.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if result != "ok" {
        return Ok(
            json!({"healthy":false,"database":"unreadable","error":result,"recovery":crate::diagnostics::RECOVERY,"items":[],"shims":[]}),
        );
    }
    let installed = if let Some(id) = p["id"].as_str() {
        vec![lookup(ctx, id)?]
    } else {
        load_all(ctx)?
    };
    let selected = p["id"]
        .as_str()
        .and_then(|_| installed.first())
        .map(|i| i.active.key());
    let mut items = Vec::new();
    let paths =
        crate::diagnostics::path_report(&ctx.config, &ctx.data, &ctx.state, &ctx.cache, &ctx.bin);
    let mut sources = registry::diagnose_bindings(ctx)?;
    if p["id"].is_string() {
        sources.retain(|s| installed.iter().any(|i| s["uuid"] == i.active.uuid));
    }
    let mut ok = result == "ok"
        && crate::diagnostics::paths_healthy(&paths)
        && sources.iter().all(|s| s["binding_matches"] == true);
    for i in installed {
        let a = i.active;
        let err = verify(ctx, &a).err().map(|e| e.to_string());
        let deps = runtime::missing(&a.typed()?);
        let source = if a.uuid == DEV_UUID {
            json!({"uuid":DEV_UUID,"status":"dev","binding_matches":true})
        } else {
            sources
                .iter()
                .find(|s| s["uuid"] == a.uuid)
                .cloned()
                .unwrap_or_else(
                    || json!({"uuid":a.uuid,"status":"missing","binding_matches":false}),
                )
        };
        ok &= err.is_none() && deps.is_empty() && source["binding_matches"] == true;
        items.push(json!({"id":a.id(ctx).unwrap_or_else(|_| a.key()),"revision":a.revision,"integrity_error":err,"missing_dependencies":deps,"source":source}));
    }
    let mut launchers = Vec::new();
    for s in entries(ctx)? {
        if selected.as_ref().is_some_and(|key| *key != s.key) {
            continue;
        }
        let path = s.dir.join(&s.name);
        let intact = matches_shim(&s, &path)?;
        let executable = runtime::executable(&path);
        ok &= intact && executable;
        launchers.push(
            json!({"name":s.name,"key":s.key,"command":s.command,"path":path,"intact":intact,"executable":executable}),
        );
    }
    let dispatcher = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("kern"))
        .find(|path| runtime::executable(path));
    let needs_dispatcher = !launchers.is_empty() && dispatcher.is_none();
    ok &= !needs_dispatcher;
    Ok(
        json!({"healthy":ok,"database":result,"recovery":(result!="ok").then_some(crate::diagnostics::RECOVERY),"paths":paths,"sources":sources,"items":items,"shims":launchers,"dispatcher":{"available":dispatcher.is_some(),"path":dispatcher,"hint":needs_dispatcher.then_some("Put the directory containing the Kern executable on PATH.")}}),
    )
}
