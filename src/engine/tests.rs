use super::*;
use std::os::unix::fs::PermissionsExt;
use tempfile::TempDir;

fn context(root: &TempDir) -> Result<Context> {
    let ctx = Context {
        db: rusqlite::Connection::open(root.path().join("kern.db"))?,
        data: root.path().join("data"),
        cache: root.path().join("cache"),
        config: root.path().join("config"),
        bin: root.path().join("bin"),
        state: root.path().join("state"),
    };
    init(&ctx.db)?;
    registry::init(&ctx.db)?;
    crate::transactions::init(&ctx.db)?;
    Ok(ctx)
}

fn fixture(root: &Path, text: &str) -> Result<PathBuf> {
    let src = root.join("fixture");
    fs::create_dir_all(src.join("bin"))?;
    fs::write(
        src.join("package.toml"),
        r#"schema = 1
[package]
name = "example"
version = "1.0.0"
description = "Test process"
[compatibility]
kern = ">=0.1.0"
runtime_api = 1
os = ["linux"]
architectures = ["any"]
[runtime]
default_command = "example"
[[commands]]
name = "example"
entrypoint = "bin/run"
interactive = false
"#,
    )?;
    let entry = src.join("bin/run");
    fs::write(&entry, format!("#!/bin/sh\nprintf '%s' '{text}'\n"))?;
    fs::set_permissions(entry, fs::Permissions::from_mode(0o700))?;
    Ok(src)
}

#[test]
fn dev_snapshots_survive_source_removal_and_rollback_holds() -> Result<()> {
    let root = TempDir::new()?;
    let ctx = context(&root)?;
    let src = fixture(root.path(), "first")?;
    install_dev(&ctx, &src)?;
    fixture(root.path(), "second")?;
    install_dev(&ctx, &src)?;
    fs::remove_dir_all(&src)?;
    let p = json!({"id":"dev/example"});
    assert_eq!(call(&ctx, "runtime.run", &p)?["stdout"], "second");
    call(&ctx, "packages.rollback", &p)?;
    assert_eq!(call(&ctx, "runtime.run", &p)?["stdout"], "first");
    assert_eq!(call(&ctx, "packages.info", &p)?["pinned"], true);
    Ok(())
}

#[test]
fn modified_shim_is_preserved_during_uninstall() -> Result<()> {
    let root = TempDir::new()?;
    let ctx = context(&root)?;
    let src = fixture(root.path(), "hello")?;
    install_dev(&ctx, &src)?;
    let p = json!({"id":"dev/example","as":"test-kern-user-command"});
    call(&ctx, "shims.expose", &p)?;
    let shim = ctx.bin.join("test-kern-user-command");
    fs::write(&shim, b"edited")?;
    call(&ctx, "packages.uninstall", &p)?;
    assert_eq!(fs::read(shim)?, b"edited");
    Ok(())
}

#[test]
fn busy_revision_survives_deactivation_and_gc() -> Result<()> {
    let root = TempDir::new()?;
    let ctx = context(&root)?;
    let src = fixture(root.path(), "hello")?;
    install_dev(&ctx, &src)?;
    let a = lookup(&ctx, "dev/example")?.active;
    let lease = maintenance::lease(&ctx, &a.key(), &a.revision, false)?.unwrap();
    let p = json!({"id":"dev/example"});
    assert!(
        call(
            &ctx,
            "packages.uninstall",
            &json!({"id":"dev/example","purge":true,"confirm_purge":true})
        )
        .unwrap_err()
        .to_string()
        .starts_with("BUSY:")
    );
    call(&ctx, "packages.uninstall", &p)?;
    let gc = call(&ctx, "system.gc", &json!({}))?;
    assert_eq!(gc["items"][0]["status"], "busy");
    assert!(a.payload(&ctx).is_dir());
    drop(lease);
    // A concurrent test can fork while our lease is open. Its child keeps
    // the shared open-file description until exec closes unrelated fds.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let report = call(&ctx, "system.gc", &json!({"dry_run":true}))?;
        let status = &report["items"][0]["status"];
        if status == "eligible" {
            break;
        }
        assert_eq!(status, "busy");
        assert!(std::time::Instant::now() < deadline, "lease remained busy");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(a.payload(&ctx).is_dir());
    call(&ctx, "system.gc", &json!({}))?;
    assert!(!a.dir(&ctx).exists());
    Ok(())
}

#[test]
fn interrupted_publication_is_recoverable_but_never_activated() -> Result<()> {
    let root = TempDir::new()?;
    let ctx = context(&root)?;
    let src = fixture(root.path(), "first")?;
    install_dev(&ctx, &src)?;
    let old = lookup(&ctx, "dev/example")?.active;
    let orphan = "ab".repeat(32);
    let dir = old.dir(&ctx).parent().unwrap().join(&orphan);
    fs::create_dir(&dir)?;
    let op = Uuid::new_v4().to_string();
    ctx.db.execute(
        "INSERT INTO e_journal VALUES(?,'staged',?,?)",
        params![op, old.key(), orphan],
    )?;
    recover(&ctx)?;
    recover(&ctx)?;
    assert_eq!(lookup(&ctx, "dev/example")?.active.revision, old.revision);
    assert!(dir.is_dir());
    call(&ctx, "system.gc", &json!({}))?;
    assert!(!dir.exists());
    assert!(old.payload(&ctx).is_dir());
    Ok(())
}

