#[test]
fn isolated_provider_recovery_and_redaction() {
    let output = std::process::Command::new("python3")
        .args([
            "-B",
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/provider_recovery.py"),
            env!("CARGO_BIN_EXE_kern"),
        ])
        .status()
        .expect("python3 for transfer fixtures");
    assert!(output.success());
}
