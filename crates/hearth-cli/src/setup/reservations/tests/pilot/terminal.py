import fcntl
import os
import re
import select
import struct
import subprocess
import sys
import termios
import time
from pathlib import Path


def observe(*expected):
    deadline = time.monotonic() + 12
    data = b""
    while not all(value in data for value in expected):
        remaining = deadline - time.monotonic()
        assert remaining > 0 and select.select([master], [], [], remaining)[0], (expected, data)
        chunk = os.read(master, 8192)
        assert chunk and len(data) < 1024 * 1024
        data += chunk
    return data


binary, job = sys.argv[1:]
env = {"HEARTH_HOME": os.getcwd(), "TERM": "xterm-256color", "NO_COLOR": "1"}
args = [binary, "tui", "--managed", job, "--profile", "desk"]
for extra, label in [([], b"Last device"), (["--by-device"], b"Last attempt by device")]:
    page = subprocess.check_output([*args, "--once", *extra], env=env, timeout=8)
    assert label in page and b"0 verified" in page and b"2 held" in page

master, slave = os.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 96, 0, 0))
proc = subprocess.Popen(
    args, env=env, stdin=slave, stdout=slave, stderr=slave, start_new_session=True,
)
os.close(slave)
try:
    shards = observe(b"Last device", b"2 held", b"d devices")
    os.write(master, b"d")
    devices = observe(b"Last attempt by device", b"Unassigned", b"d shards")
    for page in [shards, devices]:
        assert b"01" * 16 in page and b"02" * 16 in page
        assert b"Assigned. Start unknown" in page and b"0 verified" in page
    times = [re.search(rb"As of (\S+)", page)[1] for page in [shards, devices]]
    assert times[0] == times[1]
    Path("disconnect").touch()
    offline = observe(b"OFFLINE", b"Previous data cleared", b"d shards")
    assert b"0 held" not in offline and b"0 verified" not in offline
    assert job.encode() not in offline and b"01" * 16 not in offline
    Path("reconnect").touch()
    fresh = observe(b"Last attempt by device", b"2 held", b"d shards")
    assert job.encode() in fresh and times[0] not in fresh
    os.write(master, b"d")
    observe(b"Last device", b"2 held", b"d devices")
    os.write(master, b"q")
    assert proc.wait(timeout=6) == 0
finally:
    if proc.poll() is None:
        proc.kill()
        proc.wait()
    os.close(master)
