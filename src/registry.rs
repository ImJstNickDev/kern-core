//! Trusted source bindings, catalog snapshots and per-package Git resolution.
mod cache_gc;
pub use cache_gc::gc_cache;
mod formats;
mod resolver;
#[cfg(test)]
mod tests;
mod transport;
use crate::{Context, Result};
use anyhow::{Context as _, anyhow, bail, ensure};
pub use formats::*;
pub(crate) use resolver::unpack_verified_archive;
pub use resolver::{Candidate, materialize, recheck, resolve};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};
pub(crate) use transport::validated_git_payload;
use transport::{Source, cache_dir};

#[derive(Clone, Copy)]
pub struct Limits {
    pub artifact_bytes: u64,
    pub payload_bytes: u64,
    pub files: usize,
    pub timeout_seconds: u64,
}
pub(crate) fn check_artifact_cache(ctx: &Context) -> Result<()> {
    cache_gc::check_chain(&ctx.cache, &ctx.cache.join("artifacts"))
}
pub fn limits(ctx: &Context) -> Result<Limits> {
    let s = ctx.settings()?;
    let val = |section: &str, key: &str, default: i64| -> Result<u64> {
        let n = s
            .get(section)
            .and_then(|v| v.get(key))
            .map(|v| {
                v.as_integer()
                    .filter(|v| *v > 0)
                    .context("INVALID_PARAMS: limit must be a positive integer")
            })
            .transpose()?
            .unwrap_or(default);
        Ok(n as u64)
    };
    Ok(Limits {
        artifact_bytes: val("limits", "max_artifact_bytes", 268435456)?,
        payload_bytes: val("limits", "max_payload_bytes", 536870912)?,
        files: val("limits", "max_package_files", 10000)?.try_into()?,
        timeout_seconds: val("network", "timeout_seconds", 60)?,
    })
}

