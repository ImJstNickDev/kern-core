//! Shared services for the terminal, command line and stdio clients.
#[path = "dev.rs"]
mod publisher;
pub mod dev {
    //! Run a developer working tree with its explicit development context.
    pub use crate::publisher::run;
    pub(crate) use crate::publisher::{call, install, plan_install};
}
mod diagnostics;
mod engine;
pub mod native;
pub mod payload;
mod registry;
mod transactions;

pub type Result<T> = anyhow::Result<T>;
use anyhow::{Context as _, bail, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    env,
    ffi::OsString,
    fs::{self, DirBuilder, File, OpenOptions},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

/// Domain code returned by every adapter when a reviewed approval is missing.
pub fn approval_error(approval: &str) -> &'static str {
    match approval {
        "trust" => "TRUST_REQUIRED",
        "allow_rewind" => "BRANCH_REWIND",
        "allow_yanked" => "YANKED",
        "confirm_purge" => "PURGE_CONFIRMATION_REQUIRED",
        _ => "CONFIRMATION_REQUIRED",
    }
}

pub fn error_code(err: &anyhow::Error) -> &str {
    err.chain()
        .find_map(|e| {
            let s = e.to_string();
            const CODES: &[&str] = &[
                "PACKAGE_NOT_FOUND",
                "AMBIGUOUS_PACKAGE",
                "REPOSITORY_DISABLED",
                "AUTH_REQUIRED",
                "AUTH_FAILED",
                "HOST_KEY_MISMATCH",
                "NETWORK_ERROR",
                "TRUST_REQUIRED",
                "REGISTRY_ID_CONFLICT",
                "SCHEMA_UNSUPPORTED",
                "CATALOG_INVALID",
                "INCOMPATIBLE",
                "DEPENDENCY_MISSING",
                "INTEGRITY_ERROR",
                "IMMUTABLE_RELEASE_CHANGED",
                "BRANCH_REWIND",
                "YANKED",
                "PINNED",
                "PATH_MIGRATION_REQUIRED",
                "PLAN_STALE",
                "SHIM_CONFLICT",
                "BUSY",
                "IO_ERROR",
                "CANCELLED",
                "INVALID_PARAMS",
                "PARTIAL_FAILURE",
                "CONFIRMATION_REQUIRED",
                "METHOD_NOT_FOUND",
                "ALREADY_INSTALLED",
                "BRANCH_MISSING",
                "POLICY_CONFLICT",
                "COMMAND_NOT_FOUND",
                "EXEC_FAILED",
                "REVISION_NOT_FOUND",
                "SHIM_NOT_FOUND",
                "INTERACTIVE_COMMAND",
                "PURGE_CONFIRMATION_REQUIRED",
            ];
            CODES
                .iter()
                .copied()
                .find(|c| s.strip_prefix(c).is_some_and(|tail| tail.starts_with(':')))
        })
        .unwrap_or("IO_ERROR")
}

pub struct Context {
    pub(crate) db: Connection,
    pub(crate) config: PathBuf,
    pub(crate) data: PathBuf,
    pub(crate) state: PathBuf,
    pub(crate) cache: PathBuf,
    pub(crate) bin: PathBuf,
}

fn xdg(var: &str, home: &Path, fallback: &str) -> PathBuf {
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(fallback))
        .join("kern")
}

pub(crate) fn private_dir(p: &Path) -> Result<()> {
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent)?;
    }
    match DirBuilder::new().mode(0o700).create(p) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        other => other?,
    };
    let m = p.symlink_metadata()?;
    ensure!(
        m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0,
        "INTEGRITY_ERROR: {} must be a private directory owned by the current user",
        p.display()
    );
    Ok(())
}

