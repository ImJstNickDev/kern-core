//! A synthetic registry with two independent packages and actual Git refs.
#[test]
fn package_subtrees_tracking_and_rewinds_are_independent() {
    let status = std::process::Command::new("python3")
        .args([
            "-c",
            include_str!("branch_updates.py"),
            env!("CARGO_BIN_EXE_kern"),
        ])
        .status()
        .expect("python3 for Git fixture");
    assert!(status.success());
}
