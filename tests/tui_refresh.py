import concurrent.futures
import fcntl
import os
import pty
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time


def check_page(key, empty):
    with tempfile.TemporaryDirectory() as home:
        env = {**os.environ, "HOME": home, "TERM": "xterm-256color"}
        for kind in ("CONFIG", "DATA", "STATE", "CACHE"):
            env[f"XDG_{kind}_HOME"] = os.path.join(home, kind)
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 34, 104, 0, 0))
        proc = subprocess.Popen([sys.argv[1], "tui", "--no-color"], env=env,
                                stdin=slave, stdout=slave, stderr=slave)

        def capture(seconds, until=None):
            output = bytearray()
            deadline = time.monotonic() + seconds
            while (remaining := deadline - time.monotonic()) > 0:
                if select.select([master], [], [], remaining)[0]:
                    output.extend(os.read(master, 65536))
                    if until is not None and until in output:
                        return output
            assert until is None, (key, until, output[-1000:])
            return output

        try:
            capture(8, b"Dashboard")
            os.write(master, key)
            capture(8, empty)
            # The first full polling interval must leave the empty view on screen.
            idle = capture(3.8)
            assert b"Read" not in idle, (key, idle)
            if key == b"3":
                for args in (["dev", "init", "counter"], ["dev", "install", "counter", "--yes"]):
                    subprocess.run([sys.argv[1], *args], env=env, cwd=home, check=True,
                                   stdout=subprocess.DEVNULL)
                capture(8, b"counter")
            os.write(master, b"q")
            assert proc.wait(5) == 0
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            os.close(slave)
            os.close(master)


# Ratatui emits only changed cells. The start of each empty message is contiguous
# even when the middle of the message shares letters with the loading text.
pages = [(b"2", b"No pa"), (b"3", b"No in"), (b"4", b"No av"),
         (b"5", b"No rep"), (b"6", b"No rec")]
with concurrent.futures.ThreadPoolExecutor(max_workers=len(pages)) as pool:
    for future in [pool.submit(check_page, key, empty) for key, empty in pages]:
        future.result()
