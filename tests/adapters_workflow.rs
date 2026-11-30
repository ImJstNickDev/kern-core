use std::process::Command;

#[test]
fn three_adapters_share_reviewed_packages_and_preserve_child_io() {
    let result = Command::new("python3")
        .arg("-B")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/adapters_workflow.py"
        ))
        .arg(env!("CARGO_BIN_EXE_kern"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
