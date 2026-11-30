use anyhow::{Context as _, anyhow, bail};
use clap::{Arg, ArgAction, ArgMatches, Command, builder::OsStringValueParser};
use kern_core::{Context, Result};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::{self, IsTerminal, Write},
    path::Path,
};

fn arg(name: &'static str) -> Arg {
    Arg::new(name).required(true)
}
fn opt(name: &'static str) -> Arg {
    Arg::new(name).long(name)
}
fn flag(name: &'static str) -> Arg {
    opt(name).action(ArgAction::SetTrue)
}
fn cmd(name: &'static str, about: &'static str) -> Command {
    Command::new(name).about(about)
}
fn group(name: &'static str, about: &'static str) -> Command {
    cmd(name, about)
        .subcommand_required(true)
        .arg_required_else_help(true)
}
fn target(name: &'static str, about: &'static str) -> Command {
    cmd(name, about).arg(arg("id"))
}
fn modifying(c: Command) -> Command {
    c.arg(flag("yes")).arg(flag("dry-run"))
}
fn selector(c: Command) -> Command {
    c.arg(flag("release").conflicts_with_all(["version", "branch"]))
        .arg(opt("version").conflicts_with("branch"))
        .arg(opt("branch"))
        .arg(
            opt("distribution")
                .value_parser(["git", "artifact"])
                .conflicts_with("branch"),
        )
        .arg(flag("prerelease").conflicts_with_all(["branch", "version"]))
        .arg(flag("allow-yanked"))
        .arg(flag("allow-rewind"))
        .arg(flag("offline"))
}
fn filter(c: Command) -> Command {
    c.arg(opt("repo"))
        .arg(opt("category"))
        .arg(opt("tag"))
        .arg(opt("limit").value_parser(clap::value_parser!(u64)))
        .arg(opt("cursor"))
}
fn child_args() -> Arg {
    Arg::new("args")
        .value_parser(OsStringValueParser::new())
        .last(true)
        .num_args(0..)
}
fn repo_cmd() -> Command {
    let mut c = group("repo", "Manage package repositories")
        .subcommand(modifying(
            cmd(
                "add",
                "Connect a repository after reviewing its origin and UUID",
            )
            .arg(arg("alias"))
            .arg(arg("url"))
            .arg(opt("auth").value_parser(["local", "public", "ssh", "gh"]))
            .arg(opt("expected-account"))
            .arg(flag("offline"))
            .arg(opt("catalog-branch"))
            .arg(opt("asset-auth").value_parser(["gh"]))
            .arg(flag("trust")),
        ))
        .subcommand(cmd("list", "Show configured repositories"))
        .subcommand(modifying(
            cmd("refresh", "Refresh one or all cached catalogs")
                .arg(Arg::new("alias").required_unless_present("all"))
                .arg(flag("all").conflicts_with("alias")),
        ))
        .subcommand(modifying(
            cmd("rename", "Change a repository alias")
                .arg(arg("alias"))
                .arg(arg("new-alias")),
        ));
    for action in ["enable", "disable", "remove"] {
        c = c.subcommand(modifying(
            cmd(action, "Change repository availability").arg(arg("alias")),
        ));
    }
    c = c.subcommand(cmd("info", "Inspect repository metadata").arg(arg("alias")));
    c = c.subcommand(
        cmd("doctor", "Check repository authentication and access")
            .arg(arg("alias"))
            .arg(flag("offline")),
    );
    c
}
fn dev_cmd() -> Command {
    let path = || Arg::new("path").default_value(".");
    group("dev", "Work on packages and registry catalogs")
        .subcommand(
            cmd("init", "Create an unpublished package skeleton")
                .arg(arg("name"))
                .arg(opt("path")),
        )
        .subcommand(cmd("validate", "Validate a working tree").arg(path()))
        .subcommand(
            cmd("pack", "Pack and checksum a validated payload")
                .arg(path())
                .arg(opt("output").required(true)),
        )
        .subcommand(modifying(
            cmd(
                "install",
                "Install an approved snapshot of a local working tree",
            )
            .arg(arg("path")),
        ))
        .subcommand(
            cmd("run", "Run a development working tree")
                .arg(arg("path"))
                .arg(child_args()),
        )
        .subcommand(
            group("repo", "Work on a registry")
                .subcommand(cmd("init", "Create a registry").arg(path()))
                .subcommand(
                    cmd("validate", "Validate a registry and release provenance")
                        .arg(path())
                        .arg(
                            opt("asset-dir")
                                .help("Directory containing release archives to verify"),
                        ),
                )
                .subcommand(
                    cmd("index", "Index one tagged package")
                        .arg(arg("path"))
                        .arg(opt("tag").required(true))
                        .arg(
                            opt("asset-dir")
                                .help("Directory containing existing release archives to verify"),
                        ),
                ),
        )
}

