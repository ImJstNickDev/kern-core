#[test]
fn catalog_plans_tracking_and_batch_recovery() {
    let output = std::process::Command::new("python3")
        .args([
            "-c",
            include_str!("lifecycle.py"),
            env!("CARGO_BIN_EXE_kern"),
        ])
        .output()
        .expect("python3 for local registry fixtures");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
