use std::process::Command;

#[test]
fn background_refresh_preserves_empty_views_and_observes_external_changes() {
    let status = Command::new("python3")
        .args([
            "-c",
            include_str!("tui_refresh.py"),
            env!("CARGO_BIN_EXE_kern"),
        ])
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn interactive_store_navigates_by_keyboard_and_restores_terminal() {
    let bin = option_env!("CARGO_BIN_EXE_kern").unwrap_or("target/debug/kern");
    let py = r#"
import fcntl, os, pty, select, struct, subprocess, sys, tempfile, termios, time
with tempfile.TemporaryDirectory() as home:
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 34, 104, 0, 0))
    before=termios.tcgetattr(slave)
    env={**os.environ,'HOME':home,'TERM':'xterm-256color',**{'XDG_'+k+'_HOME':home+'/'+k for k in ['CONFIG','DATA','STATE','CACHE']}}
    env.pop("NO_COLOR", None)
    p=subprocess.Popen([sys.argv[1],'tui','--no-color'],stdin=slave,stdout=slave,stderr=slave,env=env)
    def until(token):
        buf=b''
        deadline=time.monotonic()+8
        while time.monotonic()<deadline:
            if select.select([master],[],[],0.2)[0]:
                buf+=os.read(master,65536)
                if token in buf:
                    assert b'38;2;' not in buf, "no-color must suppress explicit RGB styling"
                    return
            if p.poll() is not None: break
        raise AssertionError((token,buf[-900:]))
    try:
        until(b'Dashboard')
        os.write(master,b'2/')
        until(b'Search')
        os.write(master,b'example\r')
        time.sleep(0.1)
        os.write(master,b'q')
        assert p.wait(5)==0
        assert termios.tcgetattr(slave)==before
    finally:
        if p.poll() is None: p.kill(); p.wait()
        os.close(master); os.close(slave)
"#;
    let res = Command::new("python3")
        .args(["-c", py, bin])
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
}