pub(super) fn command() -> Command {
    let mut c = cmd("kern", "Discover, install and run independent utilities")
        .version(env!("CARGO_PKG_VERSION"))
        .allow_external_subcommands(true)
        .external_subcommand_value_parser(OsStringValueParser::new())
        .arg(
            flag("json")
                .global(true)
                .help("Write manager results as JSON"),
        )
        .arg(
            flag("quiet")
                .global(true)
                .conflicts_with("verbose")
                .help("Suppress ordinary manager output"),
        )
        .arg(
            flag("verbose")
                .global(true)
                .help("Show operation details on stderr"),
        )
        .arg(
            flag("no-color")
                .global(true)
                .help("Disable colored manager output"),
        )
        .subcommand(cmd("tui", "Open the interactive store"))
        .subcommand(filter(
            cmd("search", "Search cached catalogs").arg(arg("query")),
        ))
        .subcommand(filter(
            cmd("list", "List installed or available packages").arg(flag("available")),
        ))
        .subcommand(target(
            "info",
            "Inspect package, provenance and active tracking",
        ))
        .subcommand(target("versions", "List published releases and branches"))
        .subcommand(modifying(selector(target(
            "install",
            "Install a package using its default or an explicit selector",
        ))))
        .subcommand(modifying(selector(target(
            "track",
            "Change the active tracking policy",
        ))))
        .subcommand(modifying(
            target("uninstall", "Uninstall while preserving data by default")
                .arg(flag("purge"))
                .arg(flag("confirm-purge").requires("purge")),
        ))
        .subcommand(
            cmd("updates", "List available updates")
                .arg(flag("refresh"))
                .arg(flag("yes"))
                .arg(flag("offline").conflicts_with("refresh")),
        )
        .subcommand(modifying(
            cmd("update", "Update one package or all installed packages")
                .arg(Arg::new("id").required_unless_present("all"))
                .arg(flag("all").conflicts_with("id"))
                .arg(flag("allow-rewind"))
                .arg(flag("offline")),
        ))
        .subcommand(
            target(
                "run",
                "Run an installed utility, passing arguments after --",
            )
            .arg(opt("command"))
            .arg(child_args()),
        )
        .subcommand(modifying(
            target(
                "expose",
                "Create an owned launcher in your executable directory",
            )
            .arg(opt("as"))
            .arg(opt("command")),
        ))
        .subcommand(modifying(
            cmd("unexpose", "Remove an owned launcher").arg(arg("name")),
        ))
        .subcommand(
            group("shims", "Manage exported commands")
                .subcommand(cmd("list", "List exported commands")),
        )
        .subcommand(repo_cmd())
        .subcommand(cmd("doctor", "Diagnose core or package state").arg(Arg::new("id")))
        .subcommand(modifying(cmd("gc", "Inspect or collect unused snapshots")))
        .subcommand(
            cmd("completion", "Generate shell completions")
                .arg(arg("shell").value_parser(["fish", "bash", "zsh"])),
        )
        .subcommand(group("api", "Use the local machine interface").subcommand(
            cmd("serve", "Serve newline-delimited JSON-RPC").arg(flag("stdio").required(true)),
        ))
        .subcommand(dev_cmd());
    for (name, description) in [
        ("pin", "Hold the active revision"),
        ("unpin", "Remove the hold"),
        (
            "rollback",
            "Restore the preceding local activation and hold it",
        ),
    ] {
        c = c.subcommand(modifying(target(name, description)));
    }
    c
}

