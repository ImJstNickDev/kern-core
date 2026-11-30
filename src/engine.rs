//! Installed state and immutable snapshot publication. Callers hold the manager
//! lock for queries/mutations. Runtime acquires it only while taking its lease.
use crate::{Context, Result, payload, registry};
use anyhow::{Context as _, anyhow, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use uuid::Uuid;

mod maintenance;
mod runtime;

#[cfg(test)]
mod tests;

const DEV_UUID: &str = "00000000-0000-4000-8000-000000000001";

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(include_str!("engine/schema.sql"))?;
    Ok(())
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
struct Policy {
    kind: String,
    selector: String,
    distribution: String,
    prerelease: bool,
}
#[derive(Clone, Serialize, Deserialize)]
struct Active {
    uuid: String,
    name: String,
    revision: String,
    digest: String,
    commit: String,
    tree: String,
    #[serde(default)]
    raw_tag: Option<String>,
    #[serde(default)]
    artifact: Option<registry::Artifact>,
    source_ref: String,
    package_path: String,
    version: String,
    policy: Policy,
    manifest: Value,
}
impl Active {
    fn key(&self) -> String {
        format!("{}/{}", self.uuid, self.name)
    }
    fn dir(&self, ctx: &Context) -> PathBuf {
        ctx.data
            .join("packages")
            .join(&self.uuid)
            .join(&self.name)
            .join(&self.revision)
    }
    fn payload(&self, ctx: &Context) -> PathBuf {
        self.dir(ctx).join("payload")
    }
    fn alias(&self, ctx: &Context) -> Result<String> {
        if self.uuid == DEV_UUID {
            Ok("dev".into())
        } else {
            registry::alias(ctx, &self.uuid)
        }
    }
    fn id(&self, ctx: &Context) -> Result<String> {
        Ok(format!("{}/{}", self.alias(ctx)?, self.name))
    }
    fn typed(&self) -> Result<registry::Manifest> {
        Ok(serde_json::from_value(self.manifest.clone())?)
    }
}
#[derive(Clone)]
struct Installed {
    active: Active,
    hold: bool,
    generation: i64,
}

fn load_all(ctx: &Context) -> Result<Vec<Installed>> {
    load_entries(ctx, None, false)
}
fn load_entries(ctx: &Context, name: Option<&str>, retained: bool) -> Result<Vec<Installed>> {
    let mut s=ctx.db.prepare("SELECT COALESCE(active,(SELECT h.active FROM e_history h WHERE h.key=i.key ORDER BY seq DESC LIMIT 1)),hold,generation
        FROM e_install i WHERE (?1 IS NULL OR SUBSTR(key,INSTR(key,'/')+1)=?1) AND (active IS NOT NULL OR ?2) ORDER BY key")?;
    let rows = s.query_map(params![name, retained], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, bool>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    rows.map(|row| {
        let (a, hold, generation) = row?;
        Ok(Installed {
            active: serde_json::from_str(&a)?,
            hold,
            generation,
        })
    })
    .collect()
}

fn lookup(ctx: &Context, id: &str) -> Result<Installed> {
    resolve_installed(ctx, id, false)
}
fn resolve_installed(ctx: &Context, id: &str, retained: bool) -> Result<Installed> {
    let mut matches = Vec::new();
    let name = id.rsplit('/').next().unwrap_or(id);
    for inst in load_entries(ctx, Some(name), retained)? {
        let a = &inst.active;
        if id == a.name || id == a.key() || id == a.id(ctx)? {
            matches.push(inst);
        }
    }
    match matches.len() {
        1 => Ok(matches.remove(0)),
        0 => bail!("PACKAGE_NOT_FOUND: {id}"),
        _ => bail!(
            "AMBIGUOUS_PACKAGE: {}",
            matches
                .iter()
                .map(|i| i.active.id(ctx))
                .collect::<Result<Vec<_>>>()?
                .join(", ")
        ),
    }
}
fn find_key(ctx: &Context, key: &str) -> Result<Option<Installed>> {
    Ok(load_all(ctx)?.into_iter().find(|i| i.active.key() == key))
}
fn generation(ctx: &Context, key: &str) -> Result<i64> {
    Ok(ctx
        .db
        .query_row("SELECT generation FROM e_install WHERE key=?", [key], |r| {
            r.get(0)
        })
        .optional()?
        .unwrap_or(0))
}
fn field<'a>(p: &'a Value, key: &str) -> Result<&'a str> {
    p.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("INVALID_PARAMS: {key} required"))
}
fn yes(p: &Value, key: &str) -> bool {
    p.get(key).and_then(Value::as_bool).unwrap_or(false)
}
fn observed(ctx: &Context, key: &str, branch: &str) -> Result<Option<String>> {
    Ok(ctx
        .db
        .query_row(
            "SELECT commit_oid FROM e_observed WHERE key=? AND branch=?",
            params![key, branch],
            |r| r.get(0),
        )
        .optional()?)
}
fn observe(db: &Connection, key: &str, branch: &str, commit: &str) -> Result<()> {
    db.execute("INSERT INTO e_observed(key,branch,commit_oid) VALUES(?,?,?) ON CONFLICT(key,branch) DO UPDATE SET commit_oid=excluded.commit_oid",params![key,branch,commit])?;
    Ok(())
}
/// Keep the latest check independently from the branch baseline used to detect rewinds.
fn record_check(
    db: &Connection,
    a: &Active,
    head: &Value,
    status: &str,
    candidate: Option<&Value>,
) -> Result<()> {
    db.execute(
        "INSERT INTO e_branch_checks(key,branch,commit_oid,status,checked_at,last_good)
        VALUES(?,?,?,?,unixepoch(),?) ON CONFLICT(key,branch) DO UPDATE SET
        commit_oid=excluded.commit_oid,status=excluded.status,checked_at=excluded.checked_at,
        last_good=coalesce(excluded.last_good,e_branch_checks.last_good)",
        params![
            a.key(),
            a.policy.selector,
            head.as_str(),
            status,
            candidate.map(Value::to_string)
        ],
    )?;
    Ok(())
}