fn secure_file(path: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = f.metadata()?;
    ensure!(
        m.is_file()
            && m.mode() & 0o077 == 0
            && m.nlink() == 1
            && m.uid() == unsafe { libc::geteuid() },
        "INTEGRITY_ERROR: invalid managed file"
    );
    Ok(f)
}
pub(crate) fn read_metadata(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = f.metadata()?;
    ensure!(
        m.is_file() && m.len() <= 1_048_576,
        "INTEGRITY_ERROR: invalid metadata file"
    );
    let mut b = Vec::new();
    f.take(1_048_577).read_to_end(&mut b)?;
    ensure!(b.len() <= 1_048_576, "INTEGRITY_ERROR: metadata too large");
    Ok(b)
}
impl Context {
    pub fn open() -> Result<Self> {
        let diagnostics::Paths {
            config,
            data,
            state,
            cache,
            bin,
        } = diagnostics::Paths::discover()?;
        for area in [&config, &data, &state, &cache] {
            private_dir(area)?;
        }
        for dir in [
            data.join("staging"),
            data.join("packages"),
            data.join("locks"),
        ] {
            private_dir(&dir)?;
        }
        let path = data.join("kern.db");
        secure_file(&path)?;
        let db = Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX
                | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")?;
        let ctx = Self {
            db,
            config,
            data,
            state,
            cache,
            bin,
        };
        let version: i64 = ctx.db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < 2 {
            let _guard = ctx.lock()?;
            let current: i64 = ctx.db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
            ensure!(
                current <= 2,
                "SCHEMA_UNSUPPORTED: database version {current}"
            );
            if current == 0 {
                ctx.db.pragma_update(None, "journal_mode", "WAL")?;
                let tx = ctx.db.unchecked_transaction()?;
                transactions::init(&tx)?;
                registry::init(&tx)?;
                engine::init(&tx)?;
                tx.pragma_update(None, "user_version", 2)?;
                tx.commit()?;
            } else if current == 1 {
                let tx = ctx.db.unchecked_transaction()?;
                transactions::migrate_v1(&tx)?;
                engine::init(&tx)?;
                tx.pragma_update(None, "user_version", 2)?;
                tx.commit()?;
            }
        } else {
            ensure!(
                version == 2,
                "SCHEMA_UNSUPPORTED: database version {version}"
            );
        }
        let lock = ctx.lock_file()?;
        if lock.try_lock().is_ok() {
            engine::recover(&ctx)?;
            ctx.recover_operations()?;
        }
        Ok(ctx)
    }
    fn lock_file(&self) -> Result<File> {
        secure_file(&self.data.join("manager.lock"))
    }
    pub(crate) fn lock(&self) -> Result<File> {
        let f = self.lock_file()?;
        f.lock()?;
        Ok(f)
    }
    fn writer(&self) -> Result<File> {
        let lock = self.lock()?;
        engine::recover(self)?;
        self.recover_operations()?;
        Ok(lock)
    }
    pub fn run(&self, id: &str, command: Option<&str>, args: &[OsString]) -> Result<i32> {
        engine::run(self, id, command, args)
    }
    pub fn query(&self, method: &str, p: &Value) -> Result<Value> {
        match method {
            "system.version" => Ok(json!({"version":env!("CARGO_PKG_VERSION")})),
            "system.capabilities" => Ok(
                json!({"version":env!("CARGO_PKG_VERSION"),"api":1,"schema":1,"runtime_api":1,"platform":env::consts::ARCH,"features":["branches","releases","stdio","tui"]}),
            ),
            "system.health" => Ok(
                json!({"database":self.db.query_row("PRAGMA quick_check",[],|r|r.get::<_,String>(0))?}),
            ),
            "config.get" => Ok(
                json!({"paths":{"config":self.config,"state":self.state,"data":self.data,"cache":self.cache,"bin":self.bin},"settings":self.public_settings()?}),
            ),
            "operations.list" | "operations.status" | "operations.cancel" => {
                self.operation(method, p)
            }
            "repositories.list"
            | "repositories.info"
            | "repositories.doctor"
            | "packages.search"
            | "packages.versions" => registry::call(self, method, p),
            "packages.list" | "packages.info" | "packages.history" | "shims.list"
            | "system.doctor" | "runtime.run" => engine::call(self, method, p),
            "updates.list" => {
                ensure!(
                    p["refresh"] != true,
                    "INVALID_PARAMS: refresh the source with a transaction first"
                );
                let _lock = self.lock()?;
                engine::call(self, method, p)
            }
            "system.gc" if p["dry_run"] == true => engine::call(self, method, p),
            "dev.init" | "dev.validate" | "dev.pack" | "dev.repo.init" | "dev.repo.validate"
            | "dev.repo.index" => dev::call(self, method, p),
            _ => bail!("METHOD_NOT_FOUND: unknown query"),
        }
    }
    pub(crate) fn settings(&self) -> Result<toml::Value> {
        match read_metadata(&self.config.join("config.toml")) {
            Ok(s) => Ok(toml::from_str(std::str::from_utf8(&s)?)?),
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|err| err.kind() == std::io::ErrorKind::NotFound) =>
            {
                Ok(toml::from_str(
                    "schema=1\n[manager]\nretain_previous_revisions=2\nconfirm_changes=true\n[network]\ntimeout_seconds=60\n[limits]\nmax_artifact_bytes=268435456\nmax_payload_bytes=536870912\nmax_package_files=10000\n[privacy]\nusage_statistics=false",
                )?)
            }
            Err(e) => Err(e),
        }
    }
    fn public_settings(&self) -> Result<Value> {
        let settings = self.settings()?;
        let mut public = json!({"schema":1});
        for (group, keys) in [
            (
                "manager",
                &["retain_previous_revisions", "confirm_changes"][..],
            ),
            ("network", &["timeout_seconds"]),
            (
                "limits",
                &[
                    "max_artifact_bytes",
                    "max_payload_bytes",
                    "max_package_files",
                ],
            ),
            ("privacy", &["usage_statistics"]),
        ] {
            for &key in keys {
                if let Some(v) = settings
                    .get(group)
                    .and_then(|s| s.get(key))
                    .filter(|v| v.is_integer() || v.is_bool())
                {
                    public[group][key] = serde_json::to_value(v)?;
                }
            }
        }
        Ok(public)
    }
    fn set_config(&self, p: &Value) -> Result<Value> {
        use std::io::Write;
        let k = p["key"].as_str().context("INVALID_PARAMS: missing key")?;
        let v = p["value"]
            .as_u64()
            .or_else(|| p["value"].as_str()?.parse().ok())
            .context("INVALID_PARAMS: use a positive integer")?;
        ensure!(
            v > 0 && v <= i64::MAX as u64,
            "INVALID_PARAMS: invalid integer"
        );
        ensure!(
            matches!(
                k,
                "manager.retain_previous_revisions"
                    | "network.timeout_seconds"
                    | "limits.max_artifact_bytes"
                    | "limits.max_payload_bytes"
                    | "limits.max_package_files"
            ),
            "INVALID_PARAMS: unsupported setting"
        );
        ensure!(
            k != "manager.retain_previous_revisions" || v >= 2,
            "INVALID_PARAMS: retain at least two previous revisions"
        );
        let (group, key) = k.split_once('.').unwrap();
        let mut settings = self.settings()?;
        settings[group][key] = toml::Value::Integer(v as i64);
        let mut out = tempfile::NamedTempFile::new_in(&self.config)?;
        out.write_all(toml::to_string_pretty(&settings)?.as_bytes())?;
        out.as_file().sync_all()?;
        out.persist(self.config.join("config.toml"))?;
        Ok(json!({"key":k,"value":v}))
    }
}
