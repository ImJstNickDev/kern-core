use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    env,
    ffi::OsStr,
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::process::{CommandExt, ExitStatusExt},
    },
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

pub(super) fn executable(path: &Path) -> bool {
    use rustix::fs::{Access, AtFlags, CWD, accessat};
    fs::metadata(path).is_ok_and(|m| m.is_file())
        && accessat(CWD, path, Access::EXEC_OK, AtFlags::EACCESS).is_ok()
}
pub(super) fn in_path(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .any(|d| executable(&d.join(name)))
}
pub(super) fn missing(m: &registry::Manifest) -> Vec<String> {
    m.dependencies
        .commands
        .iter()
        .filter(|s| !in_path(s))
        .cloned()
        .collect()
}
struct Prepared {
    command: Command,
    _lease: File,
    interactive: bool,
}
fn prepare(ctx: &Context, id: &str, command: Option<&str>, args: &[OsString]) -> Result<Prepared> {
    let _lock = ctx.lock()?;
    let a = lookup(ctx, id)?.active;
    let lease = maintenance::lease(ctx, &a.key(), &a.revision, false)?
        .context("BUSY: revision in use exclusively")?;
    let m = a.typed()?;
    let missing = missing(&m);
    ensure!(
        missing.is_empty(),
        "DEPENDENCY_MISSING: {}",
        missing.join(", ")
    );
    let name = command.unwrap_or(&m.runtime.default_command);
    let c = m
        .commands
        .iter()
        .find(|c| c.name == name)
        .context("COMMAND_NOT_FOUND: command is absent from this revision")?;
    let payload = a.payload(ctx);
    maintenance::check_dir(&ctx.data, &payload)?;
    let entry = payload.join(&c.entrypoint);
    maintenance::check_dir(
        &payload,
        entry
            .parent()
            .context("INTEGRITY_ERROR: entrypoint parent")?,
    )?;
    ensure!(
        entry.symlink_metadata()?.is_file() && executable(&entry),
        "INTEGRITY_ERROR: invalid executable"
    );
    let mut child = Command::new(entry);
    child.args(args);
    for (key, _) in env::vars_os() {
        if let Some(k) = key.to_str()
            && (k.starts_with("KERN_")
                || k.starts_with("GIT_")
                || matches!(
                    k,
                    "GH_TOKEN"
                        | "GITHUB_TOKEN"
                        | "GH_ENTERPRISE_TOKEN"
                        | "GITHUB_ENTERPRISE_TOKEN"
                        | "GH_DEBUG"
                        | "GH_HOST"
                        | "SSH_ASKPASS"
                ))
        {
            child.env_remove(key);
        }
    }
    registry::host_compatible(&m)?;
    child
        .env("KERN_VERSION", env!("CARGO_PKG_VERSION"))
        .env("KERN_RUNTIME_API", "1")
        .env("KERN_PACKAGE_ID", a.key())
        .env("KERN_PACKAGE_NAME", &a.name)
        .env("KERN_PACKAGE_VERSION", &a.version)
        .env("KERN_COMMAND", name)
        .env(
            "KERN_TRACKING",
            if a.policy.kind == "fixed" {
                "release"
            } else {
                &a.policy.kind
            },
        )
        .env("KERN_REVISION_ID", &a.revision)
        .env("KERN_SOURCE_COMMIT", &a.commit)
        .env("KERN_SOURCE_REF", &a.source_ref)
        .env("KERN_PACKAGE_DIR", payload);
    let sub = Path::new("utilities").join(&a.uuid).join(&a.name);
    for (key, base) in [
        ("KERN_CONFIG_DIR", &ctx.config),
        ("KERN_STATE_DIR", &ctx.state),
        ("KERN_DATA_DIR", &ctx.data),
        ("KERN_CACHE_DIR", &ctx.cache),
    ] {
        child.env(key, maintenance::ensure_area(base, &sub)?);
    }
    // Preserve the lease if the manager is killed while a managed entrypoint is alive.
    // Detached descendants may conservatively extend the lock if they inherit this descriptor.
    let fd = lease.as_raw_fd();
    unsafe {
        child.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
            Ok(())
        });
    }
    Ok(Prepared {
        command: child,
        _lease: lease,
        interactive: c.interactive,
    })
}
fn code(s: ExitStatus) -> i32 {
    s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(1))
}

