"""Small Linux PTY driver for observing actual Kern frames across processes."""

import fcntl
import os
import pty
import select
import signal
import struct
import subprocess
import termios
import time
from contextlib import contextmanager


class Terminal:
    def __init__(self, process, master, slave, width):
        self.process = process
        self.master = master
        self.slave = slave
        self.width = width
        self.seen = bytearray()

    def key(self, keys):
        os.write(self.master, keys)

    def wait(self, *tokens):
        deadline = time.monotonic() + 8
        redraw = time.monotonic() + 0.4
        chunk = bytearray()
        while time.monotonic() < deadline:
            if select.select([self.master], [], [], 0.05)[0]:
                data = os.read(self.master, 65536)
                chunk.extend(data)
                self.seen.extend(data)
                for token in tokens:
                    if token in chunk:
                        return token
            if self.process.poll() is not None:
                break
            if time.monotonic() >= redraw:
                # A differential Ratatui draw may omit unchanged cells. Force a full frame.
                self.width = 249 - self.width
                fcntl.ioctl(
                    self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", 38, self.width, 0, 0)
                )
                self.process.send_signal(signal.SIGWINCH)
                redraw = time.monotonic() + 0.4
        raise AssertionError((tokens, chunk[-2000:]))


@contextmanager
def tui(binary, env, cwd):
    master, slave = pty.openpty()
    process = None
    try:
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 38, 124, 0, 0))
        original = termios.tcgetattr(slave)
        process = subprocess.Popen(
            [binary, "tui"],
            env={**env, "TERM": "xterm-256color"},
            cwd=cwd,
            stdin=slave,
            stdout=slave,
            stderr=slave,
        )
        terminal = Terminal(process, master, slave, 124)
        terminal.wait(b"Dashboard")
        yield terminal
        terminal.key(b"q")
        deadline = time.monotonic() + 5
        while process.poll() is None and time.monotonic() < deadline:
            if select.select([master], [], [], 0.05)[0]:
                os.read(master, 65536)
        assert process.poll() == 0
        assert termios.tcgetattr(slave) == original
    finally:
        if process and process.poll() is None:
            process.kill()
            process.wait()
        os.close(slave)
        os.close(master)
