import fcntl
import os
import select
import struct
import subprocess
import sys
import termios
import time


def observe(fd, expected):
    deadline = time.monotonic() + 6
    data = b""
    while expected not in data:
        remaining = deadline - time.monotonic()
        assert remaining > 0 and select.select([fd], [], [], remaining)[0], expected
        chunk = os.read(fd, 8192)
        assert chunk and len(data) < 1024 * 1024
        data += chunk


def run(width, reject):
    master, slave = os.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 17, width, 0, 0))
    proc = subprocess.Popen(
        [sys.argv[1], "tui", "--managed-review", sys.argv[2], "--inbox", "inbox", "--profile", "desk"],
        env={"HEARTH_HOME": os.getcwd(), "TERM": "xterm-256color"},
        stdin=slave, stdout=slave, stderr=slave, start_new_session=True,
    )
    os.close(slave)
    try:
        observe(master, b"R reject")
        os.write(master, b"\r")
        os.write(master, b"R")
        observe(master, b"Y reject")
        os.write(master, b"n")
        observe(master, b"R reject")
        assert len(os.listdir("inbox/managed-v1")) == 1
        if reject:
            os.write(master, b"R")
            observe(master, b"Y reject")
            os.write(master, b"Y")
            observe(master, b"Rejected")
            assert len(os.listdir("inbox/managed-v1")) == 1
        os.write(master, b"q")
        assert proc.wait(timeout=6) == 0
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()
        os.close(master)


run(40, False)
run(96, True)
