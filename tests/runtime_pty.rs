//! Linux job-control test against the actual CLI, shell and pseudoterminal.
#[test]
fn child_shares_terminal_foreground_group_and_shell_can_suspend_and_resume_it() {
    let status = std::process::Command::new("python3")
        .args([
            "-c",
            include_str!("runtime_pty.py"),
            env!("CARGO_BIN_EXE_kern"),
        ])
        .status()
        .expect("python3 for PTY acceptance test");
    assert!(status.success());
}
