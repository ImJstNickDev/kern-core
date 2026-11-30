use super::{Limits, oid, safe_path, valid_ref};
use crate::Result;
use anyhow::Context as _;
use anyhow::{anyhow, ensure};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs,
    io::{self, Read, Seek, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Source {
    pub url: String,
    pub auth: String,
    pub asset_auth: Option<String>,
    pub github_repo: Option<String>,
    pub account: Option<String>,
}

fn repo_path(path: &str) -> bool {
    let p = path.trim_start_matches('/');
    !p.is_empty()
        && p.split('/').all(|s| {
            !s.is_empty()
                && s != "."
                && s != ".."
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-~".contains(&c))
        })
}
fn user_or_host(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
impl Source {
    pub fn new(raw: &str, auth: &str, asset: Option<&str>) -> Result<Self> {
        ensure!(
            !raw.is_empty() && !raw.chars().any(char::is_control) && !raw.starts_with('-'),
            "CATALOG_INVALID: invalid source"
        );
        let mut github = None;
        let url = if auth == "local" {
            ensure!(
                !raw.contains("://"),
                "CATALOG_INVALID: expected a local directory"
            );
            let path = fs::canonicalize(raw)
                .map_err(|_| anyhow!("IO_ERROR: local source directory unavailable"))?;
            ensure!(path.is_dir(), "IO_ERROR: expected a local Git directory");
            path.to_str()
                .ok_or_else(|| anyhow!("CATALOG_INVALID: invalid UTF-8 path"))?
                .to_owned()
        } else {
            let (host, path, url) = if auth == "ssh" && !raw.contains("://") {
                let (authority, path) = raw
                    .split_once(':')
                    .ok_or_else(|| anyhow!("CATALOG_INVALID: expected SSH origin"))?;
                let (user, host) = authority
                    .rsplit_once('@')
                    .map_or((None, authority), |(u, h)| (Some(u), h));
                ensure!(
                    user.is_none_or(user_or_host)
                        && user_or_host(host)
                        && repo_path(path)
                        && !path.starts_with('-'),
                    "CATALOG_INVALID: invalid SSH origin"
                );
                let host = host.to_ascii_lowercase();
                let user = user.map(|u| format!("{u}@")).unwrap_or_default();
                (
                    host.clone(),
                    path.to_owned(),
                    format!("{user}{host}:{path}"),
                )
            } else {
                let url = url::Url::parse(raw)
                    .map_err(|_| anyhow!("CATALOG_INVALID: invalid source URL"))?;
                ensure!(
                    matches!(
                        (auth, url.scheme()),
                        ("public" | "gh", "https") | ("ssh", "ssh")
                    ) && url.password().is_none()
                        && url.query().is_none()
                        && url.fragment().is_none()
                        && (url.username().is_empty()
                            || auth == "ssh" && user_or_host(url.username())),
                    "CATALOG_INVALID: invalid protocol or embedded credentials"
                );
                let host = url
                    .host_str()
                    .ok_or_else(|| anyhow!("CATALOG_INVALID: missing host"))?;
                ensure!(
                    repo_path(url.path()) && !raw.contains('\\') && !raw.contains('%'),
                    "CATALOG_INVALID: invalid repository path"
                );
                let authenticated_github = host == "github.com" && url.port().is_none();
                (
                    if authenticated_github {
                        host.to_owned()
                    } else {
                        format!("{}:{}", host, url.port_or_known_default().unwrap_or(0))
                    },
                    url.path().to_owned(),
                    url.to_string(),
                )
            };
            let path = path
                .trim_start_matches('/')
                .strip_suffix(".git")
                .unwrap_or(path.trim_start_matches('/'));
            if host.eq_ignore_ascii_case("github.com") && path.split('/').count() == 2 {
                github = Some(format!("github.com/{path}"));
            }
            ensure!(
                auth != "gh" || github.is_some(),
                "CATALOG_INVALID: gh requires a github.com repository"
            );
            url
        };
        let asset_auth = asset.or((auth == "gh").then_some("gh")).map(str::to_owned);
        ensure!(
            asset_auth
                .as_ref()
                .is_none_or(|s| s == "gh" && github.is_some()),
            "CATALOG_INVALID: invalid GitHub asset authorization"
        );
        Ok(Self {
            url,
            auth: auth.into(),
            asset_auth,
            github_repo: github,
            account: None,
        })
    }
    pub fn verify_git_account(&mut self, secs: u64) -> Result<()> {
        if self.auth == "gh" {
            self.observe_account(secs)?;
        }
        Ok(())
    }
    fn observe_account(&mut self, secs: u64) -> Result<()> {
        if self.auth != "gh" && self.asset_auth.as_deref() != Some("gh") {
            return Ok(());
        }
        let login = as_text(command_bytes(
            gh().args(["api", "--hostname", "github.com", "user", "--jq", ".login"]),
            1024,
            secs,
            "gh",
        )?)?;
        ensure!(
            user_or_host(&login),
            "AUTH_FAILED: invalid provider account"
        );
        ensure!(
            self.account
                .as_ref()
                .is_none_or(|u| u.eq_ignore_ascii_case(&login)),
            "AUTH_REQUIRED: active GitHub account changed"
        );
        self.account = Some(login);
        Ok(())
    }
}

fn program(exe: &str, credentials: bool) -> Command {
    let mut c = Command::new(exe);
    c.env_clear()
        .current_dir("/")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .process_group(0);
    // A private bare cache includes Git-created packfiles, refs and locks.
    unsafe {
        c.pre_exec(|| {
            libc::umask(0o077);
            Ok(())
        });
    }
    for name in ["HOME", "PATH", "SSH_AUTH_SOCK", "XDG_CONFIG_HOME"] {
        if let Some(v) = std::env::var_os(name) {
            c.env(name, v);
        }
    }
    if credentials {
        for n in ["GH_TOKEN", "GITHUB_TOKEN", "GH_CONFIG_DIR"] {
            if let Some(v) = std::env::var_os(n) {
                c.env(n, v);
            }
        }
    }
    c
}
fn gh() -> Command {
    let mut c = program("gh", true);
    c.env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1")
        .env("GH_HOST", "github.com");
    c
}
fn git(source: Option<&Source>, dir: Option<&Path>) -> Command {
    let auth = source.map_or("local", |s| s.auth.as_str());
    let mut c = program("git", auth == "gh");
    c.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .env(
            "GIT_SSH_COMMAND",
            "ssh -o BatchMode=yes -o StrictHostKeyChecking=yes -o ConnectTimeout=15",
        )
        .env(
            "GIT_ALLOW_PROTOCOL",
            match auth {
                "ssh" => "ssh",
                "gh" | "public" => "https",
                _ => "file",
            },
        )
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "credential.helper=",
            "-c",
            "http.followRedirects=false",
            "-c",
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
            "-c",
            "fetch.fsckObjects=true",
            "-c",
            "fetch.recurseSubmodules=false",
        ]);
    if auth == "gh" {
        c.args([
            "-c",
            "credential.https://github.com.helper=!gh auth git-credential",
        ])
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_HOST", "github.com");
    }
    if let Some(p) = dir {
        c.arg("--git-dir").arg(p);
    }
    c
}

