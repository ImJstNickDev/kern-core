use std::process::Command;

#[test]
fn noninteractive_entrypoint_prints_help_without_touching_terminal() {
    let binary = option_env!("CARGO_BIN_EXE_kern").unwrap_or("target/debug/kern");
    let output = Command::new(binary).output();
    assert!(
        output.is_ok(),
        "the public kern entrypoint must be executable"
    );
    let output = output.unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("Usage:"));
    assert!(!output.stdout.contains(&27));
}

#[test]
fn help_for_completion_is_available_without_opening_state() {
    let binary = option_env!("CARGO_BIN_EXE_kern").unwrap_or("target/debug/kern");
    let output = Command::new(binary)
        .args(["completion", "fish"])
        .env("HOME", "/dev/null")
        .output();
    assert!(output.is_ok(), "shell integration must ship with kern");
    let output = output.unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("complete"));
}

#[test]
fn invalid_selector_combination_uses_the_json_error_contract() {
    let binary = option_env!("CARGO_BIN_EXE_kern").unwrap_or("target/debug/kern");
    let output = Command::new(binary)
        .args([
            "--json",
            "track",
            "sample",
            "--version",
            "1.0.0",
            "--branch",
            "main",
        ])
        .output();
    assert!(output.is_ok(), "selector validation must be reachable");
    let output = output.unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("\"ok\":false"));
    assert!(stdout.contains("\"code\":\"INVALID_PARAMS\""));
}

#[test]
fn runtime_resolution_errors_leave_child_stdout_empty_even_with_json_requested() {
    let area = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_kern"));
    command.env("HOME", area.path());
    for kind in ["CONFIG", "DATA", "CACHE", "STATE"] {
        command.env(format!("XDG_{kind}_HOME"), area.path().join(kind));
    }
    let out = command
        .args(["--json", "run", "missing", "--"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        out.stdout.is_empty(),
        "manager diagnostics reached a utility pipeline"
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("PACKAGE_NOT_FOUND"));
}

#[test]
fn list_clients_accept_a_cursor_after_the_last_record() {
    let profile = tempfile::tempdir().unwrap();
    for args in [vec!["repo", "list"], vec!["shims", "list"], vec!["updates"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_kern"))
            .env("HOME", profile.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_STATE_HOME")
            .env_remove("XDG_CACHE_HOME")
            .arg("--json")
            .args(&args)
            .args(["--limit", "2", "--cursor", "3"])
            .output()
            .unwrap();
        let data: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(output.status.success(), "{args:?} {data}");
        assert_eq!(data["result"]["items"], serde_json::json!([]));
        assert_eq!(
            data["result"].get("next_cursor"),
            Some(&serde_json::Value::Null)
        );
    }
}