fn remember_release(db: &Connection, a: &Active, candidate: &Value) -> Result<()> {
    db.execute(
        "INSERT INTO e_release_candidates(key,policy,candidate) VALUES(?,?,?)
        ON CONFLICT(key,policy) DO UPDATE SET candidate=excluded.candidate",
        params![
            a.key(),
            serde_json::to_string(&a.policy)?,
            candidate.to_string()
        ],
    )?;
    Ok(())
}

fn cached_release(db: &Connection, a: &Active) -> Result<Value> {
    let candidate: Option<String> = db
        .query_row(
            "SELECT candidate FROM e_release_candidates
        WHERE key=? AND policy=?",
            params![a.key(), serde_json::to_string(&a.policy)?],
            |r| r.get(0),
        )
        .optional()?;
    Ok(candidate
        .map(|s| serde_json::from_str(&s))
        .transpose()?
        .unwrap_or(Value::Null))
}

fn latest_check(ctx: &Context, a: &Active) -> Result<Value> {
    if a.policy.kind != "branch" {
        return Ok(Value::Null);
    }
    let row = ctx
        .db
        .query_row(
            "SELECT commit_oid,status,checked_at,last_good FROM e_branch_checks
        WHERE key=? AND branch=?",
            params![a.key(), a.policy.selector],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((commit, status, at, candidate)) = row else {
        return Ok(
            json!({"branch":a.policy.selector,"commit":observed(ctx,&a.key(),&a.policy.selector)?,"status":"unknown","checked_at":null}),
        );
    };
    Ok(
        json!({"branch":a.policy.selector,"commit":commit,"status":status,"checked_at":at,
        "cached_candidate":candidate.map(|v|serde_json::from_str::<Value>(&v)).transpose()?}),
    )
}

fn policy(c: &registry::Candidate, p: &Value) -> Policy {
    Policy {
        kind: c.policy.clone(),
        selector: c.selector.clone(),
        distribution: c.distribution.clone(),
        prerelease: yes(p, "prerelease"),
    }
}
fn selector(policy: &Policy) -> Value {
    let mut v = json!({"distribution":policy.distribution,"prerelease":policy.prerelease});
    match policy.kind.as_str() {
        "branch" => {
            v = json!({"branch":policy.selector});
        }
        "fixed" => v["version"] = json!(policy.selector),
        _ => v["release"] = json!(true),
    }
    v
}
fn catalog(ctx: &Context, a: &Active) -> Result<Value> {
    if a.uuid == DEV_UUID {
        return Ok(json!({"publication":"dev","source":null,"releases":[]}));
    }
    registry::bound_catalog(ctx, &a.uuid, &a.name, &a.policy.selector)
}

fn yanked_warnings(ctx: &Context, a: &Active) -> Result<Vec<String>> {
    if matches!(a.policy.kind.as_str(), "fixed" | "release")
        && catalog(ctx, a)?["releases"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|v| v["version"] == a.version && v["yanked"] == true)
    {
        return Ok(vec![format!(
            "Release {} is marked yanked by its publisher.",
            a.version
        )]);
    }
    Ok(Vec::new())
}

fn snapshot_info(ctx: &Context, i: &Installed) -> Result<Value> {
    let a = &i.active;
    let manifest = a.typed()?;
    let mut v = serde_json::to_value(a)?;
    v["id"] = json!(a.id(ctx)?);
    v["registry_id"] = json!(a.uuid);
    v["declared_version"] = json!(a.version);
    v["active_revision"] = json!(a.revision);
    v["installed"] = json!(true);
    v["pinned"] = json!(i.hold);
    v["tracking"] = json!({"kind":a.policy.kind,"ref":a.source_ref,"distribution":a.policy.distribution,"selector":a.policy.selector,"prerelease":a.policy.prerelease});
    v["missing_dependencies"] = json!(runtime::missing(&manifest));
    v["last_observed_commit"] = json!(observed(ctx, &a.key(), &a.policy.selector)?);
    v["last_observation"] = latest_check(ctx, a)?;
    let cached = catalog(ctx, a)?;
    let metadata = cached
        .get("metadata")
        .filter(|meta| meta.is_object())
        .unwrap_or(&a.manifest["package"]);
    for key in ["description", "category", "tags"] {
        v[key] = metadata[key].clone();
    }
    v["known_releases"] = json!(registry::known_releases(ctx, &a.uuid, &a.name)?);
    for attr in ["publication", "source", "releases"] {
        v[attr] = cached[attr].clone();
    }
    Ok(v)
}
fn guard_candidate(
    ctx: &Context,
    c: &registry::Candidate,
    inst: Option<&Installed>,
    p: &Value,
) -> Result<()> {
    if let Some(i) = inst {
        if i.hold {
            bail!("PINNED: unpin {} before continuing", i.active.id(ctx)?)
        }
        if c.policy == "branch"
            && i.active.policy.kind == "branch"
            && i.active.package_path != c.path
        {
            bail!("PATH_MIGRATION_REQUIRED: branch package path changed")
        }
        if c.policy == "release"
            && i.active.policy.kind == "release"
            && semver::Version::parse(&c.version)? < semver::Version::parse(&i.active.version)?
        {
            bail!("INCOMPATIBLE: rolling updates cannot downgrade the installed release")
        }
    }
    if c.policy == "branch" {
        let key = format!("{}/{}", c.uuid, c.name);
        if let Some(old) = observed(ctx, &key, &c.selector)?
            && old != c.commit
            && !registry::is_ancestor(ctx, &c.uuid, &old, &c.commit)?
            && !yes(p, "allow_rewind")
        {
            bail!(
                "BRANCH_REWIND: {} changed history; explicit approval required",
                c.selector
            );
        }
    }
    Ok(())
}
fn review_manifest(
    ctx: &Context,
    key: &str,
    manifest: Option<&registry::Manifest>,
    plan: &mut Value,
) -> Result<()> {
    let (missing, warnings, checked) = if let Some(m) = manifest {
        registry::host_compatible(m)?;
        check_exports(ctx, key, m)?;
        let missing = runtime::missing(m);
        let warnings = missing
            .iter()
            .map(|name| {
                format!("Install {name} and make it available on PATH before running this utility.")
            })
            .collect();
        (missing, warnings, "checked")
    } else {
        (Vec::new(), vec!["The catalog provides artifact compatibility, size and digest. Dependency and exported command checks require the downloaded manifest.".to_owned()], "deferred")
    };
    plan["missing_dependencies"] = json!(missing);
    plan["dependency_check"] = json!(checked);
    plan["warnings"] = json!(warnings);
    Ok(())
}

pub(crate) fn review_dev(
    ctx: &Context,
    manifest: &registry::Manifest,
    plan: &mut Value,
) -> Result<()> {
    review_manifest(
        ctx,
        &format!("{DEV_UUID}/{}", manifest.package.name),
        Some(manifest),
        plan,
    )
}

fn source_work(source: &Value, mode: &str) -> Value {
    json!({"alias":source["alias"],"mode":mode,"catalog_ref":source["catalog_ref"],
           "catalog_commit":source["catalog_commit"],"error":source["error"],
           "status":source["status"],"last_refresh":source["last_refresh"]})
}

fn plan_one(ctx: &Context, method: &str, p: &Value, refresh: bool) -> Result<Value> {
    let id = field(p, "id")?;
    let mut query = p.clone();
    query["cached"] = json!(false);
    let target_id;
    if method == "packages.update" || method == "packages.track" {
        let i = lookup(ctx, id)?;
        ensure!(!i.hold, "PINNED: {}", i.active.id(ctx)?);
        ensure!(
            i.active.policy.kind != "dev",
            "INCOMPATIBLE: reimport development snapshots with dev install"
        );
        target_id = i.active.id(ctx)?;
        if refresh && !yes(p, "offline") {
            registry::refresh(ctx, &i.active.alias(ctx)?)?;
        }
        if method == "packages.track" {
            let existing = &i.active.policy;
            if p["branch"].is_null() && p["version"].is_null() && !yes(p, "release") {
                let current = selector(existing);
                for key in ["branch", "release", "version"] {
                    if !current[key].is_null() {
                        query[key] = current[key].clone();
                    }
                }
            }
            if query["branch"].is_null() && existing.kind != "branch" {
                if query["distribution"].is_null() {
                    query["distribution"] = json!(existing.distribution);
                }
                if query["prerelease"].is_null() && query["version"].is_null() {
                    query["prerelease"] = json!(existing.prerelease);
                }
            }
        }
        if method == "packages.update" {
            query = selector(&i.active.policy);
            query["offline"] = json!(yes(p, "offline"));
            query["allow_rewind"] = json!(yes(p, "allow_rewind"));
            query["allow_yanked"] = json!(yes(p, "allow_yanked"));
        }
    } else {
        target_id = id.into();
    }
    let candidate = registry::resolve(ctx, &target_id, &query)?;
    let key = format!("{}/{}", candidate.uuid, candidate.name);
    let inst = find_key(ctx, &key)?;
    let desired = policy(&candidate, &query);
    let mut v = p.clone();
    let source =
        registry::bound_catalog(ctx, &candidate.uuid, &candidate.name, &candidate.selector)?;
    let mode = if refresh && !yes(p, "offline") {
        "fetched"
    } else {
        "cached"
    };
    v["source_work"] = json!([source_work(&source["source"], mode)]);
    if method == "packages.install"
        && let Some(i) = &inst
    {
        ensure!(
            i.active.policy == desired,
            "POLICY_CONFLICT: use track to change tracking policy"
        );
        review_manifest(ctx, &key, Some(&i.active.typed()?), &mut v)?;
        v["_active"] = json!(i.active.revision);
        v["_existing"] = json!(key);
        v["_generation"] = json!(i.generation);
        return Ok(v);
    }
    guard_candidate(ctx, &candidate, inst.as_ref(), p)?;
    v["_generation"] = json!(generation(ctx, &key)?);
    v["_policy"] = json!(desired);
    v["_observed"] = json!(observed(ctx, &key, &candidate.selector)?);
    if let Some(i) = &inst {
        v["_active"] = json!(i.active.revision);
    }
    review_manifest(ctx, &key, candidate.manifest.as_ref(), &mut v)?;
    v["_target"] = serde_json::to_value(candidate)?;
    Ok(v)
}

pub fn plan(ctx: &Context, method: &str, p: &Value) -> Result<Value> {
    if method == "packages.update" && yes(p, "all") {
        let mut sources = std::collections::BTreeMap::new();
        let mut items = Vec::new();
        for i in load_all(ctx)? {
            let a = &i.active;
            let id = a.id(ctx)?;
            if i.hold || a.policy.kind == "dev" {
                items.push(
                    json!({"id":id,"status":"skipped","reason":if i.hold{"pinned"}else{"dev"}}),
                );
                continue;
            }
            let alias = a.alias(ctx)?;
            if !sources.contains_key(&alias) {
                let (mode, err) = if yes(p, "offline") {
                    ("cached", None)
                } else {
                    match registry::refresh(ctx, &alias) {
                        Ok(_) => ("fetched", None),
                        Err(e) => ("failed", Some(e.to_string())),
                    }
                };
                let mut work = source_work(&catalog(ctx, a)?["source"], mode);
                if let Some(e) = err {
                    work["error"] = json!(e);
                }
                sources.insert(alias.clone(), work);
            }
            if sources[&alias]["mode"] == "failed" {
                items.push(json!({"id":id,"status":"failed","error":sources[&alias]["error"]}));
                continue;
            }
            let mut single = p.clone();
            single["id"] = json!(id);
            single["all"] = json!(false);
            match plan_one(ctx, method, &single, false) {
                Ok(mut frozen) => {
                    frozen["source_work"] = json!([sources[&alias]]);
                    items.push(json!({"id":id,"plan":frozen}));
                }
                Err(e) => items.push(json!({"id":id,"status":"failed","error":e.to_string()})),
            }
        }
        let mut v = p.clone();
        v["source_work"] = json!(sources.into_values().collect::<Vec<_>>());
        v["_batch"] = json!(items);
        return Ok(v);
    }
    match method {
        "packages.install" | "packages.track" | "packages.update" => {
            plan_one(ctx, method, p, method == "packages.update")
        }
        "packages.pin" | "packages.unpin" | "packages.rollback" | "packages.uninstall"
        | "shims.expose" => {
            let mut reviewed = p.clone();
            let i = resolve_installed(
                ctx,
                field(p, "id")?,
                method == "packages.uninstall" && yes(p, "purge"),
            )?;
            reviewed["_package"] = json!(i.active.key());
            reviewed["_generation"] = json!(i.generation);
            reviewed["_active"] = json!(i.active.revision);
            if method == "packages.rollback" {
                reviewed["_rollback"] = maintenance::history(ctx, "plan.rollback", p)?;
                reviewed["warnings"] = reviewed["_rollback"]["warnings"].clone();
            }
            if method == "packages.pin" {
                reviewed["warnings"] = json!(yanked_warnings(ctx, &i.active)?);
            }
            if method == "packages.uninstall" {
                reviewed["_impact"] =
                    maintenance::uninstall_impact(ctx, &i.active, yes(p, "purge"))?;
            }
            if method == "shims.expose" {
                reviewed["_impact"] = maintenance::shims(ctx, "plan.expose", p)?;
            }
            Ok(reviewed)
        }
        "shims.unexpose" => {
            let mut reviewed = p.clone();
            reviewed["_impact"] = maintenance::shims(ctx, "plan.unexpose", p)?;
            Ok(reviewed)
        }
        "system.gc" => {
            let mut reviewed = p.clone();
            reviewed["_impact"] = maintenance::gc(ctx, &json!({"dry_run":true}))?;
            Ok(reviewed)
        }
        _ => Ok(p.clone()),
    }
}

fn digest_string(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}
fn revision_id(key: &str, origin: &str, digest: &str) -> String {
    digest_string(&format!("KERN-REVISION-V1\0{key}\0{origin}\0{digest}"))
}
fn activate(ctx: &Context, a: &Active, hold: bool, op_id: Option<&str>) -> Result<()> {
    let key = a.key();
    let raw = serde_json::to_string(a)?;
    let tx = ctx.db.unchecked_transaction()?;
    tx.execute("INSERT INTO e_install(key,active,hold,generation) VALUES(?,?,?,1) ON CONFLICT(key) DO UPDATE SET active=excluded.active,hold=excluded.hold,generation=generation+1",params![key,raw,hold])?;
    tx.execute(
        "INSERT INTO e_history(key,active,revision) VALUES(?,?,?)",
        params![key, raw, a.revision],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO e_revisions(key,revision) VALUES(?,?)",
        params![key, a.revision],
    )?;
    if a.policy.kind == "branch" && !hold {
        observe(&tx, &key, &a.policy.selector, &a.commit)?;
        let candidate = json!({"commit":a.commit,"tree":a.tree,"version":a.version});
        record_check(&tx, a, &json!(a.commit), "activated", Some(&candidate))?;
    } else if matches!(a.policy.kind.as_str(), "fixed" | "release") && !hold {
        remember_release(
            &tx,
            a,
            &json!({"commit":a.commit,"tree":a.tree,"version":a.version,"artifact":a.artifact}),
        )?;
    }
    if let Some(op_id) = op_id {
        tx.execute("UPDATE e_journal SET phase='activated' WHERE op=?", [op_id])?;
    }
    crate::transactions::receipt(
        &tx,
        &json!({"key":key,"revision":a.revision,"policy":a.policy,"pinned":hold}),
    )?;
    #[cfg(test)]
    tests::interrupt_at("activating");
    tx.commit()?;
    Ok(())
}
fn check_exports(ctx: &Context, key: &str, m: &registry::Manifest) -> Result<()> {
    let mut s = ctx
        .db
        .prepare("SELECT name,command FROM e_shims WHERE key=?")?;
    let rows = s.query_map([key], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for pair in rows {
        let (name, command) = pair?;
        ensure!(
            m.commands.iter().any(|c| c.name == command),
            "SHIM_CONFLICT: unexpose {name} before removing command {command}"
        );
    }
    Ok(())
}

fn apply_one(ctx: &Context, p: &Value) -> Result<Value> {
    if let Some(key) = p["_existing"].as_str() {
        ensure!(
            Some(generation(ctx, key)?) == p["_generation"].as_i64(),
            "PLAN_STALE: installation changed"
        );
        return snapshot_info(ctx, &lookup(ctx, key)?);
    }
    let c: registry::Candidate = serde_json::from_value(p["_target"].clone())?;
    registry::recheck(ctx, &c)?;
    let key = format!("{}/{}", c.uuid, c.name);
    ensure!(
        Some(generation(ctx, &key)?) == p["_generation"].as_i64(),
        "PLAN_STALE: installation changed"
    );
    ensure!(
        json!(observed(ctx, &key, &c.selector)?) == p["_observed"],
        "PLAN_STALE: branch observation changed"
    );
    let policy: Policy = serde_json::from_value(p["_policy"].clone())?;
    let inst = find_key(ctx, &key)?;
    guard_candidate(ctx, &c, inst.as_ref(), p)?;
    if let Some(i) = inst
        && i.active.policy == policy
        && ((c.policy == "branch" && i.active.tree == c.tree)
            || (c.policy != "branch"
                && i.active.version == c.version
                && i.active.commit == c.commit
                && i.active.artifact == c.artifact))
    {
        let result =
            json!({"id":i.active.id(ctx)?,"status":"up_to_date","revision":i.active.revision});
        crate::transactions::stage_phase(&ctx.db, "applying")?;
        let tx = ctx.db.unchecked_transaction()?;
        if c.policy == "branch" {
            observe(&tx, &key, &c.selector, &c.commit)?;
        }
        crate::transactions::receipt(&tx, &result)?;
        tx.commit()?;
        return Ok(result);
    }
    let origin = if c.policy == "branch" {
        format!("git:{}", c.tree)
    } else {
        format!("release:{}:{}:{}", c.version, c.commit, c.distribution)
    };
    stage_activate(ctx, None, |dest| {
        let m = registry::materialize(ctx, &c, dest, yes(p, "offline"))?;
        Ok((
            Active {
                uuid: c.uuid,
                name: c.name,
                revision: String::new(),
                digest: String::new(),
                commit: c.commit,
                tree: c.tree,
                raw_tag: c.raw_tag,
                artifact: c.artifact,
                source_ref: c.source_ref,
                package_path: c.path,
                version: c.version,
                policy,
                manifest: serde_json::to_value(m)?,
            },
            origin,
        ))
    })
}

fn stage_activate(
    ctx: &Context,
    expected_digest: Option<&str>,
    build: impl FnOnce(&Path) -> Result<(Active, String)>,
) -> Result<Value> {
    let id = Uuid::new_v4().to_string();
    let staging = maintenance::ensure_area(&ctx.data, Path::new("staging"))?.join(&id);
    ctx.db
        .execute("INSERT INTO e_journal(op,phase) VALUES(?,'planned')", [&id])?;
    let outcome = (|| {
        ctx.db
            .execute("UPDATE e_journal SET phase='fetching' WHERE op=?", [&id])?;
        #[cfg(test)]
        tests::interrupt_at("fetching");
        crate::transactions::stage_phase(&ctx.db, "fetching")?;
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&staging)?;
        let dest = staging.join("payload");
        fs::DirBuilder::new().mode(0o700).create(&dest)?;
        let (mut a, origin) = build(&dest)?;
        crate::transactions::stage_phase(&ctx.db, "verifying")?;
        maintenance::safe_key(&a.uuid, &a.name)?;
        a.digest = payload::digest(&dest)?;
        ensure!(
            expected_digest.is_none_or(|d| d == a.digest),
            "PLAN_STALE: working tree changed after planning"
        );
        a.revision = revision_id(&a.key(), &origin, &a.digest);
        check_exports(ctx, &a.key(), &a.typed()?)?;
        let mut metadata = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(staging.join("revision.json"))?;
        serde_json::to_writer(&mut metadata, &a)?;
        maintenance::sync_tree(&staging)?;
        let parent = maintenance::ensure_area(
            &ctx.data,
            &Path::new("packages").join(&a.uuid).join(&a.name),
        )?;
        let snapshot = a.dir(ctx);
        ctx.db.execute(
            "UPDATE e_journal SET phase='staged',key=?,revision=? WHERE op=?",
            params![a.key(), a.revision, id],
        )?;
        #[cfg(test)]
        tests::interrupt_at("staged");
        crate::transactions::stage_phase(&ctx.db, "applying")?;
        if fs::symlink_metadata(&snapshot).is_ok() {
            maintenance::verify(ctx, &a)?;
            fs::remove_dir_all(&staging)?;
        } else {
            fs::rename(&staging, &snapshot)?;
            File::open(&parent)?.sync_all()?;
        }
        #[cfg(test)]
        tests::interrupt_at("renamed");
        ctx.db
            .execute("UPDATE e_journal SET phase='published' WHERE op=?", [&id])?;
        activate(ctx, &a, false, Some(&id))?;
        #[cfg(test)]
        tests::interrupt_at("activated");
        ctx.db
            .execute("UPDATE e_journal SET phase='committed' WHERE op=?", [&id])?;
        let installed = lookup(ctx, &a.key())?;
        snapshot_info(ctx, &installed)
    })();
    if outcome.is_err() {
        maintenance::recover_ops(ctx)?;
    }
    outcome
}

#[cfg(test)]
fn install_dev(ctx: &Context, src: &Path) -> Result<Value> {
    let expected = payload::digest(src)?;
    install_dev_verified(ctx, src, &expected)
}
pub fn install_dev_verified(ctx: &Context, src: &Path, expected: &str) -> Result<Value> {
    stage_activate(ctx, Some(expected), |dest| {
        payload::copy(src, dest)?;
        let manifest = registry::validate_payload(dest)?;
        registry::host_compatible(&manifest)?;
        let a = Active {
            uuid: DEV_UUID.into(),
            name: manifest.package.name.clone(),
            revision: String::new(),
            digest: String::new(),
            commit: String::new(),
            tree: String::new(),
            raw_tag: None,
            artifact: None,
            source_ref: "working-tree".into(),
            package_path: String::new(),
            version: manifest.package.version.to_string(),
            policy: Policy {
                kind: "dev".into(),
                distribution: "local".into(),
                selector: "working-tree".into(),
                prerelease: false,
            },
            manifest: serde_json::to_value(manifest)?,
        };
        if let Some(i) = find_key(ctx, &a.key())? {
            ensure!(!i.hold, "PINNED: unpin before reimport");
        }
        Ok((a, "dev".into()))
    })
}
pub fn recover(ctx: &Context) -> Result<()> {
    maintenance::recover_ops(ctx)?;
    maintenance::finish_cleanup(ctx)
}

pub fn run(ctx: &Context, id: &str, command: Option<&str>, args: &[OsString]) -> Result<i32> {
    runtime::run(ctx, id, command, args)
}

pub fn call(ctx: &Context, method: &str, p: &Value) -> Result<Value> {
    if let Some(key) = p["_package"].as_str() {
        ensure!(
            generation(ctx, key)? == p["_generation"].as_i64().unwrap_or(-1),
            "PLAN_STALE: reviewed installation changed"
        );
    }
    match method {
        "packages.install" | "packages.update" | "packages.track" => {
            let frozen;
            let p = if p.get("_target").is_some()
                || p.get("_batch").is_some()
                || p.get("_existing").is_some()
            {
                p
            } else {
                frozen = plan(ctx, method, p)?;
                &frozen
            };
            if let Some(batch) = p["_batch"].as_array() {
                let mut items = Vec::new();
                for item in batch {
                    let outcome = if let Some(v) = item.get("plan") {
                        crate::transactions::run_batch_item(&ctx.db, field(item, "id")?, || {
                            apply_one(ctx, v)
                        })?
                    } else {
                        item.clone()
                    };
                    items.push(outcome);
                }
                return Ok(crate::transactions::batch_summary(items));
            }
            apply_one(ctx, p)
        }
        "packages.list" => {
            if yes(p, "available") {
                return registry::call(ctx, "packages.search", p);
            }
            let mut items = Vec::new();
            for i in load_all(ctx)? {
                if p["repo"]
                    .as_str()
                    .is_none_or(|r| i.active.alias(ctx).ok().as_deref() == Some(r))
                {
                    let metadata = snapshot_info(ctx, &i)?;
                    if p["category"]
                        .as_str()
                        .is_none_or(|c| metadata["category"] == c)
                        && p["tag"].as_str().is_none_or(|t| {
                            metadata["tags"]
                                .as_array()
                                .is_some_and(|tags| tags.iter().any(|tag| tag == t))
                        })
                    {
                        items.push(metadata);
                    }
                }
            }
            registry::page(items, p)
        }
        "packages.info" => match lookup(ctx, field(p, "id")?) {
            Ok(i) => {
                let mut v = snapshot_info(ctx, &i)?;
                v["readme"] = json!(maintenance::readme(ctx, &i.active)?);
                Ok(v)
            }
            Err(e) if e.to_string().starts_with("PACKAGE_NOT_FOUND:") => {
                registry::call(ctx, method, p)
            }
            Err(e) => Err(e),
        },
        "packages.history" | "packages.rollback" => maintenance::history(ctx, method, p),
        "packages.uninstall" => maintenance::uninstall(ctx, p),
        "packages.pin" | "packages.unpin" => {
            let i = lookup(ctx, field(p, "id")?)?;
            let hold = method == "packages.pin";
            let tx = ctx.db.unchecked_transaction()?;
            tx.execute(
                "UPDATE e_install SET hold=?,generation=generation+1 WHERE key=? AND hold<>?",
                params![hold, i.active.key(), hold],
            )?;
            let warnings = if hold {
                yanked_warnings(ctx, &i.active)?
            } else {
                Vec::new()
            };
            let result = json!({"id":i.active.id(ctx)?,"pinned":hold,"warnings":warnings});
            crate::transactions::receipt(&tx, &result)?;
            tx.commit()?;
            Ok(result)
        }
        "updates.list" => updates(ctx, p),
        "system.gc" => maintenance::gc(ctx, p),
        "system.doctor" => maintenance::doctor(ctx, p),
        "runtime.run" => runtime::capture(ctx, p),
        "shims.list" | "shims.expose" | "shims.unexpose" => maintenance::shims(ctx, method, p),
        _ => bail!("METHOD_NOT_FOUND: {method}"),
    }
}
fn updates(ctx: &Context, p: &Value) -> Result<Value> {
    let mut items = Vec::new();
    let mut sources = std::collections::BTreeMap::new();
    for i in load_all(ctx)? {
        let a = &i.active;
        let id = a.id(ctx)?;
        if let Some(filter) = p["id"].as_str()
            && filter != id
            && filter != a.name
            && filter != a.key()
        {
            continue;
        }
        if yes(p, "refresh") && !yes(p, "offline") && !i.hold && a.policy.kind != "dev" {
            let alias = a.alias(ctx)?;
            sources
                .entry(alias.clone())
                .or_insert_with(|| registry::refresh(ctx, &alias).err().map(|e| e.to_string()));
        }
        let cached = catalog(ctx, a)?;
        let publication = cached["publication"].as_str().unwrap_or("unknown");
        let outcome = (|| -> Result<Value> {
            if i.hold || a.policy.kind == "dev" {
                return Ok(
                    json!({"status":if i.hold{"pinned"}else{"dev"},"update_available":false}),
                );
            }
            ensure!(
                publication != "unpublished",
                "PACKAGE_NOT_FOUND: package is unpublished in its bound catalog"
            );
            if publication == "published" && !registry::has_cached_objects(ctx, &a.uuid)? {
                return Ok(json!({"status":"unknown","update_available":null,
                    "error":"Git objects are unavailable in the local cache. Refresh this repository to check for updates."}));
            }
            let mut query = selector(&a.policy);
            query["cached"] = json!(true);
            let candidate = registry::resolve(ctx, &id, &query)?;
            guard_candidate(ctx, &candidate, Some(&i), p)?;
            let mut plan = json!({});
            review_manifest(ctx, &a.key(), candidate.manifest.as_ref(), &mut plan)?;
            let changed = if a.policy.kind == "branch" {
                candidate.tree != a.tree
            } else {
                candidate.version != a.version || candidate.artifact != a.artifact
            };
            if a.policy.kind == "branch" && !changed && publication == "published" {
                observe(&ctx.db, &a.key(), &a.policy.selector, &candidate.commit)?;
            }
            Ok(
                json!({"status":if changed{"available"}else{"up_to_date"},"update_available":changed,
                "commit":candidate.commit,"tree":candidate.tree,"version":candidate.version,"artifact":candidate.artifact,
                "warnings":plan["warnings"],"missing_dependencies":plan["missing_dependencies"],"dependency_check":plan["dependency_check"]}),
            )
        })();
        let mut item = outcome.unwrap_or_else(
            |e| json!({"status":"blocked","error":e.to_string(),"update_available":null}),
        );
        let candidate = item["commit"].is_string().then(
            || json!({"commit":item["commit"],"tree":item["tree"],"version":item["version"],"artifact":item["artifact"]}),
        );
        if publication == "stale" && !i.hold {
            item["status"] = json!("stale");
            item["update_available"] = Value::Null;
            item["error"] = cached["source"]["error"].clone();
        }
        if a.policy.kind == "branch" && !i.hold {
            let status = item["status"].as_str().unwrap_or("unknown");
            record_check(
                &ctx.db,
                a,
                &cached["source"]["observed_head"],
                status,
                candidate.as_ref(),
            )?;
        }
        item["last_observation"] = latest_check(ctx, a)?;
        let mut last_good = match candidate {
            Some(candidate) => {
                if matches!(a.policy.kind.as_str(), "fixed" | "release") {
                    remember_release(&ctx.db, a, &candidate)?;
                }
                candidate
            }
            None if matches!(a.policy.kind.as_str(), "fixed" | "release") => {
                cached_release(&ctx.db, a)?
            }
            None => item["last_observation"]["cached_candidate"].clone(),
        };
        if !last_good.is_null() {
            last_good["update_available"] = json!(if a.policy.kind == "branch" {
                last_good["tree"] != a.tree
            } else {
                last_good["version"] != a.version || last_good["artifact"] != json!(a.artifact)
            });
            item["cached_candidate"] = last_good;
        }
        item["publication"] = cached["publication"].clone();
        item["source"] = cached["source"].clone();
        item["id"] = json!(id);
        items.push(item);
    }
    let mut out = registry::page(items, p)?;
    out["cached"] = json!(!yes(p, "refresh") || yes(p, "offline"));
    Ok(out)
}