#[test]
fn purge_only_removes_package_owned_data_after_explicit_consent() -> Result<()> {
    let root = TempDir::new()?;
    let ctx = context(&root)?;
    let src = fixture(root.path(), "hello")?;
    install_dev(&ctx, &src)?;
    call(&ctx, "runtime.run", &json!({"id":"dev/example"}))?;
    let dir = ctx.data.join("utilities").join(DEV_UUID).join("example");
    let other = dir.parent().unwrap().join("other");
    fs::create_dir(&other)?;
    fs::write(other.join("mine"), "keep")?;
    fs::write(dir.join("mine"), "remove")?;
    let id = json!({"id":"dev/example","purge":true});
    assert!(call(&ctx, "packages.uninstall", &id).is_err());
    assert!(dir.join("mine").is_file());
    call(
        &ctx,
        "packages.uninstall",
        &json!({"id":"dev/example","purge":true,"confirm_purge":true}),
    )?;
    assert!(!dir.exists());
    assert!(other.join("mine").is_file());
    Ok(())
}

#[test]
fn rpc_delimits_binary_output_and_times_out_process_group() -> Result<()> {
    let root = TempDir::new()?;
    let ctx = context(&root)?;
    let src = fixture(root.path(), "unused")?;
    fs::write(
        src.join("bin/run"),
        b"#!/bin/sh\ncat\nprintf 'error' >&2\nexit 7\n",
    )?;
    install_dev(&ctx, &src)?;
    let r = call(
        &ctx,
        "runtime.run",
        &json!({"id":"dev/example","input_base64":"/wAB"}),
    )?;
    assert_eq!(r["stdout_encoding"], "base64");
    assert_eq!(r["stdout"], "/wAB");
    assert_eq!(r["stderr"], "error");
    assert_eq!(r["exit_code"], 7);
    fs::write(src.join("bin/run"), b"#!/bin/sh\nsleep 10\n")?;
    install_dev(&ctx, &src)?;
    let start = std::time::Instant::now();
    let r = call(
        &ctx,
        "runtime.run",
        &json!({"id":"dev/example","timeout_ms":50}),
    )?;
    assert_eq!(r["timed_out"], true);
    assert!(start.elapsed() < std::time::Duration::from_secs(3));
    Ok(())
}

#[test]
fn crash_worker() -> Result<()> {
    let Some(path) = std::env::var_os("KERN_TEST_CRASH_ROOT") else {
        return Ok(());
    };
    let dir = std::path::PathBuf::from(path);
    let ctx = Context {
        db: rusqlite::Connection::open(dir.join("kern.db"))?,
        data: dir.join("data"),
        config: dir.join("config"),
        cache: dir.join("cache"),
        state: dir.join("state"),
        bin: dir.join("bin"),
    };
    install_dev(&ctx, &dir.join("fixture"))?;
    Ok(())
}

#[test]
fn killing_each_publication_boundary_preserves_complete_old_or_new_payload() -> Result<()> {
    use std::os::unix::process::ExitStatusExt;
    for boundary in ["fetching", "staged", "renamed", "activating", "activated"] {
        let root = TempDir::new()?;
        let ctx = context(&root)?;
        let src = fixture(root.path(), "first")?;
        install_dev(&ctx, &src)?;
        fixture(root.path(), "second")?;
        let status = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", "engine::tests::crash_worker"])
            .env("KERN_TEST_CRASH_ROOT", root.path())
            .env("KERN_TEST_CRASH_AT", boundary)
            .stdout(std::process::Stdio::null())
            .status()?;
        assert_eq!(status.signal(), Some(libc::SIGKILL), "worker at {boundary}");
        recover(&ctx)?;
        recover(&ctx)?;
        let a = lookup(&ctx, "dev/example")?.active;
        maintenance::verify(&ctx, &a)?;
        let expected = if boundary == "activated" {
            "second"
        } else {
            "first"
        };
        assert_eq!(
            call(&ctx, "runtime.run", &json!({"id":"dev/example"}))?["stdout"],
            expected,
            "{boundary}"
        );
        assert_eq!(fs::read_dir(ctx.data.join("staging"))?.count(), 0);
    }
    Ok(())
}

pub(super) fn interrupt_at(boundary: &str) {
    if std::env::var("KERN_TEST_CRASH_AT").as_deref() == Ok(boundary)
        && std::env::var_os("KERN_TEST_CRASH_ROOT").is_some()
    {
        unsafe {
            libc::raise(libc::SIGKILL);
        }
    }
}