fn capped_read<R: Read, W: Write>(mut r: R, mut w: W, max: u64) -> io::Result<bool> {
    let count = io::copy(&mut r.by_ref().take(max + 1), &mut w)?;
    Ok(count <= max)
}
// Provider stderr can contain private origins, credentials or terminal escapes. Only classify it.
fn error(provider: &str, stderr: &[u8]) -> anyhow::Error {
    let s = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if s.contains("host key verification failed")
        || s.contains("remote host identification has changed")
    {
        anyhow!("HOST_KEY_MISMATCH: verify the SSH host key")
    } else if provider == "gh"
        || [
            "authentication",
            "permission denied",
            "not found",
            "could not read username",
            "terminal prompts disabled",
            "403",
            "401",
        ]
        .iter()
        .any(|p| s.contains(p))
    {
        anyhow!("AUTH_FAILED: repository or asset access denied; check provider credentials")
    } else {
        anyhow!("NETWORK_ERROR: Git provider could not complete the request")
    }
}
fn run<W: Write + Send>(
    c: &mut Command,
    max: u64,
    timeout: u64,
    provider: &str,
    writer: W,
) -> Result<(W, bool)> {
    let mut child = c
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if provider == "gh" && e.kind() == io::ErrorKind::NotFound {
                anyhow!("AUTH_REQUIRED: install gh and authenticate the intended account")
            } else {
                anyhow!("IO_ERROR: could not launch provider executable")
            }
        })?;
    let pid = child.id() as i32;
    let out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();
    let start = Instant::now();
    let (status, data, stderr) = thread::scope(|scope| -> Result<_> {
        let stdout = scope.spawn(move || {
            let mut w = writer;
            capped_read(out, &mut w, max).map(|ok| (w, ok))
        });
        let stderr = scope.spawn(move || {
            let mut buf = Vec::new();
            let mut err = err;
            let _ = err.by_ref().take(64 * 1024).read_to_end(&mut buf);
            let _ = io::copy(&mut err, &mut io::sink());
            buf
        });
        let mut timed_out = false;
        let status = loop {
            if let Some(s) = child.try_wait()? {
                break s;
            }
            if start.elapsed() >= Duration::from_secs(timeout) {
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
                timed_out = true;
                break child.wait()?;
            }
            thread::sleep(Duration::from_millis(2));
        };
        // A descendant must not keep inherited output pipes alive after the provider exits.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
        let stdout = stdout
            .join()
            .map_err(|_| anyhow!("IO_ERROR: provider output unavailable"))??;
        let stderr = stderr
            .join()
            .map_err(|_| anyhow!("IO_ERROR: provider diagnostics unavailable"))?;
        ensure!(!timed_out, "NETWORK_ERROR: provider request timed out");
        Ok((status, stdout, stderr))
    })?;
    ensure!(
        data.1,
        "INTEGRITY_ERROR: provider output exceeds the configured limit"
    );
    if !status.success() {
        return Err(error(provider, &stderr));
    }
    Ok(data)
}
fn command_bytes(c: &mut Command, max: u64, secs: u64, provider: &str) -> Result<Vec<u8>> {
    Ok(run(c, max, secs, provider, Vec::new())?.0)
}
fn as_text(v: Vec<u8>) -> Result<String> {
    Ok(String::from_utf8(v)
        .map_err(|_| anyhow!("CATALOG_INVALID: invalid Git metadata"))?
        .trim_end_matches('\n')
        .to_owned())
}
fn object_cmd<I, S>(cache: &Path, args: I, max: u64) -> Result<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    command_bytes(git(None, Some(cache)).args(args), max, 60, "git")
}
/// Kern initializes this bare repository itself. Refuse a modified cache configuration
/// before invoking Git within it (including origin rewrites, helpers and includes).
fn verify_bare_config(cache: &Path) -> Result<()> {
    let config = cache.join("config");
    let meta = match fs::symlink_metadata(&config) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        meta.is_file() && meta.len() <= 16384,
        "INTEGRITY_ERROR: unexpected Git cache configuration file"
    );
    let config_data = command_bytes(
        git(None, None)
            .args(["config", "--no-includes", "--null", "--list", "--file"])
            .arg(config),
        16384,
        60,
        "git",
    )?;
    let text = std::str::from_utf8(&config_data)?;
    let mut bare = false;
    for entry in text.split_terminator('\0') {
        let (k, v) = entry
            .split_once('\n')
            .context("INTEGRITY_ERROR: malformed Git cache configuration")?;
        ensure!(
            matches!(
                (k, v),
                ("core.repositoryformatversion", "0" | "1")
                    | ("core.filemode", "true" | "false")
                    | ("core.bare", "true")
                    | ("extensions.objectformat", "sha1" | "sha256")
            ),
            "INTEGRITY_ERROR: unexpected Git cache configuration"
        );
        bare |= k == "core.bare";
    }
    ensure!(bare, "INTEGRITY_ERROR: cache is not a bare Git repository");
    for entry in ["HEAD", "objects", "refs"] {
        let path = cache.join(entry);
        if let Ok(m) = fs::symlink_metadata(path) {
            ensure!(
                if entry == "HEAD" {
                    m.is_file()
                } else {
                    m.is_dir()
                },
                "INTEGRITY_ERROR: unexpected Git cache layout"
            );
        }
    }
    for name in [
        "commondir",
        "objects/info/alternates",
        "objects/info/http-alternates",
    ] {
        ensure!(
            fs::symlink_metadata(cache.join(name))
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound),
            "INTEGRITY_ERROR: cache cannot depend on external object storage"
        );
    }
    Ok(())
}

