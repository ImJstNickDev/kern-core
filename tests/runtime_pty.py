import errno
import os
import pathlib
import pty
import select
import shlex
import signal
import subprocess
import sys
import tempfile
import time

binary = pathlib.Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory(prefix="kern-pty-") as temp:
    root = pathlib.Path(temp)
    env = dict(os.environ, HOME=temp, XDG_DATA_HOME=str(root/"data"),
               XDG_CONFIG_HOME=str(root/"config"), XDG_CACHE_HOME=str(root/"cache"),
               XDG_STATE_HOME=str(root/"state"), KERN_BIN_DIR=str(root/"bin"),
               PS1="KERN-PROMPT> ", TERM="dumb", LC_ALL="C")
    src = root / "fixture"
    src.mkdir()
    (src/"package.toml").write_text("""schema=1
[package]
name="pty-example"
description="PTY fixture"
version="1.0.0"
[compatibility]
kern=">=0.1.0"
os=["linux"]
architectures=["any"]
runtime_api=1
[runtime]
default_command="test"
[[commands]]
name="test"
entrypoint="test"
interactive=true
""")
    script = src / "test"
    script.write_text("""#!/usr/bin/env python3
import os
import signal
import sys
assert sys.stdin.isatty()
assert os.tcgetpgrp(0)==os.getpgrp()
if sys.argv[1:]==['--count-signals']:
    def caught(sig, frame):
        os.write(1, f"EVENT-{sig}!".encode())
        if sig==signal.SIGTERM:
            sys.exit(0)
    for sig in [signal.SIGINT, signal.SIGQUIT, signal.SIGTERM]:
        signal.signal(sig, caught)
    print('SIGNALS-READY!',flush=True)
    while True:
        signal.pause()
signal.signal(signal.SIGINT, signal.SIG_DFL)
print('READY-FOR-INPUT', flush=True)
while True:
    line = os.read(0, 4096)
    if not line:
        sys.exit(0)
    os.write(1, b'RECEIVED-' + line)
""")
    script.chmod(0o700)
    subprocess.run([str(binary), "dev", "install", str(src), "--yes"], env=env,
                   cwd=root, capture_output=True, check=True)
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(root)
        if sys.argv[2] == "signals":
            os.execve(binary,[str(binary),"run","dev/pty-example","--","--count-signals"],env)
        os.execvpe("bash", ["bash", "--noprofile", "--norc", "-i"], env)
    buffer = b""

    def expect(marker):
        global buffer
        deadline = time.monotonic() + 8
        while marker not in buffer:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([fd], [], [], remaining)[0]:
                raise AssertionError(f"missing {marker!r} in PTY output {buffer!r}")
            try:
                block = os.read(fd, 65536)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
                block = b""
            if not block:
                raise AssertionError(f"shell closed before {marker!r}: {buffer!r}")
            buffer += block
        prefix, buffer = buffer.split(marker, 1)
        return prefix

    try:
        if sys.argv[2] == "signals":
            expect(b"SIGNALS-READY!")
            for sig, key in [(signal.SIGINT,b"\x03"),(signal.SIGQUIT,b"\x1c")]:
                marker=f"EVENT-{int(sig)}!".encode()
                # Freeze only Kern, keeping the child in the PTY's foreground
                # group. This prevents normal-signal coalescing from concealing
                # a duplicate when the supervisor starts running again.
                os.kill(pid,signal.SIGSTOP)
                assert os.WIFSTOPPED(os.waitpid(pid,os.WUNTRACED)[1])
                os.write(fd,key)
                assert b"EVENT-" not in expect(marker)
                os.kill(pid,signal.SIGCONT)
                # Distinguish the two sources with an independent signal as a
                # handshake. The child remains alive to report stray deliveries.
                other=signal.SIGQUIT if sig==signal.SIGINT else signal.SIGINT
                os.kill(pid,other)
                before=expect(f"EVENT-{int(other)}!".encode())
                assert b"EVENT-" not in before, (sig,before)
            os.kill(pid,signal.SIGTERM)
            before=expect(f"EVENT-{int(signal.SIGTERM)}!".encode())
            assert b"EVENT-" not in before, before
            _, status=os.waitpid(pid,0)
            assert os.waitstatus_to_exitcode(status)==0
            pid=None
            sys.exit(0)
        expect(b"KERN-PROMPT> ")
        # A separate FIFO lets Bash acknowledge the stop before resuming the job.
        # The child's next input must reach its foreground group on the PTY.
        gate = root / "resume"
        os.mkfifo(gate)
        with gate.open("r+b", buffering=0) as resume:
            command = (
                f"{shlex.quote(str(binary))} run dev/pty-example; "
                "jobs -s; printf 'SHELL-%s\\n' CONTROL; "
                "IFS= read -r -t 8 ack < resume && fg\n"
            )
            os.write(fd, command.encode())
            expect(b"READY-FOR-INPUT")
            job_pgid = os.tcgetpgrp(fd)
            os.write(fd, b"\x1a")
            expect(b"Stopped")
            expect(b"SHELL-CONTROL")
            assert os.tcgetpgrp(fd) == pid, "Bash did not regain the terminal"
            resume.write(b"go\n")
            deadline = time.monotonic() + 8
            while os.tcgetpgrp(fd) != job_pgid:
                if time.monotonic() >= deadline:
                    raise AssertionError("fg did not return the terminal to the job")
                time.sleep(0.005)
        os.write(fd, b"resumed\n")
        expect(b"RECEIVED-resumed")
        os.write(fd, b"\x03")
        expect(b"KERN-PROMPT> ")
        os.write(fd, b"printf 'JOB_STATUS=%s\\n' \"$?\"\n")
        expect(b"JOB_STATUS=130")
    finally:
        os.close(fd)
        if pid is not None:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            os.waitpid(pid, 0)
