#[test]
fn diagnose_storage_and_relocated_dispatchers_without_repairing_the_profile() {
    let status = std::process::Command::new("python3")
        .args(["-c", include_str!("doctor.py"), env!("CARGO_BIN_EXE_kern")])
        .status()
        .unwrap();
    assert!(status.success());
}
