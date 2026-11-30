use super::*;
use rusqlite::OpenFlags;

pub(super) struct Paths {
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub cache: PathBuf,
    pub bin: PathBuf,
}

impl Paths {
    pub(super) fn discover() -> Result<Self> {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .context("IO_ERROR: absolute HOME required")?;
        Ok(Self {
            config: xdg("XDG_CONFIG_HOME", &home, ".config"),
            data: xdg("XDG_DATA_HOME", &home, ".local/share"),
            state: xdg("XDG_STATE_HOME", &home, ".local/state"),
            cache: xdg("XDG_CACHE_HOME", &home, ".cache"),
            bin: env::var_os("KERN_BIN_DIR")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(".local/bin")),
        })
    }
}

pub(super) fn path_report(
    config: &Path,
    data: &Path,
    state: &Path,
    cache: &Path,
    bin: &Path,
) -> Value {
    let mut report = json!({});
    for (name, path) in [
        ("config", config),
        ("data", data),
        ("state", state),
        ("cache", cache),
        ("bin", bin),
    ] {
        let status = match path.symlink_metadata() {
            Ok(meta)
                if meta.is_dir()
                    && (name == "bin"
                        || meta.uid() == unsafe { libc::geteuid() }
                            && meta.mode() & 0o077 == 0) =>
            {
                "ok"
            }
            Ok(_) => "invalid",
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "absent",
            Err(_) => "inaccessible",
        };
        report[name] = json!({"path":path,"status":status});
    }
    report
}

pub(super) fn paths_healthy(report: &Value) -> bool {
    report.as_object().is_some_and(|paths| {
        paths
            .values()
            .all(|p| matches!(p["status"].as_str(), Some("ok" | "absent")))
    })
}

pub(super) const RECOVERY: &str = "Close Kern clients. Preserve the affected data directory including kern.db and any SQLite WAL files. Restore a verified backup of the database and matching packages to a fresh directory, then run kern doctor there. See docs/recovery.md.";

impl Context {
    /// Inspect a profile without initializing, migrating or recovering its database.
    pub fn diagnose(id: Option<&str>) -> Result<Value> {
        let Paths {
            config,
            data,
            state,
            cache,
            bin,
        } = Paths::discover()?;
        let paths = path_report(&config, &data, &state, &cache, &bin);
        let file = data.join("kern.db");
        let problem = |database: &str, message: String| json!({"healthy":false,"database":database,"database_path":file,"error":message,"recovery":RECOVERY,"paths":paths,"items":[],"shims":[]});
        if !matches!(paths["data"]["status"].as_str(), Some("ok" | "absent")) {
            return Ok(problem(
                "inaccessible",
                "Check the ownership and permissions of the data directory.".into(),
            ));
        }
        match file.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let packages = data.join("packages");
                let has_packages = match packages.symlink_metadata() {
                    Ok(meta) if meta.is_dir() => packages.read_dir()?.next().is_some(),
                    Ok(_) => true,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                    Err(e) => return Ok(problem("inaccessible", e.to_string())),
                };
                if has_packages
                    || ["kern.db-wal", "kern.db-shm", "kern.db-journal"]
                        .iter()
                        .any(|name| data.join(name).symlink_metadata().is_ok())
                {
                    return Ok(problem(
                        "missing",
                        "Package snapshots or SQLite companion files remain but their database is missing.".into(),
                    ));
                }
                if id.is_some() {
                    bail!("PACKAGE_NOT_FOUND: profile has no installed packages");
                }
                return Ok(
                    json!({"healthy":paths_healthy(&paths),"database":"uninitialized","paths":paths,"items":[],"shims":[]}),
                );
            }
            Err(e) => return Ok(problem("inaccessible", e.to_string())),
            Ok(m)
                if !m.is_file()
                    || m.uid() != unsafe { libc::geteuid() }
                    || m.mode() & 0o077 != 0
                    || m.nlink() != 1 =>
            {
                return Ok(problem(
                    "inaccessible",
                    "Expected a private database owned by the current user.".into(),
                ));
            }
            Ok(_) => {}
        }
        let db = match Connection::open_with_flags(
            &file,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        ) {
            Ok(db) => db,
            Err(e) => return Ok(problem("unreadable", e.to_string())),
        };
        db.busy_timeout(Duration::from_secs(5))?;
        let ctx = Context {
            db,
            config,
            data,
            state,
            cache,
            bin,
        };
        match ctx.query("system.doctor", &json!({"id":id})) {
            Ok(report) => Ok(report),
            Err(e)
                if matches!(
                    e.downcast_ref::<rusqlite::Error>()
                        .and_then(|e| e.sqlite_error_code()),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                ) =>
            {
                bail!("BUSY: database is in use, retry the diagnosis")
            }
            Err(e) if e.downcast_ref::<rusqlite::Error>().is_some() => {
                Ok(problem("unreadable", e.to_string()))
            }
            Err(e) => Err(e),
        }
    }
}
