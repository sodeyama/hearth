"""Exercise the built terminal client from an isolated pseudo-terminal."""

from contextlib import contextmanager
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import signal
import socket
import struct
import subprocess
import tempfile
import termios
import time

BINARY = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug" / "hearth"
CSI = re.compile(rb"\x1b\[[0-9;?]*[a-zA-Z]")


class Terminal:
    def __init__(self, *args, cols=80, rows=24, env=None):
        self.master, self.slave = pty.openpty()
        self.previous = termios.tcgetattr(self.slave)
        self.resize(cols, rows)
        self.process = subprocess.Popen(
            [BINARY, "tui", *args],
            stdin=self.slave, stdout=self.slave, stderr=self.slave,
            start_new_session=True,
            env={**os.environ, "NO_COLOR": "1", **(env or {})},
        )

    def resize(self, cols, rows):
        size = struct.pack("HHHH", rows, cols, 0, 0)
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, size)
        if hasattr(self, "process"):
            self.process.send_signal(signal.SIGWINCH)

    def send(self, keys):
        os.write(self.master, keys)

    def wait(self, text, timeout=5):
        deadline = time.monotonic() + timeout
        data = b""
        while time.monotonic() < deadline:
            if select.select([self.master], [], [], 0.1)[0]:
                data += os.read(self.master, 65536)
                if text.encode() in data:
                    assert not re.search(rb"\x1b\[[0-9;]+m", data)
                    return CSI.sub(b"\n", data).decode("utf8", errors="replace")
            if self.process.poll() is not None:
                break
        raise AssertionError(f"Did not see {text!r}, exit={self.process.poll()}")

    def done(self, keys=b"q"):
        if keys:
            self.send(keys)
        assert self.process.wait(timeout=4) == 0
        after = termios.tcgetattr(self.slave)
        assert after == self.previous, [
            (i, before, now) for i, (before, now) in enumerate(zip(self.previous, after))
            if before != now
        ]

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.process.poll() is None:
            self.process.kill()
            self.process.wait(timeout=4)
        os.close(self.master)
        os.close(self.slave)


def test_navigation():
    with Terminal("--demo", "several") as term:
        term.wait("J43")
        term.send(b"\x1b[B\r")
        term.wait("Verified 0/1")
        term.send(b"h")
        term.wait("Experiments in progress")
        term.send(b"5")
        term.wait("Balance 8.25")
        term.resize(59, 16)
        term.wait("Resize to 80x24")
        term.resize(120, 36)
        term.wait("Balance 8.25")
        term.send(b"?")
        term.wait("Close help")
        term.done()


def test_cleanup():
    for command in (b"\x03", signal.SIGTERM, signal.SIGHUP):
        with Terminal("--demo") as term:
            term.wait("Verified 6/10")
            if isinstance(command, bytes):
                term.done(command)
            else:
                term.process.send_signal(command)
                term.done(None)



def test_interaction():
    with Terminal("--demo", "idle") as term:
        term.wait("Named writer")
        term.send(b"m jj \r\r")
        term.wait("Y confirm")
        term.send(b"\x1b[200~y\x1b[201~\r")
        frame = term.wait("Y confirm")
        assert "Simulated submission" not in frame
        term.send(b"y")
        term.wait("Jo   #01")
        term.send(b"n")
        term.wait("Kai   #02")
        term.done()
    with Terminal("--demo", "several", cols=120, rows=36) as term:
        term.wait("Verified 6/10")
        term.send(b"j")
        term.wait("Verified 0/1")
        term.send(b"a")
        term.wait("Verified 0/1")
        term.send(b"h")
        term.wait("Draft D7")
        term.done()


def unused_port():
    with socket.socket() as stream:
        stream.bind(("127.0.0.1", 0))
        return stream.getsockname()[1]


def run(*args, env=None):
    return subprocess.check_output(
        list(map(str, args)), env=env, stderr=subprocess.DEVNULL, text=True, timeout=12
    ).strip()


@contextmanager
def child(*args, env=None):
    process = subprocess.Popen(
        list(map(str, args)), env=env, bufsize=0,
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL
    )
    try:
        yield process
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait(timeout=5)
        process.stdout.close()


def read_event(process, kind):
    if not select.select([process.stdout], [], [], 12)[0]:
        raise AssertionError(f"Timeout while waiting for {kind}")
    event = json.loads(process.stdout.readline())
    assert event["kind"] == kind
    return event


def test_observations(work):
    daemon = BINARY.with_name("hearthd")
    port = unused_port()
    config = work / "guild.toml"
    config.write_text(Path("examples/guild.toml").read_text().replace(":7717", f":{port}"))
    identity = work / "member.key"
    key = run(
        BINARY, "keygen", "--handle", "github:alice", "--guild",
        "guild.tokyo-oss-lab.example", "--out", identity,
    )
    run(daemon, "member", "add", "--config", config, "github:alice", key)
    env = {
        **os.environ,
        "HEARTH_IDENTITY": str(identity),
        "HEARTH_BROKER": f"http://127.0.0.1:{port}",
    }
    manifest = work / "demo.toml"
    template = Path("examples/dry-run.hearth.toml").read_text()
    manifest.write_text(template.replace("github:sodeyama", "github:alice"))
    start = [daemon, "broker", "--config", config]
    watch_cmd = [BINARY, "watch", "--jsonl", "--interval", "1"]
    with child(*start) as broker:
        for _ in range(50):
            try:
                run(BINARY, "balance", env=env)
                break
            except subprocess.CalledProcessError:
                time.sleep(0.1)
        assert broker.poll() is None
        job = run(BINARY, "submit", manifest, env=env).split()[0]
        summary = work / "summary.json"
        run(BINARY, "handoff", "--job", job, "--out", summary, env=env)
        contents = summary.read_text()
        assert not any(s in contents for s in (job, "alice", "guild.", "dry-run", "hf://", "ncu"))
        assert summary.stat().st_mode & 0o077 == 0
        reply = subprocess.check_output(
            [BINARY, "agent", "--json", "--summary", summary],
            input=b'{"op":"hearth_list_jobs"}', timeout=5, env={"HEARTH_IDENTITY": "missing"},
        )
        assert json.loads(reply)["jobs"][0]["total"] == 4
        with child(*watch_cmd, job, env=env) as watch, Terminal(env=env) as term:
            term.wait("Verified 0/4")
            first = read_event(watch, "snapshot")
            status = json.loads(run(BINARY, "status", job, "--json", env=env))
            assert status["job"] == first["job"]
            broker.terminate()
            broker.wait(timeout=5)
            read_event(watch, "stale")
            term.wait("OFFLINE / stale", 12)
            term.send(b"5")
            term.wait("Balance")
            with child(*start):
                fresh = read_event(watch, "snapshot")
                assert fresh["stream"] != first["stream"]
                assert fresh["seq"] == 1 and fresh["job"] == first["job"]
                term.wait("online", 18)
                term.send(b"h")
                term.wait("Verified 0/4")
                identity.rename(work / "old.key")
                setup = term.wait("First run", 8)
                assert job not in setup
                term.done()


if __name__ == "__main__":
    test_navigation()
    test_cleanup()
    test_interaction()
    print("Terminal navigation, resizing and cleanup passed.")
    with tempfile.TemporaryDirectory() as tmp:
        test_observations(Path(tmp))
    print("Broker scope and recovery passed.")
