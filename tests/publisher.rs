use std::process::Command;
#[test]
fn author_round_trip() {
    let t = tempfile::tempdir().unwrap();
    let b = env!("CARGO_BIN_EXE_kern");
    let invoke = |args: &[&str]| {
        Command::new(b)
            .args(args)
            .current_dir(t.path())
            .env("HOME", t.path())
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_CACHE_HOME")
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_STATE_HOME")
            .output()
            .unwrap()
    };
    for args in [
        vec!["dev", "init", "counter"],
        vec!["dev", "validate", "counter"],
        vec!["dev", "pack", "counter", "--output", "counter.tar.gz"],
        vec!["dev", "install", "counter", "--yes"],
    ] {
        let o = invoke(&args);
        assert!(
            o.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }
    let o = invoke(&["dev", "run", "counter"]);
    assert_eq!(o.stdout, b"counter\n");
    std::fs::remove_dir_all(t.path().join("counter")).unwrap();
    let o = invoke(&["run", "dev/counter"]);
    assert_eq!(o.stdout, b"counter\n");
    assert!(!invoke(&["dev", "init", "bad/name"]).status.success());
}

#[test]
fn init_can_populate_the_current_empty_directory() {
    let temp = tempfile::tempdir().unwrap();
    let package = temp.path().join("package");
    std::fs::create_dir(&package).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_kern"))
        .args(["dev", "init", "sample", "--path", "."])
        .current_dir(&package)
        .env("HOME", temp.path())
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_STATE_HOME")
        .env_remove("XDG_CACHE_HOME")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(package.join("bin/sample").is_file());
}

#[test]
fn registry_publisher_workflows() {
    let status = Command::new("python3")
        .args([
            "-c",
            include_str!("publisher_workflow.py"),
            env!("CARGO_BIN_EXE_kern"),
        ])
        .status()
        .unwrap();
    assert!(status.success());
}