pub fn fetch(cache: &Path, s: &Source, branch: &str, secs: u64) -> Result<()> {
    ensure!(valid_ref(branch), "CATALOG_INVALID: invalid catalog branch");
    crate::private_dir(cache)?;
    verify_bare_config(cache)?;
    // file transport serves the explicitly selected local source through git-upload-pack.
    // It ignores executable repository-local settings (including uploadpack.packObjectsHook),
    // and GIT_NO_LAZY_FETCH prevents a partial source from invoking another transport.
    if !cache.join("HEAD").is_file() {
        let refs = as_text(command_bytes(
            git(Some(s), None).args([
                "ls-remote",
                "--refs",
                "--",
                &s.url,
                &format!("refs/heads/{branch}"),
            ]),
            4096,
            secs,
            &s.auth,
        )?)?;
        let hash = refs.split('\t').next().unwrap_or("");
        ensure!(oid(hash), "CATALOG_INVALID: catalog branch is missing");
        let format = if hash.len() == 64 {
            "--object-format=sha256"
        } else {
            "--object-format=sha1"
        };
        command_bytes(
            git(None, None)
                .args(["init", "--bare", "--quiet", "--template=", format])
                .arg(cache),
            4096,
            secs,
            "git",
        )?;
    }
    command_bytes(
        git(Some(s), Some(cache)).args([
            "fetch",
            "--quiet",
            "--atomic",
            "--prune",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--",
            &s.url,
            "+refs/heads/*:refs/kern/heads/*",
            "+refs/tags/*:refs/kern/tags/*",
        ]),
        4096,
        secs,
        &s.auth,
    )?;
    Ok(())
}

