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