pub(super) fn run(
    ctx: &Context,
    id: &str,
    command: Option<&str>,
    args: &[OsString],
) -> Result<i32> {
    let mut p = prepare(ctx, id, command, args)?;
    // Same foreground process group as the caller lets the terminal and shell
    // stop/resume both processes together. Also forward signals sent to Kern alone.
    let signals = [libc::SIGINT, libc::SIGHUP, libc::SIGTERM, libc::SIGQUIT];
    use signal_hook::{
        iterator::{SignalsInfo, exfiltrator::WithOrigin},
        low_level::siginfo::Cause,
    };
    let mut sigs = SignalsInfo::<WithOrigin>::new(signals)?;
    let handle = sigs.handle();
    let mut child = p
        .command
        .spawn()
        .context("EXEC_FAILED: cannot start utility")?;
    let pid = child.id() as libc::pid_t;
    let guard = std::sync::Arc::new(std::sync::Mutex::new(Some(pid)));
    let running = guard.clone();
    let listener = std::thread::spawn(move || {
        for origin in sigs.forever() {
            // A Linux terminal already delivered this keystroke to the whole
            // foreground group. Signals sent to the supervisor PID need forwarding.
            if matches!(origin.signal, libc::SIGINT | libc::SIGQUIT)
                && origin.cause == Cause::Kernel
            {
                continue;
            }
            if let Some(pid) = *running.lock().unwrap_or_else(|e| e.into_inner()) {
                unsafe {
                    libc::kill(pid, origin.signal);
                }
            }
        }
    });
    let result = child.wait();
    *guard.lock().unwrap_or_else(|e| e.into_inner()) = None;
    handle.close();
    let _ = listener.join();
    Ok(code(result?))
}
const STREAM_LIMIT: usize = 1_048_576;
fn nonblocking(f: &impl AsRawFd) -> Result<()> {
    let fd = f.as_raw_fd();
    // fcntl only changes the local endpoint flags of the pipe.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error().into());
        }
    }
    Ok(())
}
#[derive(Default)]
struct Capture {
    data: Vec<u8>,
    truncated: bool,
}
impl Capture {
    // Bound work per turn so a busy writer cannot prevent timeout checks.
    fn drain(&mut self, pipe: &mut impl Read) -> Result<bool> {
        let mut buf = [0u8; 16 * 1024];
        for _ in 0..8 {
            match pipe.read(&mut buf) {
                Ok(0) => return Ok(true),
                Ok(n) => {
                    let keep = n.min(STREAM_LIMIT - self.data.len());
                    self.data.extend_from_slice(&buf[..keep]);
                    self.truncated |= keep < n;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(false)
    }
    fn fields(&self, result: &mut Value, key: &str) {
        if let Ok(s) = std::str::from_utf8(&self.data) {
            result[key] = json!(s);
            result[format!("{key}_encoding")] = json!("utf8");
        } else {
            result[key] = json!(STANDARD.encode(&self.data));
            result[format!("{key}_encoding")] = json!("base64");
        }
        result[format!("{key}_truncated")] = json!(self.truncated);
    }
}
struct ProcessGroup {
    child: Child,
    reaped: bool,
}
impl ProcessGroup {
    fn exited(&self) -> Result<bool> {
        // Keep the group leader waitable until all pipes are drained. Its PID
        // then cannot be recycled as an unrelated group before cleanup.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        if unsafe { libc::waitid(libc::P_PID, self.child.id(), &mut info, flags) } < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                return Ok(false);
            }
            return Err(err.into());
        }
        Ok(unsafe { info.si_pid() } != 0)
    }
    fn finish(&mut self) -> Result<ExitStatus> {
        unsafe {
            libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL);
        }
        let status = self.child.wait()?;
        self.reaped = true;
        Ok(status)
    }
}
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = self.finish();
        }
    }
}
pub(super) fn capture(ctx: &Context, p: &Value) -> Result<Value> {
    let id = field(p, "id")?;
    let args = match p.get("args") {
        None => Vec::new(),
        Some(v) => v
            .as_array()
            .context("INVALID_PARAMS: args must be an array")?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(OsStr::new)
                    .map(OsStr::to_owned)
                    .context("INVALID_PARAMS: arguments must be strings")
            })
            .collect::<Result<Vec<_>>>()?,
    };
    let input = match (p.get("input"), p.get("input_base64")) {
        (Some(_), Some(_)) => bail!("INVALID_PARAMS: choose one input encoding"),
        (Some(v), None) => v
            .as_str()
            .context("INVALID_PARAMS: input must be a string")?
            .as_bytes()
            .to_vec(),
        (None, Some(v)) => STANDARD
            .decode(
                v.as_str()
                    .context("INVALID_PARAMS: input_base64 must be a string")?,
            )
            .context("INVALID_PARAMS: invalid base64")?,
        _ => Vec::new(),
    };
    ensure!(
        input.len() <= STREAM_LIMIT,
        "INVALID_PARAMS: input exceeds 1 MiB"
    );
    let timeout = p
        .get("timeout_ms")
        .map(|v| {
            v.as_u64()
                .context("INVALID_PARAMS: timeout_ms must be unsigned")
        })
        .transpose()?
        .unwrap_or(30_000);
    ensure!(
        (1..=60_000).contains(&timeout),
        "INVALID_PARAMS: timeout_ms must be 1..60000"
    );
    let mut proc = prepare(ctx, id, p["command"].as_str(), &args)?;
    ensure!(
        !proc.interactive,
        "INTERACTIVE_COMMAND: runtime RPC requires a noninteractive command"
    );
    let supervisor = std::process::id() as libc::pid_t;
    // Also terminate the direct RPC child if its supervising server is killed.
    unsafe {
        proc.command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != supervisor {
                libc::_exit(125);
            }
            Ok(())
        });
    }
    let mut group = ProcessGroup {
        reaped: false,
        child: proc
            .command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .context("EXEC_FAILED: cannot start utility")?,
    };
    let mut stdin = group.child.stdin.take();
    let mut stdout = group.child.stdout.take().unwrap();
    let mut stderr = group.child.stderr.take().unwrap();
    nonblocking(stdin.as_ref().unwrap())?;
    nonblocking(&stdout)?;
    nonblocking(&stderr)?;
    let mut out = Capture::default();
    let mut err = Capture::default();
    let deadline = Instant::now() + Duration::from_millis(timeout);
    let mut offset = 0;
    let mut timed_out = false;
    let mut exited = false;
    loop {
        let out_closed = out.drain(&mut stdout)?;
        let err_closed = err.drain(&mut stderr)?;
        if let Some(f) = stdin.as_mut() {
            if offset == input.len() {
                stdin.take();
            } else {
                match f.write(&input[offset..]) {
                    Ok(n) => offset += n,
                    Err(e)
                        if e.kind() == io::ErrorKind::WouldBlock
                            || e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {
                        stdin.take();
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }
        if !exited {
            exited = group.exited()?;
        }
        if exited && out_closed && err_closed {
            break;
        }
        if yes(p, "_watch_protocol_output") {
            let mut peer = libc::pollfd {
                fd: libc::STDOUT_FILENO,
                events: 0,
                revents: 0,
            };
            if unsafe { libc::poll(&mut peer, 1, 0) } > 0
                && peer.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0
            {
                bail!("CANCELLED: runtime client disconnected")
            }
        }
        if Instant::now() >= deadline {
            timed_out = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let status = group.finish()?;
    if timed_out {
        out.drain(&mut stdout)?;
        err.drain(&mut stderr)?;
    }
    let mut result = json!({"exit_code":code(status),"timed_out":timed_out});
    out.fields(&mut result, "stdout");
    err.fields(&mut result, "stderr");
    Ok(result)
}