#[derive(Debug, Serialize, Deserialize)]
struct Snapshot {
    doc: RegistryDoc,
    commit: String,
    refs: BTreeMap<String, String>,
    records: Vec<Index>,
}
#[derive(Debug, Serialize, Deserialize)]
struct Repository {
    alias: String,
    source: Source,
    branch: String,
    enabled: bool,
    removed: bool,
    stale: bool,
    checked: i64,
    error: Option<String>,
    snapshot: Snapshot,
}
impl Repository {
    fn uuid(&self) -> &str {
        &self.snapshot.doc.registry.id
    }
    fn info(&self) -> Value {
        json!({"uuid":self.uuid(),"alias":self.alias,"url":self.source.url,"auth":self.source.auth,"asset_auth":self.source.asset_auth,"account":self.source.account,"catalog_branch":self.branch,"catalog_ref":format!("refs/heads/{}",self.branch),"catalog_commit":self.snapshot.commit,"enabled":self.enabled,"removed":self.removed,"stale":self.stale,"last_refresh":self.checked,"error":self.error,"publisher":self.snapshot.doc.registry.maintainer,"name":self.snapshot.doc.registry.name,"description":self.snapshot.doc.registry.description,"packages":self.snapshot.records.len(),"status":if self.removed{"removed"}else if !self.enabled{"disabled"}else if self.stale{"stale"}else{"ready"} })
    }
}
pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS repositories(uuid TEXT PRIMARY KEY,alias TEXT NOT NULL UNIQUE,origin TEXT NOT NULL,auth TEXT NOT NULL,record TEXT NOT NULL); CREATE TABLE IF NOT EXISTS release_ledger(uuid TEXT NOT NULL REFERENCES repositories(uuid),name TEXT NOT NULL,version TEXT NOT NULL,release TEXT NOT NULL,raw_tag TEXT,PRIMARY KEY(uuid,name,version));")?;
    Ok(())
}
fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn arg<'a>(p: &'a Value, k: &str) -> Result<&'a str> {
    p[k].as_str()
        .ok_or_else(|| anyhow!("INVALID_PARAMS: missing {k}"))
}
fn enabled(repo: &Repository) -> Result<()> {
    ensure!(
        !repo.removed && repo.enabled,
        "REPOSITORY_DISABLED: source {} is disabled or removed",
        repo.alias
    );
    Ok(())
}
fn by_alias(ctx: &Context, alias: &str) -> Result<Repository> {
    let data: String = ctx
        .db
        .query_row(
            "SELECT record FROM repositories WHERE alias=?",
            [alias],
            |row| row.get(0),
        )
        .optional()?
        .context("PACKAGE_NOT_FOUND: repository alias not found")?;
    Ok(serde_json::from_str(&data)?)
}
pub fn alias(ctx: &Context, uuid: &str) -> Result<String> {
    ctx.db
        .query_row("SELECT alias FROM repositories WHERE uuid=?", [uuid], |r| {
            r.get(0)
        })
        .optional()?
        .context("PACKAGE_NOT_FOUND: repository UUID not found")
}
pub(crate) fn diagnose_bindings(ctx: &Context) -> Result<Vec<Value>> {
    let mut statement = ctx
        .db
        .prepare("SELECT uuid,alias,origin,auth,record FROM repositories ORDER BY alias")?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
        ))
    })?;
    rows.map(|row| {
        let (uuid,alias,origin,auth,record) = row?;
        let r: Repository = serde_json::from_str(&record)?;
        let matches = r.uuid() == uuid && r.alias == alias && r.source.url == origin && r.source.auth == auth;
        Ok(json!({"uuid":uuid,"alias":alias,"origin":origin,"auth":auth,"binding_matches":matches,"status":r.info()["status"]}))
    }).collect()
}
/// Read the cached publication through the original UUID, including tombstoned sources.
pub(crate) fn bound_catalog(ctx: &Context, uuid: &str, name: &str, branch: &str) -> Result<Value> {
    let raw: String = ctx.db.query_row(
        "SELECT record FROM repositories WHERE uuid=?",
        [uuid],
        |r| r.get(0),
    )?;
    let repo: Repository = serde_json::from_str(&raw)?;
    let index = repo
        .snapshot
        .records
        .iter()
        .find(|i| i.package.name == name);
    let publication = if repo.removed {
        "removed"
    } else if !repo.enabled {
        "disabled"
    } else if repo.stale {
        "stale"
    } else if index.is_some() {
        "published"
    } else {
        "unpublished"
    };
    let releases = index.map_or(&[][..], |i| i.releases.as_slice());
    let mut source = repo.info();
    source["observed_head"] = json!(repo.snapshot.refs.get(&format!("heads/{branch}")));
    Ok(
        json!({"publication":publication,"source":source,"releases":releases,"metadata":index.map(|i| &i.package)}),
    )
}
/// Retain the last accepted metadata for versions withdrawn from the current catalog.
pub(crate) fn known_releases(ctx: &Context, uuid: &str, name: &str) -> Result<Vec<Release>> {
    let mut stmt = ctx
        .db
        .prepare("SELECT release FROM release_ledger WHERE uuid=? AND name=?")?;
    let mut releases = stmt
        .query_map(params![uuid, name], |row| row.get::<_, String>(0))?
        .map(|r| Ok(serde_json::from_str::<Release>(&r?)?))
        .collect::<Result<Vec<_>>>()?;
    releases.sort_by_cached_key(|r| {
        std::cmp::Reverse(semver::Version::parse(&r.version).expect("validated version"))
    });
    Ok(releases)
}
fn all(ctx: &Context) -> Result<Vec<Repository>> {
    let mut q = ctx
        .db
        .prepare("SELECT record FROM repositories ORDER BY alias")?;
    let rows = q.query_map([], |r| r.get::<_, String>(0))?;
    rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
}
fn save(db: &Connection, repo: &Repository) -> Result<()> {
    db.execute("INSERT INTO repositories VALUES(?1,?2,?3,?4,?5) ON CONFLICT(uuid) DO UPDATE SET alias=excluded.alias,record=excluded.record",params![repo.uuid(),repo.alias,repo.source.url,repo.source.auth,serde_json::to_string(repo)?])?;
    Ok(())
}
fn load(cache: &Path, branch: &str) -> Result<Snapshot> {
    let refs = transport::refs(cache)?;
    let commit = refs
        .get(&format!("heads/{branch}"))
        .context("CATALOG_INVALID: catalog branch unavailable")?
        .clone();
    transport::resolve_obj(cache, &commit, "commit")?;
    let doc = parse_registry(&transport::blob(
        cache,
        &commit,
        "registry.toml",
        1024 * 1024,
    )?)?;
    let tree = transport::resolve_obj(cache, &format!("{commit}:{}", doc.index.path), "tree");
    let mut records = vec![];
    match tree {
        Ok(tree) => {
            let mut total = 0u64;
            for e in transport::entries(cache, &tree, false, 10000)? {
                ensure!(
                    e.mode == "100644",
                    "CATALOG_INVALID: catalog entry must be ordinary TOML"
                );
                let name = e
                    .name
                    .strip_suffix(".toml")
                    .context("CATALOG_INVALID: index contains a non-TOML entry")?;
                total = total
                    .checked_add(e.size)
                    .context("CATALOG_INVALID: catalog size overflow")?;
                ensure!(
                    e.size <= 1024 * 1024 && total <= 32 * 1024 * 1024,
                    "CATALOG_INVALID: catalog exceeds metadata limit"
                );
                records.push(parse_index(
                    name,
                    &transport::blob(cache, &tree, &e.name, 1024 * 1024)?,
                )?);
            }
        }
        Err(_) => {
            // Git cannot represent an empty directory in a normal working tree. A completely absent
            // index is an empty catalog; an index of the wrong object type still invalidates it.
            ensure!(
                !transport::root_entry_exists(cache, &commit, &doc.index.path)?,
                "CATALOG_INVALID: index is not a tree"
            );
        }
    }
    validate_paths(&records)?;
    Ok(Snapshot {
        doc,
        commit,
        refs,
        records,
    })
}
fn ledger(db: &Connection, cache: &Path, repo: &Repository, persist: bool) -> Result<()> {
    // A publisher may remove an old version from its index. Its tag binding remains permanent.
    let mut old_tags = db.prepare(
        "SELECT release,raw_tag FROM release_ledger WHERE uuid=? AND raw_tag IS NOT NULL",
    )?;
    for row in old_tags.query_map([repo.uuid()], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (raw_release, raw_tag) = row?;
        let old: Release = serde_json::from_str(&raw_release)?;
        ensure!(
            repo.snapshot
                .refs
                .get(&format!("tags/{}", old.tag))
                .is_none_or(|r| r == &raw_tag),
            "IMMUTABLE_RELEASE_CHANGED: previously observed tag {} changed",
            old.tag
        );
    }
    drop(old_tags);
    if persist {
        db.execute_batch("CREATE TABLE IF NOT EXISTS release_observations(uuid TEXT NOT NULL REFERENCES repositories(uuid),name TEXT NOT NULL,version TEXT NOT NULL,release TEXT NOT NULL,raw_tag TEXT NOT NULL,observed INTEGER NOT NULL,PRIMARY KEY(uuid,name,version,release,raw_tag));")?;
    }
    for index in &repo.snapshot.records {
        for release in &index.releases {
            let row:Option<(String,Option<String>)>=db.query_row("SELECT release,raw_tag FROM release_ledger WHERE uuid=? AND name=? AND version=?",params![repo.uuid(),index.package.name,release.version],|row|Ok((row.get(0)?,row.get(1)?))).optional()?;
            let raw = repo.snapshot.refs.get(&format!("tags/{}", release.tag));
            ensure!(
                raw.is_some() || row.is_some(),
                "CATALOG_INVALID: newly declared release tag {} is missing",
                release.tag
            );
            if let Some(raw) = raw {
                let commit = transport::resolve_obj(cache, &format!("{raw}^{{commit}}"), "commit")?;
                ensure!(
                    commit == release.commit,
                    "IMMUTABLE_RELEASE_CHANGED: {} does not point to its declared commit",
                    release.tag
                );
            }
            let mut known_raw = raw.cloned();
            if let Some((body, previous)) = row {
                let mut old: Release = serde_json::from_str(&body)?;
                let mut updated = release.clone();
                old.yanked = updated.yanked;
                ensure!(
                    old.artifacts.iter().all(|a| updated.artifacts.contains(a))
                        && old.platforms.iter().all(|p| updated.platforms.contains(p))
                        && updated
                            .platforms
                            .iter()
                            .filter(|p| !old.platforms.contains(p))
                            .all(|p| updated.artifacts.iter().any(|a| &a.platform == p)),
                    "IMMUTABLE_RELEASE_CHANGED: published artifact or platform changed"
                );
                old.artifacts.clear();
                updated.artifacts.clear();
                old.platforms.clear();
                updated.platforms.clear();
                ensure!(
                    old == updated
                        && (raw.is_none() || previous.is_none() || raw == previous.as_ref()),
                    "IMMUTABLE_RELEASE_CHANGED: published release metadata or Git tag changed"
                );
                known_raw = known_raw.or(previous);
            }
            if persist {
                db.execute(
                    "INSERT OR IGNORE INTO release_observations VALUES(?,?,?,?,?,?)",
                    params![
                        repo.uuid(),
                        index.package.name,
                        release.version,
                        serde_json::to_string(release)?,
                        known_raw.as_deref().unwrap_or(""),
                        now()
                    ],
                )?;
                db.execute("INSERT INTO release_ledger VALUES(?,?,?,?,?) ON CONFLICT(uuid,name,version) DO UPDATE SET release=excluded.release,raw_tag=excluded.raw_tag",params![repo.uuid(),index.package.name,release.version,serde_json::to_string(release)?,known_raw])?;
            }
        }
    }
    Ok(())
}
fn accept(ctx: &Context, cache: &Path, repo: &Repository, record_result: bool) -> Result<()> {
    cache_gc::mark(cache, &format!("git-{}", repo.uuid()))?;
    // A failed refresh may replace tracking refs. These anchors preserve objects in the last accepted snapshot.
    transport::retain_objects(cache, repo.snapshot.refs.values())?;
    let tx = ctx.db.unchecked_transaction()?;
    save(&tx, repo)?;
    ledger(&tx, cache, repo, true)?;
    if record_result {
        crate::transactions::receipt(&tx, &repo.info())?;
    }
    tx.commit()?;
    Ok(())
}
fn validate_binding(ctx: &Context, repo: &Repository) -> Result<()> {
    ensure!(
        repo.uuid() != "00000000-0000-4000-8000-000000000001",
        "REGISTRY_ID_CONFLICT: registry UUID reserved for development snapshots"
    );
    let alias_owner: Option<String> = ctx
        .db
        .query_row(
            "SELECT uuid FROM repositories WHERE alias=?",
            [&repo.alias],
            |r| r.get(0),
        )
        .optional()?;
    ensure!(
        alias_owner.as_deref().is_none_or(|u| u == repo.uuid()),
        "REGISTRY_ID_CONFLICT: alias belongs to another registry"
    );
    let existing: Option<(String, String, String)> = ctx
        .db
        .query_row(
            "SELECT origin,auth,record FROM repositories WHERE uuid=?",
            [repo.uuid()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((url, auth, data)) = existing {
        ensure!(
            url == repo.source.url && auth == repo.source.auth,
            "REGISTRY_ID_CONFLICT: registry UUID bound to a different origin or transport"
        );
        let old: Repository = serde_json::from_str(&data)?;
        ensure!(
            old.removed,
            "REGISTRY_ID_CONFLICT: source already registered"
        );
    }
    Ok(())
}
fn proposed(ctx: &Context, cache: &Path, p: &Value) -> Result<Repository> {
    let alias = arg(p, "alias")?;
    ensure!(
        valid_id(alias) && alias != "dev",
        "INVALID_PARAMS: invalid or reserved registry alias"
    );
    let url = arg(p, "url")?;
    let auth = p["auth"].as_str().unwrap_or_else(|| {
        if url.starts_with("https://") {
            "public"
        } else if url.starts_with("ssh://") || !url.starts_with('/') && url.contains(':') {
            "ssh"
        } else {
            "local"
        }
    });
    let mut source = Source::new(url, auth, p["asset_auth"].as_str())?;
    ensure!(
        source.auth == "local" || p["offline"] != true,
        "NETWORK_ERROR: network access disabled in offline mode"
    );
    source.account = p["expected_account"]
        .as_str()
        .or(p["account"].as_str())
        .map(str::to_owned);
    let secs = limits(ctx)?.timeout_seconds;
    source.verify_git_account(secs)?;
    let branch = p["catalog_branch"].as_str().unwrap_or("main");
    transport::fetch(cache, &source, branch, secs)?;
    let snapshot = load(cache, branch)?;
    let r = Repository {
        alias: alias.into(),
        source,
        branch: branch.into(),
        enabled: true,
        removed: false,
        stale: false,
        checked: now(),
        error: None,
        snapshot,
    };
    validate_binding(ctx, &r)?;
    ledger(&ctx.db, cache, &r, false)?;
    Ok(r)
}
pub fn plan(ctx: &Context, method: &str, p: &Value) -> Result<Value> {
    let mut result = p.clone();
    if method == "repositories.add" {
        let parent = ctx.cache.join("git");
        cache_gc::check_chain(&ctx.cache, &parent)?;
        crate::private_dir(&parent)?;
        let tmp = cache_gc::temporary(&parent, "review")?;
        let r = proposed(ctx, tmp.path(), p)?;
        result["uuid"] = json!(r.uuid());
        result["catalog_commit"] = json!(r.snapshot.commit);
        result["publisher"] = json!(r.snapshot.doc.registry.maintainer);
        result["origin"] = json!(r.source.url);
        result["url"] = json!(r.source.url);
        result["auth"] = json!(r.source.auth);
        result["account"] = json!(r.source.account);
    } else if p["all"] != true {
        let r = by_alias(ctx, arg(p, "alias")?)?;
        result["uuid"] = json!(r.uuid());
        result["catalog_commit"] = json!(r.snapshot.commit);
    }
    Ok(result)
}
pub fn refresh(ctx: &Context, alias: &str) -> Result<Value> {
    refresh_one(ctx, alias, false)
}
fn refresh_one(ctx: &Context, alias: &str, record_result: bool) -> Result<Value> {
    let mut r = by_alias(ctx, alias)?;
    enabled(&r)?;
    let cache = cache_dir(ctx, r.uuid())?;
    crate::private_dir(&ctx.cache.join("git"))?;
    let secs = limits(ctx)?.timeout_seconds;
    let result = (|| {
        r.source.verify_git_account(secs)?;
        transport::fetch(&cache, &r.source, &r.branch, secs)?;
        let s = load(&cache, &r.branch)?;
        ensure!(
            s.doc.registry.id == r.uuid(),
            "REGISTRY_ID_CONFLICT: source changed its UUID"
        );
        let refreshed = Repository {
            snapshot: s,
            stale: false,
            checked: now(),
            error: None,
            ..r
        };
        accept(ctx, &cache, &refreshed, record_result)?;
        Ok(refreshed.info())
    })();
    if let Err(e) = &result {
        let mut previous = by_alias(ctx, alias)?;
        previous.stale = true;
        previous.checked = now();
        previous.error = Some(e.to_string());
        save(&ctx.db, &previous)?;
    }
    result
}
fn package_info(r: &Repository, i: &Index) -> Value {
    json!({"id":format!("{}/{}",r.alias,i.package.name),"name":i.package.name,"uuid":r.uuid(),"registry_id":r.uuid(),"alias":r.alias,"repo":r.alias,"description":i.package.description,"category":i.package.category,"tags":i.package.tags,"path":i.package.path,"tracking":i.tracking,"releases":i.releases,"status":if r.stale{"stale"}else{"available"},"origin":r.source.url,"publisher":r.snapshot.doc.registry.maintainer,"permissions_notice":"Declared package permissions are informational. Utilities run with your user privileges."})
}
fn package(ctx: &Context, id: &str) -> Result<(Repository, Index)> {
    let (alias, name) = id.split_once('/').map_or((None, id), |(a, n)| (Some(a), n));
    ensure!(
        valid_id(name) && alias.is_none_or(valid_id),
        "INVALID_PARAMS: invalid package ID"
    );
    let repos = if let Some(a) = alias {
        let r = by_alias(ctx, a)?;
        enabled(&r)?;
        vec![r]
    } else {
        all(ctx)?
    };
    let mut found = Vec::new();
    for r in repos {
        if r.enabled
            && !r.removed
            && let Some(i) = r
                .snapshot
                .records
                .iter()
                .find(|i| i.package.name == name)
                .cloned()
        {
            found.push((r, i));
        }
    }
    ensure!(
        found.len() < 2,
        "AMBIGUOUS_PACKAGE: {}",
        found
            .iter()
            .map(|(r, i)| format!("{}/{}", r.alias, i.package.name))
            .collect::<Vec<_>>()
            .join(", ")
    );
    found
        .pop()
        .context("PACKAGE_NOT_FOUND: package absent from available catalogs")
}
pub(crate) fn page(items: Vec<Value>, p: &Value) -> Result<Value> {
    let skip = match &p["cursor"] {
        Value::Null => 0,
        Value::String(s) if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) => {
            // Every character is a digit. Overflow is past the end of any in-memory page.
            s.parse::<usize>().unwrap_or(usize::MAX)
        }
        _ => bail!("INVALID_PARAMS: invalid cursor"),
    };
    let limit = match &p["limit"] {
        Value::Null => 100,
        n => n
            .as_u64()
            .filter(|n| (1..=1000).contains(n))
            .context("INVALID_PARAMS: limit must be 1 through 1000")? as usize,
    };
    let end = skip.saturating_add(limit).min(items.len());
    let next = (end < items.len()).then(|| end.to_string());
    Ok(json!({"items":items.get(skip..end).unwrap_or(&[]),"next_cursor":next}))
}
pub fn call(ctx: &Context, method: &str, p: &Value) -> Result<Value> {
    match method {
        "repositories.list" => page(
            all(ctx)?
                .iter()
                .filter(|r| !r.removed)
                .map(Repository::info)
                .collect(),
            p,
        ),
        "repositories.info" => Ok(by_alias(ctx, arg(p, "alias")?)?.info()),
        "repositories.doctor" => {
            let mut r = by_alias(ctx, arg(p, "alias")?)?;
            enabled(&r)?;
            if p["offline"] == true {
                return Ok(
                    json!({"repository":r.info(),"offline":true,"cache_available":cache_dir(ctx,r.uuid())?.join("HEAD").exists()}),
                );
            }
            let secs = limits(ctx)?.timeout_seconds;
            r.source.verify_git_account(secs)?;
            transport::probe(&r.source, &r.branch, secs)?;
            Ok(json!({"repository":r.info(),"access":"ok"}))
        }
        "repositories.add" => {
            ensure!(
                p["trust"] == true,
                "TRUST_REQUIRED: explicit repository trust required"
            );
            let expected = arg(p, "uuid")?;
            let cache = cache_dir(ctx, expected)?;
            let r = proposed(ctx, &cache, p)?;
            ensure!(
                r.uuid() == expected
                    && p["catalog_commit"] == r.snapshot.commit
                    && p["origin"] == r.source.url,
                "PLAN_STALE: reviewed origin or catalog changed"
            );
            accept(ctx, &cache, &r, true)?;
            Ok(r.info())
        }
        "repositories.refresh" => {
            ensure!(
                p["offline"] != true,
                "NETWORK_ERROR: refresh unavailable in offline mode"
            );
            if p["all"] == true {
                let mut items = Vec::new();
                let mut failed = 0;
                for r in all(ctx)?.into_iter().filter(|r| r.enabled && !r.removed) {
                    match refresh(ctx, &r.alias) {
                        Ok(r) => items.push(r),
                        Err(e) => {
                            failed += 1;
                            items.push(json!({"alias":r.alias,"error":{"code":crate::error_code(&e),"message":e.to_string()}}));
                        }
                    }
                }
                let result = json!({"items":items,"failed":failed,"partial_failure":failed>0});
                crate::transactions::receipt(&ctx.db, &result)?;
                Ok(result)
            } else {
                refresh_one(ctx, arg(p, "alias")?, true)
            }
        }
        "repositories.remove"
        | "repositories.enable"
        | "repositories.disable"
        | "repositories.rename" => {
            let mut r = by_alias(ctx, arg(p, "alias")?)?;
            ensure!(
                !r.removed,
                "REPOSITORY_DISABLED: source has been removed; add it again with explicit trust"
            );
            match method {
                "repositories.remove" => {
                    r.removed = true;
                    r.enabled = false;
                }
                "repositories.enable" => r.enabled = true,
                "repositories.disable" => r.enabled = false,
                _ => {
                    let a = arg(p, "new_alias")?;
                    ensure!(
                        valid_id(a) && a != "dev",
                        "INVALID_PARAMS: invalid or reserved alias"
                    );
                    let taken = ctx
                        .db
                        .query_row(
                            "SELECT 1 FROM repositories WHERE alias=? AND uuid!=?",
                            params![a, r.uuid()],
                            |_| Ok(()),
                        )
                        .optional()?;
                    ensure!(taken.is_none(), "REGISTRY_ID_CONFLICT: alias already used");
                    r.alias = a.into();
                }
            }
            let result = r.info();
            let tx = ctx.db.unchecked_transaction()?;
            save(&tx, &r)?;
            crate::transactions::receipt(&tx, &result)?;
            tx.commit()?;
            Ok(result)
        }
        "packages.info" | "packages.versions" => {
            let (r, i) = package(ctx, arg(p, "id")?)?;
            if method == "packages.info" {
                let mut info = package_info(&r, &i);
                let mut selector = p.clone();
                selector["cached"] = json!(true);
                let candidate = resolve(ctx, arg(p, "id")?, &selector).ok();
                let (commit, path) = candidate
                    .as_ref()
                    .map_or((r.snapshot.commit.as_str(), i.package.path.as_str()), |c| {
                        (c.commit.as_str(), c.path.as_str())
                    });
                let cache = cache_dir(ctx, r.uuid())?;
                info["preview_commit"] = json!(commit);
                info["source"] = json!({"url":r.source.url,"auth":r.source.auth,"asset_auth":r.source.asset_auth,"trusted":true});
                let manifest =
                    transport::blob(&cache, commit, &format!("{path}/package.toml"), 1024 * 1024)
                        .ok()
                        .and_then(|b| parse_manifest(&b).ok());
                info["manifest"] = json!(manifest);
                let readme=transport::blob(&cache,commit,&format!("{path}/README.md"),256*1024).ok().map(|b|String::from_utf8_lossy(&b).chars().filter(|c|matches!(c,'\n'|'\t')||!c.is_control()&&!matches!(*c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')).collect::<String>());
                info["readme"] = json!(readme);
                Ok(info)
            } else {
                let mut releases = i.releases;
                releases.sort_by_key(|v| {
                    std::cmp::Reverse(
                        semver::Version::parse(&v.version).expect("validated version"),
                    )
                });
                let mut out = page(releases.into_iter().map(|r| json!(r)).collect(), p)?;
                out["id"] = json!(format!("{}/{}", r.alias, i.package.name));
                out["branches"] = json!(i.tracking.branches);
                Ok(out)
            }
        }
        "packages.search" => {
            let query = p["query"].as_str().unwrap_or("").to_lowercase();
            let mut items = Vec::new();
            for r in all(ctx)?.into_iter().filter(|r| {
                r.enabled && !r.removed && p["repo"].as_str().is_none_or(|a| r.alias == a)
            }) {
                for i in &r.snapshot.records {
                    let pkg = &i.package;
                    if p["category"].as_str().is_none_or(|s| s == pkg.category)
                        && p["tag"]
                            .as_str()
                            .is_none_or(|s| pkg.tags.iter().any(|t| t == s))
                        && [pkg.name.as_str(), &pkg.description, &pkg.category, &r.alias]
                            .into_iter()
                            .chain(pkg.tags.iter().map(String::as_str))
                            .any(|s| s.to_lowercase().contains(&query))
                    {
                        items.push(package_info(&r, i));
                    }
                }
            }
            page(items, p)
        }
        _ => bail!("METHOD_NOT_FOUND: unknown repository operation"),
    }
}
pub(crate) fn has_cached_objects(ctx: &Context, uuid: &str) -> Result<bool> {
    Ok(cache_dir(ctx, uuid)?.join("HEAD").try_exists()?)
}
pub fn is_ancestor(ctx: &Context, uuid: &str, old: &str, new: &str) -> Result<bool> {
    transport::is_ancestor(&cache_dir(ctx, uuid)?, old, new)
}