fn options(m: &ArgMatches) -> Value {
    let mut p = json!({});
    for key in m.ids().map(|id| id.as_str()) {
        if [
            "json", "quiet", "verbose", "no-color", "args", "yes", "dry-run", "stdio",
        ]
        .contains(&key)
        {
            continue;
        }
        let k = key.replace('-', "_");
        if let Ok(Some(v)) = m.try_get_one::<bool>(key) {
            if *v {
                p[&k] = json!(true)
            }
        } else if let Ok(Some(v)) = m.try_get_one::<String>(key) {
            p[&k] = json!(v)
        } else if let Ok(Some(v)) = m.try_get_one::<u64>(key) {
            p[&k] = json!(v)
        }
    }
    p
}
fn enabled(m: &ArgMatches, key: &str) -> bool {
    m.try_get_one::<bool>(key)
        .ok()
        .flatten()
        .copied()
        .unwrap_or(false)
}
fn args(m: &ArgMatches, key: &str) -> Vec<OsString> {
    m.get_many::<OsString>(key)
        .into_iter()
        .flatten()
        .cloned()
        .collect()
}
fn tty() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}
fn ask(prompt: &str) -> Result<bool> {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Ok(false);
    }
    eprint!("{} [y/N] ", super::safe(prompt));
    io::stderr().flush()?;
    let mut ans = String::new();
    io::stdin().read_line(&mut ans)?;
    Ok(matches!(ans.trim(), "y" | "Y" | "yes"))
}
fn change(ctx: &Context, method: &str, p: &Value, m: &ArgMatches) -> Result<Value> {
    let plan = ctx.plan(method, p)?;
    if enabled(m, "dry-run") {
        return Ok(plan);
    }
    let interactive = io::stdin().is_terminal() && io::stderr().is_terminal();
    if interactive || enabled(m, "verbose") {
        eprintln!("{}", super::text(&plan))
    }
    let mut approvals = Vec::new();
    for required in plan["required_approvals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if p[required].as_bool() == Some(true)
            || ask(&format!(
                "Approve {} for this plan?",
                required.replace('_', " ")
            ))?
        {
            approvals.push(required.to_owned());
        } else {
            let code = match required {
                "trust" => "TRUST_REQUIRED",
                "allow_rewind" => "BRANCH_REWIND",
                "allow_yanked" => "YANKED",
                "confirm_purge" => "PURGE_CONFIRMATION_REQUIRED",
                _ => "CONFIRMATION_REQUIRED",
            };
            bail!(
                "{code}: pass --{} to approve this change",
                required.replace('_', "-")
            )
        }
    }
    if !enabled(m, "yes") && !ask("Apply this plan?")? {
        bail!("CONFIRMATION_REQUIRED: use --yes to apply the reviewed plan")
    }
    ctx.apply(
        plan["plan_id"]
            .as_str()
            .context("INTERNAL_ERROR: missing plan ID")?,
        &approvals,
    )
}
fn columns(item: &Value, keys: &[&str]) -> String {
    keys.iter()
        .filter_map(|k| item.get(*k))
        .filter(|v| !v.is_null())
        .map(super::text)
        .collect::<Vec<_>>()
        .join("  ")
}
fn show(method: &str, v: &Value, machine: bool, quiet: bool) {
    if machine {
        println!("{}", json!({"schema":1,"ok":true,"result":v}))
    } else if !quiet {
        if v["plan_id"].is_string() {
            println!("{}", super::text(v));
            return;
        }
        let v = v.get("result").unwrap_or(v);
        if let Some(items) = v["items"].as_array() {
            if items.is_empty() {
                println!("No items.")
            } else {
                for it in items {
                    let keys: &[&str] = match method {
                        "packages.search" => &["id", "description", "status"],
                        "packages.list" => &["id", "version", "source_ref", "description"],
                        "repositories.list" => &["alias", "status", "auth", "url"],
                        "shims.list" => &["name", "command", "path"],
                        "updates.list" | "packages.update" => &["id", "status", "version", "error"],
                        _ => &[],
                    };
                    if keys.is_empty() {
                        println!("{}", super::text(it));
                    } else {
                        println!("{}", columns(it, keys));
                    }
                }
            }
            if let Some(fields) = v.as_object() {
                for (name, value) in fields {
                    if name != "items" && !value.is_null() {
                        println!("{}  {}", super::safe(name), super::text(value));
                    }
                }
            }
        } else if matches!(
            method,
            "packages.install" | "packages.track" | "packages.update"
        ) && v["id"].is_string()
        {
            println!("{}", columns(v, &["id", "version", "source_ref", "status"]));
            if let Some(commit) = v["commit"].as_str() {
                println!("Commit  {commit}");
            }
            if let Some(deps) = v["missing_dependencies"]
                .as_array()
                .filter(|a| !a.is_empty())
            {
                println!("Missing commands  {}", super::text(&json!(deps)));
            }
        } else {
            println!("{}", super::text(v))
        }
    }
}
pub(super) fn domain_code(e: &anyhow::Error) -> &str {
    let s = e.to_string();
    for code in [
        "INVALID_PARAMS",
        "CONFIRMATION_REQUIRED",
        "PURGE_CONFIRMATION_REQUIRED",
        "TRUST_REQUIRED",
        "BRANCH_REWIND",
        "YANKED",
    ] {
        if s.starts_with(code) {
            return code;
        }
    }
    kern_core::error_code(e)
}
fn exit_for(code: &str) -> i32 {
    match code {
        "INVALID_PARAMS" | "INVALID_REQUEST" => 2,
        "PACKAGE_NOT_FOUND"
        | "AMBIGUOUS_PACKAGE"
        | "INCOMPATIBLE"
        | "DEPENDENCY_MISSING"
        | "REPOSITORY_DISABLED" => 3,
        "AUTH_REQUIRED" | "AUTH_FAILED" | "NETWORK_ERROR" | "HOST_KEY_MISMATCH" => 4,
        "INTEGRITY_ERROR"
        | "TRUST_REQUIRED"
        | "IMMUTABLE_RELEASE_CHANGED"
        | "REGISTRY_ID_CONFLICT"
        | "CATALOG_INVALID" => 5,
        "PARTIAL_FAILURE" => 7,
        _ => 6,
    }
}
fn error(machine: bool, code: &str, message: &str) -> i32 {
    if machine {
        println!(
            "{}",
            json!({"schema":1,"ok":false,"error":{"code":code,"message":message,"details":{}}})
        )
    } else {
        eprintln!("{}", super::safe(message))
    }
    exit_for(code)
}