pub fn refs(cache: &Path) -> Result<std::collections::BTreeMap<String, String>> {
    let data = as_text(object_cmd(
        cache,
        [
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/kern/heads",
            "refs/kern/tags",
        ],
        8 * 1024 * 1024,
    )?)?;
    data.lines()
        .map(|line| {
            let (r, h) = line
                .split_once(' ')
                .ok_or_else(|| anyhow!("CATALOG_INVALID: invalid ref metadata"))?;
            ensure!(oid(h), "CATALOG_INVALID: invalid object ID");
            Ok((
                r.strip_prefix("refs/kern/")
                    .ok_or_else(|| anyhow!("CATALOG_INVALID: unknown ref namespace"))?
                    .into(),
                h.into(),
            ))
        })
        .collect()
}
pub fn resolve_obj(cache: &Path, spec: &str, kind: &str) -> Result<String> {
    let id = as_text(
        object_cmd(
            cache,
            ["rev-parse", "--verify", "--end-of-options", spec],
            256,
        )
        .map_err(|_| anyhow!("CATALOG_INVALID: required Git {kind} missing"))?,
    )?;
    ensure!(
        oid(&id) && as_text(object_cmd(cache, ["cat-file", "-t", &id], 32)?)? == kind,
        "CATALOG_INVALID: unexpected Git object kind"
    );
    Ok(id)
}
pub fn retain_objects<'a>(cache: &Path, ids: impl Iterator<Item = &'a String>) -> Result<()> {
    let ids = ids.collect::<std::collections::BTreeSet<_>>();
    let mut input = tempfile::tempfile_in(cache)?;
    for id in ids {
        ensure!(oid(id), "CATALOG_INVALID: invalid object ID");
        writeln!(input, "update refs/kern/retained/{id} {id}")?;
    }
    input.rewind()?;
    command_bytes(
        git(None, Some(cache))
            .args(["update-ref", "--stdin"])
            .stdin(Stdio::from(input)),
        256,
        60,
        "git",
    )?;
    Ok(())
}
pub fn blob(cache: &Path, tree: &str, path: &str, max: u64) -> Result<Vec<u8>> {
    safe_path(path)?;
    let id = resolve_obj(cache, &format!("{tree}:{path}"), "blob")?;
    object_cmd(cache, ["cat-file", "blob", &id], max)
}
pub struct Entry {
    pub mode: String,
    pub id: String,
    pub name: String,
    pub size: u64,
}
pub fn entries(cache: &Path, tree: &str, recursive: bool, max_files: usize) -> Result<Vec<Entry>> {
    ensure!(oid(tree), "CATALOG_INVALID: invalid Git tree ID");
    let data = object_cmd(
        cache,
        [
            "ls-tree",
            if recursive { "-lrz" } else { "-lz" },
            "--full-tree",
            tree,
        ],
        (max_files as u64)
            .saturating_mul(4250)
            .min(64 * 1024 * 1024),
    )?;
    let mut out = Vec::new();
    for rec in data.split(|&b| b == 0).filter(|r| !r.is_empty()) {
        ensure!(
            out.len() < max_files,
            "INTEGRITY_ERROR: tree exceeds entry limit"
        );
        let rec = std::str::from_utf8(rec)
            .map_err(|_| anyhow!("INTEGRITY_ERROR: tree path is not UTF-8"))?;
        let (head, name) = rec
            .split_once('\t')
            .ok_or_else(|| anyhow!("CATALOG_INVALID: malformed tree entry"))?;
        safe_path(name)?;
        let mut cols = head.split_ascii_whitespace();
        let mode = cols.next().unwrap_or("");
        let kind = cols.next();
        let id = cols.next().unwrap_or("");
        let size = cols.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        ensure!(
            oid(id) && kind == Some("blob") && matches!(mode, "100644" | "100755"),
            "INTEGRITY_ERROR: unsupported entry in Git tree"
        );
        out.push(Entry {
            mode: mode.into(),
            id: id.into(),
            name: name.into(),
            size,
        });
    }
    Ok(out)
}
pub fn payload_entries(cache: &Path, tree: &str, limits: Limits) -> Result<Vec<Entry>> {
    let files = entries(cache, tree, true, limits.files)?;
    let total = files
        .iter()
        .try_fold(0u64, |a, e| a.checked_add(e.size))
        .ok_or_else(|| anyhow!("INTEGRITY_ERROR: payload length overflow"))?;
    ensure!(
        total <= limits.payload_bytes,
        "INTEGRITY_ERROR: payload exceeds configured size limit"
    );
    Ok(files)
}
pub fn extract(cache: &Path, tree: &str, dest: &Path, limits: Limits) -> Result<()> {
    let files = payload_entries(cache, tree, limits)?;
    let stage = crate::payload::StagingRoot::open(dest)?;
    for e in files {
        let file = stage.file(&e.name, e.mode == "100755")?;
        let (file, _) = run(
            git(None, Some(cache)).args(["cat-file", "blob", &e.id]),
            e.size,
            limits.timeout_seconds,
            "git",
            file,
        )?;
        ensure!(
            file.metadata()?.len() == e.size,
            "INTEGRITY_ERROR: Git blob size mismatch"
        );
    }
    Ok(())
}
pub(crate) fn validated_git_payload(
    git_dir: &Path,
    commit: &str,
    path: &str,
    limits: Limits,
) -> Result<super::Manifest> {
    let tree = resolve_obj(git_dir, &format!("{commit}:{path}"), "tree")?;
    let stage = tempfile::tempdir()?;
    extract(git_dir, &tree, stage.path(), limits)?;
    super::validate_payload(stage.path())
}