#[test]
fn explicitly_purging_an_uninstalled_package_clears_its_retained_data() -> Result<()> {
    let root = TempDir::new()?;
    let ctx = context(&root)?;
    let src = fixture(root.path(), "hello")?;
    install_dev(&ctx, &src)?;
    let id = json!({"id":"dev/example"});
    call(&ctx, "runtime.run", &id)?;
    let file = ctx
        .data
        .join("utilities")
        .join(DEV_UUID)
        .join("example")
        .join("settings");
    fs::write(&file, "retained")?;
    call(&ctx, "packages.uninstall", &id)?;
    assert!(file.is_file());
    let approved = json!({"id":"dev/example","purge":true,"confirm_purge":true});
    let reviewed = plan(&ctx, "packages.uninstall", &approved)?;
    call(&ctx, "packages.uninstall", &reviewed)?;
    assert!(!file.exists());
    Ok(())
}

#[test]
fn list_filters_precede_paging_and_every_list_exposes_the_final_cursor() -> Result<()> {
    let root = TempDir::new()?;
    let ctx = context(&root)?;
    let src = fixture(root.path(), "hello")?;
    let template = fs::read_to_string(src.join("package.toml"))?;
    for (name, category) in [
        ("aaa", "other"),
        ("bbb", "tools"),
        ("ccc", "tools"),
        ("ddd", "tools"),
    ] {
        let manifest = template.replace("example", name).replace(
            "[package]",
            &format!("[package]\ncategory='{category}'\ntags=['{category}']"),
        );
        fs::write(src.join("package.toml"), manifest)?;
        install_dev(&ctx, &src)?;
        call(&ctx, "shims.expose", &json!({"id":name,"as":name}))?;
    }
    for method in ["packages.list", "shims.list", "updates.list"] {
        let (key, want) = if method == "shims.list" {
            ("name", "ddd")
        } else {
            ("id", "dev/ddd")
        };
        let first = call(&ctx, method, &json!({"limit":3}))?;
        assert_eq!(first["items"].as_array().unwrap().len(), 3, "{method}");
        assert_eq!(first["next_cursor"], "3", "{method}");
        let last = call(&ctx, method, &json!({"cursor":"3","limit":3}))?;
        assert_eq!(last["items"].as_array().unwrap().len(), 1);
        assert_eq!(last["items"][0][key], want);
        assert_eq!(last.get("next_cursor"), Some(&Value::Null));
    }
    for filter in ["category", "tag"] {
        let last = call(
            &ctx,
            "packages.list",
            &json!({filter:"tools","repo":"dev","limit":2,"cursor":"2"}),
        )?;
        assert_eq!(last["items"].as_array().unwrap().len(), 1);
        assert_eq!(last["items"][0]["id"], "dev/ddd");
        assert_eq!(last["next_cursor"], Value::Null);
    }
    Ok(())
}

#[test]
fn purge_refusal_has_its_own_code_and_preserves_installation() -> Result<()> {
    let root = TempDir::new()?;
    let ctx = context(&root)?;
    install_dev(&ctx, &fixture(root.path(), "purge")?)?;
    let plan = ctx.plan("packages.uninstall", &json!({"id":"example","purge":true}))?;
    let id = plan["plan_id"].as_str().unwrap();
    let err = ctx
        .start_apply(id, &["trust".into(), "allow_rewind".into()])
        .unwrap_err();
    assert_eq!(crate::error_code(&err), "PURGE_CONFIRMATION_REQUIRED");
    assert_eq!(
        ctx.query("packages.info", &json!({"id":"example"}))?["installed"],
        true
    );
    Ok(())
}

#[test]
fn recovered_activation_receipt_is_a_valid_wire_result() -> Result<()> {
    let area = TempDir::new()?;
    let ctx = context(&area)?;
    for dir in [&ctx.data, &ctx.config, &ctx.cache, &ctx.state] {
        crate::private_dir(dir)?;
    }
    let op_id = Uuid::new_v4().to_string();
    let plan = ctx.plan(
        "dev.install",
        &json!({"path":fixture(area.path(),"hello")?}),
    )?;
    ctx.db.execute(
        "INSERT INTO operations(id,plan,status,owner) VALUES(?,?,'applying','0/never')",
        params![op_id, plan["plan_id"].as_str()],
    )?;
    ctx.db
        .execute_batch("CREATE TEMP TABLE current_operation(id TEXT)")?;
    ctx.db
        .execute("INSERT INTO current_operation(id) VALUES(?)", [&op_id])?;
    install_dev(&ctx, &area.path().join("fixture"))?;
    ctx.recover_operations()?;
    let operation = ctx.query("operations.status", &json!({"operation_id":op_id}))?;
    assert_eq!(operation["status"], "succeeded");
    assert!(operation["result"]["key"].is_string());
    let contract: Value =
        serde_json::from_str(include_str!("../../schemas/kapi-v1.response.schema.json"))?;
    let validator = jsonschema::validator_for(
        &json!({"$defs":contract["$defs"],"$ref":"#/$defs/transactions.status"}),
    )
    .unwrap();
    assert!(validator.is_valid(&operation), "{operation}");
    Ok(())
}