pub fn main_entry() -> i32 {
    let raw: Vec<_> = std::env::args_os().collect();
    let json_hint = raw
        .iter()
        .take_while(|v| v.as_os_str() != "--")
        .any(|v| v == "--json");
    let mut invocation = command();
    if raw
        .iter()
        .take_while(|v| v.as_os_str() != "--")
        .any(|v| v == "--no-color")
    {
        invocation = invocation.color(clap::ColorChoice::Never);
    }
    let parsed = match invocation.try_get_matches_from(raw) {
        Ok(m) => m,
        Err(e) => {
            if e.exit_code() == 0 {
                let _ = e.print();
                return 0;
            }
            if json_hint {
                return error(true, "INVALID_PARAMS", &e.to_string());
            }
            let _ = e.print();
            return 2;
        }
    };
    // Resolution and startup errors follow the selected protocol's stream contract.
    let manager_output = parsed.subcommand().is_some_and(|(name, args)| {
        !matches!(name, "run" | "api" | "tui" | "completion")
            && !(name == "dev" && args.subcommand_name() == Some("run"))
            && command().find_subcommand(name).is_some()
    });
    let machine = enabled(&parsed, "json") && manager_output;
    match dispatch(&parsed) {
        Ok(code) => code,
        Err(e) => error(machine, domain_code(&e), &e.to_string()),
    }
}
fn dispatch(root: &ArgMatches) -> Result<i32> {
    let (name, m) = root.subcommand().unwrap_or(("tui", root));
    if name == "tui" {
        if !tty() {
            command().print_help()?;
            println!();
            return Ok(0);
        }
        if enabled(root, "no-color") {
            crossterm::style::force_color_output(false);
        }
        super::tui::show()?;
        return Ok(0);
    }
    if name == "completion" {
        let shell = m
            .get_one::<String>("shell")
            .unwrap()
            .parse::<clap_complete::Shell>()
            .map_err(|_| anyhow!("INVALID_PARAMS: unknown shell"))?;
        clap_complete::generate(shell, &mut command(), "kern", &mut io::stdout());
        return Ok(0);
    }
    if name == "api" {
        super::rpc::serve()?;
        return Ok(0);
    }
    if name == "doctor" {
        let report = Context::diagnose(m.get_one::<String>("id").map(String::as_str))?;
        show(
            "system.doctor",
            &report,
            enabled(root, "json"),
            enabled(root, "quiet"),
        );
        return Ok(if report["healthy"] == true { 0 } else { 5 });
    }
    let ctx = Context::open()?;
    if name == "run" {
        return ctx.run(
            m.get_one::<String>("id").unwrap(),
            m.get_one::<String>("command").map(String::as_str),
            &args(m, "args"),
        );
    }
    if !command().get_subcommands().any(|c| c.get_name() == name) {
        return ctx.run(name, None, &args(m, ""));
    }
    let (method, leaf) = match name {
        "repo" | "shims" => {
            let (action, leaf) = m.subcommand().unwrap();
            (
                format!(
                    "{}.{action}",
                    if name == "repo" {
                        "repositories"
                    } else {
                        "shims"
                    }
                ),
                leaf,
            )
        }
        "dev" => {
            let (action, leaf) = m.subcommand().unwrap();
            match action {
                "run" => {
                    return kern_core::dev::run(
                        &ctx,
                        Path::new(leaf.get_one::<String>("path").unwrap()),
                        &args(leaf, "args"),
                    );
                }
                "repo" => {
                    let (a, l) = leaf.subcommand().unwrap();
                    (format!("dev.repo.{a}"), l)
                }
                _ => (format!("dev.{action}"), leaf),
            }
        }
        "updates" => ("updates.list".into(), m),
        "gc" => ("system.gc".into(), m),
        "expose" | "unexpose" => (format!("shims.{name}"), m),
        _ => (format!("packages.{name}"), m),
    };
    let mut p = options(leaf);
    if method == "packages.track"
        && !["version", "branch", "release", "distribution"]
            .iter()
            .any(|k| !p[*k].is_null())
    {
        bail!("INVALID_PARAMS: track requires a selector")
    }
    let mut refresh = None;
    if method == "updates.list" && p["refresh"] == true {
        refresh = Some(change(
            &ctx,
            "repositories.refresh",
            &json!({"all":true}),
            leaf,
        )?);
        p.as_object_mut().unwrap().remove("refresh");
    }
    let mut data = if is_mutation(&method) {
        change(&ctx, &method, &p, leaf)?
    } else {
        ctx.query(&method, &p)?
    };
    if let Some(refresh) = refresh {
        data["partial_failure"] = json!(refresh["result"]["failed"].as_u64().unwrap_or(0) > 0);
        data["refresh"] = refresh["result"].clone();
    }
    show(
        &method,
        &data,
        enabled(root, "json"),
        enabled(root, "quiet"),
    );
    let result = data.get("result").unwrap_or(&data);
    if result["failed"].as_u64().is_some_and(|n| n > 0)
        || result["partial_failure"] == true
        || result["failed"].as_array().is_some_and(|v| !v.is_empty())
    {
        return Ok(7);
    }
    Ok(0)
}
pub(super) fn is_mutation(method: &str) -> bool {
    matches!(
        method,
        "repositories.add"
            | "repositories.refresh"
            | "repositories.rename"
            | "repositories.remove"
            | "repositories.enable"
            | "repositories.disable"
            | "packages.install"
            | "packages.track"
            | "packages.update"
            | "packages.uninstall"
            | "packages.pin"
            | "packages.unpin"
            | "packages.rollback"
            | "shims.expose"
            | "shims.unexpose"
            | "config.set"
            | "system.gc"
            | "dev.install"
    )
}