pub fn is_ancestor(cache: &Path, old: &str, new: &str) -> Result<bool> {
    ensure!(
        oid(old) && oid(new),
        "CATALOG_INVALID: invalid commit identity"
    );
    let base = object_cmd(cache, ["merge-base", "--all", old, new], 4096);
    // Unrelated histories have no merge base. Verify both commits exist first.
    resolve_obj(cache, old, "commit")?;
    resolve_obj(cache, new, "commit")?;
    match base {
        Ok(output) => Ok(as_text(output)?.lines().any(|b| b == old)),
        Err(_) => Ok(false),
    }
}
pub fn download(
    source: &Source,
    tag: &str,
    asset: &str,
    file: fs::File,
    max: u64,
    secs: u64,
) -> Result<String> {
    ensure!(
        source.asset_auth.as_deref() == Some("gh"),
        "AUTH_REQUIRED: authorize gh for GitHub Release assets"
    );
    let repo = source.github_repo.as_ref().ok_or_else(|| {
        anyhow!("AUTH_REQUIRED: release asset provider is unavailable for this origin")
    })?;
    let mut s = source.clone();
    s.observe_account(secs)?;
    run(
        gh().args([
            "release",
            "download",
            tag,
            "--repo",
            repo,
            "--pattern",
            asset,
            "--output",
            "-",
        ]),
        max,
        secs,
        "gh",
        file,
    )?;
    s.account
        .ok_or_else(|| anyhow!("AUTH_FAILED: no verified GitHub identity"))
}
pub fn cache_dir(ctx: &crate::Context, uuid: &str) -> Result<PathBuf> {
    let uuid = uuid::Uuid::parse_str(uuid)?;
    let dir = ctx.cache.join("git").join(uuid.to_string());
    super::cache_gc::check_chain(&ctx.cache, &dir)?;
    verify_bare_config(&dir)?;
    Ok(dir)
}
pub fn root_entry_exists(cache: &Path, commit: &str, name: &str) -> Result<bool> {
    Ok(!object_cmd(cache, ["ls-tree", "-z", commit, "--", name], 4096)?.is_empty())
}
pub fn probe(s: &Source, branch: &str, secs: u64) -> Result<()> {
    let output = command_bytes(
        git(Some(s), None).args([
            "ls-remote",
            "--exit-code",
            "--refs",
            "--",
            &s.url,
            &format!("refs/heads/{branch}"),
        ]),
        4096,
        secs,
        &s.auth,
    )?;
    ensure!(
        !output.is_empty(),
        "CATALOG_INVALID: catalog branch missing"
    );
    Ok(())
}
