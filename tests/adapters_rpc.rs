use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn batch_notifications_have_no_responses_and_invalid_frames_do_not_break_next_request() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let binary = option_env!("CARGO_BIN_EXE_kern").unwrap_or("target/debug/kern");
    let child = Command::new(binary)
        .args(["api", "serve", "--stdio"])
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_DATA_HOME", dir.join("data"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("XDG_CACHE_HOME", dir.join("cache"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    assert!(child.is_ok(), "stdio RPC server must be executable");
    let mut child = child.unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            br#"{
[{"jsonrpc":"2.0","method":"system.version"},{"jsonrpc":"2.0","method":"system.version","id":"v"}]
[{"jsonrpc":"2.0","method":"system.version"}]
{"jsonrpc":"2.0","id":5,"method":"packages.install","params":{"id":"x"}}
{"jsonrpc":"2.0","id":6,"method":"packages.search","params":{"limit":"abc"}}
{"jsonrpc":"2.0","id":7,"method":"updates.list","params":{"refresh":true}}
{"jsonrpc":"2.0","id":8,"method":"transactions.plan","params":{"action":"packages.update","params":{"all":true,"id":"p"}}}
{"jsonrpc":"2.0","id":9,"method":"transactions.plan","params":{"action":"config.set","params":{"key":"manager.retain_previous_revisions","value":3}}}
"#,
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{:?}", out.stderr);
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 7, "{text}");
    assert!(lines[0].contains("-32700"));
    assert!(lines[1].starts_with('[') && lines[1].contains("\"v\""));
    assert!(lines[2].contains("-32601"));
    assert!(lines[3].contains("-32602"));
    assert!(lines[4].contains("-32602"));
    assert!(lines[5].contains("-32602"));
    assert!(lines[6].contains("\"plan_id\""));
}
