use anyhow::Context as _;
use kern_core::{Context, Result};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Write},
    thread::JoinHandle,
};

const MAX_FRAME: usize = 1024 * 1024;
const MAX_BATCH: usize = 64;
const MAX_WORKERS: usize = 8;

fn failure(id: &Value, code: i32, message: &str, data: Option<Value>) -> Value {
    let mut e = json!({"code":code,"message":message});
    if let Some(data) = data {
        e["data"] = data;
    }
    json!({"jsonrpc":"2.0","id":id,"error":e})
}

enum RpcError {
    Missing,
    Params(&'static str),
    Domain(anyhow::Error),
}
impl From<anyhow::Error> for RpcError {
    fn from(e: anyhow::Error) -> Self {
        Self::Domain(e)
    }
}
type Reply = std::result::Result<Value, RpcError>;
struct Server {
    ctx: Context,
    workers: Vec<JoinHandle<()>>,
}

fn required<'a>(p: &'a Value, key: &str) -> std::result::Result<&'a str, RpcError> {
    p[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(RpcError::Params("Missing or invalid string parameter"))
}
fn query_allowed(m: &str) -> bool {
    matches!(
        m,
        "system.capabilities"
            | "system.version"
            | "system.health"
            | "repositories.list"
            | "repositories.info"
            | "repositories.doctor"
            | "packages.search"
            | "packages.list"
            | "packages.info"
            | "packages.versions"
            | "packages.history"
            | "updates.list"
            | "shims.list"
            | "operations.list"
            | "config.get"
            | "runtime.run"
    )
}
/// Each request describes a public operation. Internal resolver fields live only in stored plans.
fn fields(method: &str) -> &'static [&'static str] {
    match method {
        "packages.search" => &["query", "repo", "tag", "category", "limit", "cursor"],
        "packages.list" => &["available", "repo", "limit", "cursor", "tag", "category"],
        "repositories.list" | "shims.list" | "operations.list" => &["limit", "cursor"],
        "updates.list" => &["id", "limit", "cursor", "offline"],
        "repositories.info" => &["alias"],
        "repositories.doctor" => &["alias", "offline"],
        "packages.info" => &["id"],
        "packages.versions" | "packages.history" => &["id", "limit", "cursor"],
        "runtime.run" => &[
            "id",
            "command",
            "args",
            "input",
            "input_base64",
            "timeout_ms",
        ],
        "transactions.plan" => &["action", "params"],
        "transactions.apply" => &["plan_id", "approvals"],
        "transactions.status" | "transactions.cancel" => &["operation_id"],
        "repositories.add" => &[
            "alias",
            "url",
            "auth",
            "asset_auth",
            "expected_account",
            "catalog_branch",
            "offline",
        ],
        "repositories.refresh" => &["alias", "all"],
        "repositories.rename" => &["alias", "new_alias"],
        "repositories.enable" | "repositories.disable" | "repositories.remove" => &["alias"],
        "packages.install" | "packages.track" => &[
            "id",
            "release",
            "version",
            "prerelease",
            "branch",
            "distribution",
            "offline",
            "allow_rewind",
            "allow_yanked",
        ],
        "packages.update" => &["id", "all", "allow_rewind", "allow_yanked", "offline"],
        "packages.pin" | "packages.unpin" | "packages.rollback" => &["id"],
        "packages.uninstall" => &["id", "purge"],
        "shims.expose" => &["id", "command", "as"],
        "shims.unexpose" => &["name"],
        "dev.install" => &["path"],
        "config.set" => &["key", "value"],
        _ => &[],
    }
}
fn check_params(m: &str, p: &Value) -> std::result::Result<(), RpcError> {
    if !p.is_object() {
        return Err(RpcError::Params("Use named object parameters"));
    }
    if p.as_object()
        .unwrap()
        .keys()
        .any(|key| !fields(m).contains(&key.as_str()))
    {
        return Err(RpcError::Params("Unknown parameter for this method"));
    }
    if (m == "packages.update" && (p["all"] == true) == p["id"].is_string())
        || (m == "repositories.refresh" && (p["all"] == true) == p["alias"].is_string())
    {
        return Err(RpcError::Params("Choose exactly one target or all"));
    }
    if matches!(m, "packages.install" | "packages.track") {
        let count = usize::from(p["release"] == true)
            + usize::from(p["branch"].is_string())
            + usize::from(p["version"].is_string());
        if count > 1
            || (p.get("branch").is_some() && p.get("distribution").is_some())
            || (p["prerelease"] == true && (p["branch"].is_string() || p["version"].is_string()))
            || (m == "packages.track" && count == 0 && p.get("distribution").is_none())
        {
            return Err(RpcError::Params("Invalid tracking selector combination"));
        }
    }
    for key in [
        "id",
        "alias",
        "url",
        "auth",
        "asset_auth",
        "expected_account",
        "catalog_branch",
        "command",
        "query",
        "repo",
        "tag",
        "category",
        "distribution",
        "branch",
        "version",
        "cursor",
        "input",
        "input_base64",
        "name",
        "as",
        "new_alias",
        "path",
        "operation_id",
        "plan_id",
    ] {
        if p.get(key).is_some_and(|v| !v.is_string()) {
            return Err(RpcError::Params("Expected a string parameter"));
        }
    }
    for key in [
        "offline",
        "available",
        "release",
        "prerelease",
        "all",
        "allow_yanked",
        "allow_rewind",
        "confirm_purge",
        "purge",
        "trust",
    ] {
        if p.get(key).is_some_and(|v| !v.is_boolean()) {
            return Err(RpcError::Params("Expected a boolean parameter"));
        }
    }
    for key in ["args", "approvals"] {
        if p.get(key)
            .is_some_and(|v| !v.as_array().is_some_and(|a| a.iter().all(Value::is_string)))
        {
            return Err(RpcError::Params("Expected an array of strings"));
        }
    }
    if p.get("limit")
        .is_some_and(|v| !v.as_u64().is_some_and(|n| (1..=1000).contains(&n)))
    {
        return Err(RpcError::Params("limit must be 1 through 1000"));
    }
    if p.get("timeout_ms")
        .is_some_and(|v| !v.as_u64().is_some_and(|n| (1..=60000).contains(&n)))
    {
        return Err(RpcError::Params("timeout_ms must be 1 through 60000"));
    }
    if p["approvals"].as_array().is_some_and(|a| {
        a.iter().any(|v| {
            !matches!(
                v.as_str(),
                Some("trust" | "confirm_purge" | "allow_rewind" | "allow_yanked")
            )
        })
    }) {
        return Err(RpcError::Params("Unknown approval"));
    }
    for (field, allowed) in [
        ("distribution", &["git", "artifact"][..]),
        ("auth", &["local", "ssh", "gh", "public"][..]),
        ("asset_auth", &["gh"][..]),
    ] {
        if p[field].as_str().is_some_and(|s| !allowed.contains(&s)) {
            return Err(RpcError::Params("Unknown option"));
        }
    }
    let keys: &[&str] = match m {
        "repositories.add" => &["alias", "url"],
        "repositories.rename" => &["alias", "new_alias"],
        "repositories.info"
        | "repositories.doctor"
        | "repositories.enable"
        | "repositories.remove"
        | "repositories.disable" => &["alias"],
        "packages.info" | "packages.versions" | "packages.history" | "packages.install"
        | "packages.track" | "packages.pin" | "packages.unpin" | "packages.rollback"
        | "packages.uninstall" | "shims.expose" | "runtime.run" => &["id"],
        "shims.unexpose" => &["name"],
        "dev.install" => &["path"],
        "config.set" => &["key"],
        _ => &[],
    };
    for key in keys {
        required(p, key)?;
    }
    if m == "config.set" && !(p["value"].is_string() || p["value"].is_i64() || p["value"].is_u64())
    {
        return Err(RpcError::Params("Expected an integer setting"));
    }
    if p.get("input").is_some() && p.get("input_base64").is_some() {
        return Err(RpcError::Params("Choose one input encoding"));
    }
    Ok(())
}
impl Server {
    fn invoke(&mut self, m: &str, p: &Value) -> Reply {
        if !query_allowed(m)
            && !matches!(
                m,
                "transactions.plan"
                    | "transactions.apply"
                    | "transactions.status"
                    | "transactions.cancel"
            )
        {
            return Err(RpcError::Missing);
        }
        check_params(m, p)?;
        match m {
            "transactions.plan" => {
                let action = required(p, "action")?;
                if !super::cli::is_mutation(action) {
                    return Err(RpcError::Params("Unknown transaction action"));
                }
                let params = p.get("params").cloned().unwrap_or(json!({}));
                check_params(action, &params)?;
                Ok(self.ctx.plan(action, &params)?)
            }
            "transactions.apply" => {
                let plan_id = required(p, "plan_id")?;
                let approvals: Vec<String> = p["approvals"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                self.workers.retain(|w| !w.is_finished());
                if self.workers.len() >= MAX_WORKERS {
                    return Err(RpcError::Domain(anyhow::anyhow!(
                        "BUSY: too many operations"
                    )));
                }
                let accepted = self.ctx.start_apply(plan_id, &approvals)?;
                let id = accepted["operation_id"]
                    .as_str()
                    .context("operation ID missing")?
                    .to_owned();
                self.workers.push(std::thread::spawn(move || {
                    if let Ok(ctx) = Context::open() {
                        let _ = ctx.finish_apply(&id);
                    }
                }));
                Ok(accepted)
            }
            "transactions.status" | "transactions.cancel" => {
                required(p, "operation_id")?;
                Ok(self.ctx.query(
                    if m == "transactions.status" {
                        "operations.status"
                    } else {
                        "operations.cancel"
                    },
                    p,
                )?)
            }
            "system.capabilities" => {
                let mut v = self.ctx.query(m, p)?;
                v["rpc_limits"] = json!({"frame_bytes":MAX_FRAME,"batch":MAX_BATCH,"pending_operations":MAX_WORKERS,"timeout_ms":60000});
                Ok(v)
            }
            "runtime.run" => {
                let mut capture = p.clone();
                capture["_watch_protocol_output"] = Value::Bool(true);
                Ok(self.ctx.query(m, &capture)?)
            }
            m if query_allowed(m) => Ok(self.ctx.query(m, p)?),
            _ => Err(RpcError::Missing),
        }
    }
    fn request(&mut self, v: &Value) -> Option<Value> {
        let id = v.get("id").unwrap_or(&Value::Null);
        if !v.is_object()
            || v["jsonrpc"] != "2.0"
            || !v["method"].is_string()
            || !(id.is_null() || id.is_number() || id.is_string())
        {
            return Some(failure(&Value::Null, -32600, "Invalid Request", None));
        }
        let result = self.invoke(
            v["method"].as_str().unwrap(),
            v.get("params").unwrap_or(&json!({})),
        );
        v.get("id")?;
        Some(match result {
            Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
            Err(RpcError::Missing) => failure(id, -32601, "Method not found", None),
            Err(RpcError::Params(msg)) => failure(id, -32602, msg, None),
            Err(RpcError::Domain(e)) => {
                let code = super::cli::domain_code(&e);
                if matches!(code, "INVALID_PARAMS" | "INVALID_INPUT") {
                    failure(
                        id,
                        -32602,
                        &super::safe(&e.to_string()),
                        Some(json!({"code":code})),
                    )
                } else {
                    failure(
                        id,
                        -32020,
                        &super::safe(&e.to_string()),
                        Some(json!({"code":code})),
                    )
                }
            }
        })
    }
    fn frame(&mut self, b: &[u8]) -> Option<Value> {
        match serde_json::from_slice(b) {
            Err(_) => Some(failure(&Value::Null, -32700, "Parse error", None)),
            Ok(Value::Array(v)) if v.is_empty() || v.len() > MAX_BATCH => {
                Some(failure(&Value::Null, -32600, "Invalid batch size", None))
            }
            Ok(Value::Array(v)) => {
                let responses: Vec<_> = v.iter().filter_map(|item| self.request(item)).collect();
                (!responses.is_empty()).then_some(Value::Array(responses))
            }
            Ok(v) => self.request(&v),
        }
    }
}
/// Read and discard an oversized frame without allocating its full length.
fn read_frame(r: &mut impl BufRead, buf: &mut Vec<u8>) -> io::Result<Option<bool>> {
    buf.clear();
    let mut too_large = false;
    loop {
        let bytes = r.fill_buf()?;
        if bytes.is_empty() {
            return Ok((too_large || !buf.is_empty()).then_some(!too_large));
        }
        let newline = bytes.iter().position(|b| *b == b'\n');
        let len = newline.unwrap_or(bytes.len());
        if buf.len().saturating_add(len) > MAX_FRAME {
            too_large = true;
        }
        if !too_large {
            buf.extend_from_slice(&bytes[..len]);
        }
        r.consume(len + usize::from(newline.is_some()));
        if newline.is_some() {
            return Ok(Some(!too_large));
        }
    }
}
pub(super) fn serve() -> Result<()> {
    let mut server = Server {
        ctx: Context::open()?,
        workers: vec![],
    };
    let (mut input, mut output) = (io::stdin().lock(), io::stdout().lock());
    let mut buf = Vec::new();
    while let Some(valid) = read_frame(&mut input, &mut buf)? {
        let reply = if valid {
            server.frame(&buf)
        } else {
            Some(failure(&Value::Null, -32600, "Frame exceeds one MiB", None))
        };
        if let Some(v) = reply {
            serde_json::to_writer(&mut output, &v)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
    for worker in server.workers {
        let _ = worker.join();
    }
    Ok(())
}
