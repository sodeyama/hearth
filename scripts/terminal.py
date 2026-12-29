"""Exercise the built terminal client from an isolated pseudo-terminal."""

from contextlib import contextmanager
import fcntl
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import threading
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

DEBUG = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug"
BINARY = Path(os.environ.get("HEARTH_BIN_DIR", DEBUG)) / "hearth"
CSI = re.compile(rb"\x1b\[[0-9;?]*[a-zA-Z]")


def dashboard_frame(data, marker, rows):
    home = b"\x1b[1;1H"
    last = f"\x1b[{rows};1H\x1b[2K".encode()
    for body in data.split(home)[1:]:
        if marker not in body:
            continue
        if b"q quit" not in body.partition(last)[2]:
            return None
        frame = home + body
        cleared = re.findall(rb"\x1b\[(\d+);1H\x1b\[2K", frame)
        assert list(map(int, cleared)) == list(range(1, rows + 1))
        return frame
    return None


class Terminal:
    def __init__(self, *args, cols=80, rows=24, env=None, bare=False):
        self.master, self.slave = pty.openpty()
        self.previous = termios.tcgetattr(self.slave)
        self.resize(cols, rows)
        self.process = subprocess.Popen(
            [BINARY] if bare else [BINARY, "tui", *args],
            stdin=self.slave, stdout=self.slave, stderr=self.slave,
            start_new_session=True,
            env={**os.environ, "NO_COLOR": "1", **(env or {})},
        )

    def resize(self, cols, rows):
        self.rows = rows
        size = struct.pack("HHHH", rows, cols, 0, 0)
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, size)
        if hasattr(self, "process"):
            self.process.send_signal(signal.SIGWINCH)

    def send(self, keys):
        os.write(self.master, keys)

    def wait(self, text, timeout=5, *, full_frame=False):
        deadline = time.monotonic() + timeout
        data = b""
        marker = text.encode()
        while time.monotonic() < deadline:
            if select.select([self.master], [], [], 0.1)[0]:
                data += os.read(self.master, 65536)
                if marker in data:
                    assert not re.search(rb"\x1b\[[0-9;]+m", data)
                    match = dashboard_frame(data, marker, self.rows) if full_frame else data
                    if match is not None:
                        return CSI.sub(b"\n", match).decode("utf8", errors="replace")
            if self.process.poll() is not None and not select.select([self.master], [], [], 0)[0]:
                break
        raise AssertionError(f"Did not see {text!r}, exit={self.process.poll()}")

    def done(self, keys=b"q"):
        if keys:
            self.send(keys)
        self.wait("\x1b[?1049l", timeout=4)
        assert self.process.wait(timeout=4) == 0
        self.send(b"returned\n")
        assert select.select([self.slave], [], [], 1)[0]
        assert os.read(self.slave, 128) == b"returned\n"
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


def test_frame_boundaries():
    def draw(first, second):
        return (b"\x1b[1;1H\x1b[2K" + first + b"\x1b[2;1H\x1b[2K" + second
                + b"\x1b[3;1H\x1b[2Kq quit")

    previous = draw(b"Member", b"job-id")
    setup = draw(b"First run", b"Join")
    leaked = draw(b"First run", b"job-id")
    assert dashboard_frame(previous + setup[:-1], b"First run", 3) is None
    assert dashboard_frame(previous + setup, b"First run", 3) == setup
    assert dashboard_frame(previous + leaked + setup, b"First run", 3) == leaked


def test_entrypoint():
    with tempfile.TemporaryDirectory() as work:
        with Terminal(bare=True, env={"HEARTH_IDENTITY": str(Path(work) / "missing")}) as term:
            screen = term.wait("First run", full_frame=True)
            assert "LIVE" in screen and "DEMO" not in screen
            term.done()
    with Terminal("--demo", "idle") as term:
        screen = term.wait("sample data")
        assert "DEMO" in screen and "checking membership" not in screen
        term.done()


def test_initial_selection():
    for scene, reason, location in [
        ("first", "Check membership", "First run"),
        ("idle", "Explore the network", "01  Network"),
        ("active", "Experiments in progress", "J42    open"),
        ("several", "Experiments in progress", "J43"),
        ("draft", "Needs your review", "Draft D7"),
        ("publication", "Publication report due", "05  Results + ledger"),
        ("worker", "Sharing compute", "04  This Mac"),
        ("offline", "Last observation before connection loss", "02  Experiments"),
        ("stop", "Waiting for the worker to stop", "04  This Mac"),
    ]:
        screen = run(BINARY, "tui", "--demo", scene, "--once")
        assert "DEMO" in screen and "> " + reason in screen and location in screen, scene
    for option, target, reason, location, missing in [
        ("--job", "J42", "Requested experiment", "J42    open", "J43"),
        ("--review", "D7", "Requested draft", "Draft D7", "D8"),
    ]:
        command = [BINARY, "tui", "--demo", "stop", "--once", option]
        screen = run(*command, target)
        assert "STOPPING" in screen and "> " + reason in screen and location in screen
        other = subprocess.run([*command, missing], capture_output=True, text=True, timeout=10)
        assert other.returncode == 1 and "Target unavailable" in other.stdout
        assert "J42" not in other.stdout and "D7" not in other.stdout


def test_navigation():
    with Terminal("--demo", "several") as term:
        term.wait("\u6771\u4eac Cafe\u0301")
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
    with Terminal("--demo") as term:
        term.wait("Verified 6/10")
        term.send(b"vj\r")
        term.wait("with Codex CLI?  Y confirm")
        term.send(b"y")
        term.wait("J42 -> Codex CLI    Verified 6/10")
        term.send(b"n")
        term.wait("J42 -> Codex CLI    Verified 7/10")
        term.send(b"1x")
        term.wait("V job reader")
        term.done()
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


def read_event(process, kind, timeout=12):
    if not select.select([process.stdout], [], [], timeout)[0]:
        raise AssertionError(f"Timeout while waiting for {kind}")
    event = json.loads(process.stdout.readline())
    assert event["kind"] == kind
    return event


def proposed(manifest, work, env, name):
    public = work / f"{name}.json"
    private = Path(env.get("HEARTH_INBOX", work / "inbox"))
    run(BINARY, "handoff", "--template", manifest, "--out", public, "--inbox", private, env=env)
    contents = public.read_text()
    assert not any(s in contents for s in ("alice", "guild.", "dry-run", "hf://", "signature", "seal"))
    offer = json.loads(contents)["proposal"]
    reply = subprocess.check_output(
        [BINARY, "agent", "--json", "--summary", public],
        input=json.dumps({"op": "hearth_prepare", "template": offer["template"]}).encode(),
        timeout=5, env={"HEARTH_IDENTITY": "missing"},
    )
    draft = json.loads(reply)
    assert not draft["submitted"] and draft["state"] == "needs_owner"
    return draft["draft_id"]


def exported_decision(work, env, draft, expected):
    copy = work / f"{draft}-{expected}.json"
    run(BINARY, "handoff", "--review", draft, "--out", copy, env=env)
    contents = copy.read_text()
    assert not any(x in contents for x in ("github:", "guild.", "hf://", "signature", "seal"))
    reply = subprocess.check_output(
        [BINARY, "agent", "--json", "--summary", copy],
        input=json.dumps({"op": "hearth_get_draft", "draft_id": draft}).encode(),
        timeout=5, env={"HEARTH_IDENTITY": "missing"},
    )
    state = json.loads(reply)
    assert state["draft_id"] == draft and state["state"] == expected
    assert state["submitted"] is {"uncertain": None, "submitted": True, "rejected": False}[expected]
    if expected == "submitted":
        assert state["job_id"] == json.loads(contents)["job"]["job_id"]
    else:
        assert state["job_id"] is None and "job" not in json.loads(contents)
    return contents


def test_decisions(work, manifest, env):
    def jobs():
        return json.loads(run(BINARY, "status", "--json", env=env))["jobs"]

    assert not jobs()
    env = {**env, "HEARTH_INBOX": str(work / "inbox")}
    changed = proposed(manifest, work, env, "changed")
    with Terminal("--review", changed, env=env) as term:
        term.wait("awaiting review")
        record = work / "inbox" / f"{changed}.json"
        before = run(BINARY, "tui", "--once", "--review", changed, env=env)
        code = re.search(r"Job ID\s+([0-9a-f]{32})", before)[1][-6:]
        term.send(b"j" * 28 + b"\r")
        term.wait("Type " + code)
        private = json.loads(record.read_text())
        private["manifest"] += "\n"
        record.write_text(json.dumps(private))
        term.send(code.encode() + b"\r")
        term.wait("Draft unavailable", 12)
        term.done()
        assert not record.with_suffix(".decision").exists()
    assert not jobs()
    refused = proposed(manifest, work, env, "reject")
    with Terminal("--review", refused, env=env) as term:
        term.wait("awaiting review")
        term.send(b"r")
        term.wait("Reject this draft?")
        term.send(b"y")
        term.wait("Draft rejected", 12)
        term.done()
    assert not jobs()
    approved = proposed(manifest, work, env, "confirm")
    pending = work / "pending.json"
    request = subprocess.run([BINARY, "handoff", "--review", approved, "--out", pending],
                             env=env, capture_output=True, timeout=5)
    assert request.returncode and not pending.exists()
    start = run(BINARY, "tui", "--once", env=env)
    assert "Needs your review" in start and approved in start
    assert "Escrow" in start and "Unknown until accepted" in start
    assert "only. Any eligible writer" in start
    job = re.search(r"Job ID\s+([0-9a-f]{32})", start)[1]
    with Terminal("--review", approved, env=env) as term:
        term.wait("awaiting review")
        term.send(b"\r\r")
        term.wait("awaiting review")
        assert not jobs()
        term.send(b"j" * 28)
        term.wait("Manifest  ")
        term.send(b"\r")
        term.wait("Type " + job[-6:])
        term.send(b"\r\r")
        term.wait("Type " + job[-6:])
        assert not jobs()
        term.send(b"\x1b[200~" + job[-6:].encode() + b"\x1b[201~\r")
        term.wait("Type " + job[-6:])
        assert not jobs()
        term.send(job[-6:].encode() + b"\r\r")
        term.wait("Verified 0/4", 15)
        term.done()
    assert [j["id"] for j in jobs()] == [job]
    assert job not in exported_decision(work, env, approved, "submitted")
    assert job not in exported_decision(work, env, refused, "rejected")
    assert "Verified 0/4" in run(BINARY, "tui", "--once", env=env)
    assert job in run(BINARY, "tui", "--once", "--review", approved, env=env)
    return job



@contextmanager
def missing_reply(port):
    class Proxy(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def do_GET(self):
            self.forward(False)

        def do_POST(self):
            self.forward(True)

        def forward(self, write):
            upstream = HTTPConnection("127.0.0.1", port, timeout=5)
            body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
            try:
                upstream.request(self.command, self.path, body, dict(self.headers))
                response = upstream.getresponse()
                payload = response.read()
                if write:
                    self.server.writes += 1
                    self.close_connection = True
                    return
                if self.path == "/v1/jobs" and self.server.hidden.is_set():
                    payload = b"[]"
                self.send_response(response.status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)
            finally:
                upstream.close()

    with ThreadingHTTPServer(("127.0.0.1", 0), Proxy) as proxy:
        proxy.writes = 0
        proxy.hidden = threading.Event()
        proxy.hidden.set()
        worker = threading.Thread(target=proxy.serve_forever, daemon=True)
        worker.start()
        try:
            yield proxy
        finally:
            proxy.shutdown()
            worker.join(timeout=5)


def lost_reply(work, manifest, env, port):
    with missing_reply(port) as proxy:
        proxied = {
            **env,
            "HEARTH_BROKER": f"http://127.0.0.1:{proxy.server_port}",
            "HEARTH_INBOX": str(work / "uncertain"),
        }
        other = work / "other.toml"
        other.write_text(manifest.read_text().replace('name = "dry-run"', 'name = "uncertain"'))
        draft = proposed(other, work, proxied, "interrupted")
        start = run(BINARY, "tui", "--once", "--review", draft, env=proxied)
        job = re.search(r"Job ID\s+([0-9a-f]{32})", start)[1]
        with Terminal("--review", draft, env=proxied) as first, \
                Terminal("--review", draft, env=proxied) as second:
            for term in (first, second):
                term.wait("awaiting review")
                term.send(b"j" * 28 + b"\r")
                term.wait("Type " + job[-6:])
            for term in (first, second):
                term.send(job[-6:].encode() + b"\r")
            for term in (first, second):
                term.wait("Submission uncertain", 18)
                term.done()
        state = run(BINARY, "tui", "--once", env=proxied)
        assert "Submission uncertain" in state and "unsent" not in state
        with Terminal("--review", draft, env=proxied) as term:
            term.wait("Submission uncertain")
            term.send(b"\r" + job[-6:].encode() + b"\r")
            term.wait("Submission uncertain")
            term.done()
        assert job not in exported_decision(work, proxied, draft, "uncertain")
        proxy.hidden.clear()
        assert job not in exported_decision(work, proxied, draft, "submitted")
        assert "Verified 0/4" in run(BINARY, "tui", "--once", "--review", draft, env=proxied)
        assert proxy.writes == 1


@contextmanager
def broker_fixture(work):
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
        "HEARTH_INBOX": str(work / "inbox"),
        "HEARTH_BROKER": f"http://127.0.0.1:{port}",
    }
    manifest = work / "demo.toml"
    template = Path("examples/dry-run.hearth.toml").read_text()
    manifest.write_text(template.replace("github:sodeyama", "github:alice"))
    start = [daemon, "broker", "--config", config]
    with child(*start) as broker:
        for _ in range(50):
            try:
                run(BINARY, "balance", env=env)
                break
            except subprocess.CalledProcessError:
                time.sleep(0.1)
        assert broker.poll() is None
        yield env, manifest, broker, start, port


def late_observation(env):
    job_id = "1" * 32

    class Delayed(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            with self.server.lock:
                self.server.reads += 1
                n = self.server.reads
            if n == 3 and not self.server.resume.wait(25):
                return
            verified = (0, 0, 1, 2, 2, 3)[min(n, 6) - 1]
            payload = json.dumps({
                "job_id": job_id,
                "requester_id": "github:alice@guild.tokyo-oss-lab.example",
                "name": "observation",
                "submitted_at": "2026-01-01T00:00:00Z",
                "cancelled": False,
                "shards": {"total": 4, "open": 4 - verified, "verified": verified,
                           "failed": 0, "audited": 0},
                "escrow": {"status": "locked", "locked_ncu": 1.0,
                           "publish_target": "test"},
            }).encode()
            try:
                self.send_response(200)
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)
            except (BrokenPipeError, ConnectionResetError):
                pass
            finally:
                if n == 3:
                    self.server.returned.set()

    with ThreadingHTTPServer(("127.0.0.1", 0), Delayed) as http:
        http.reads = 0
        http.lock = threading.Lock()
        http.resume = threading.Event()
        http.returned = threading.Event()
        worker = threading.Thread(target=http.serve_forever, daemon=True)
        worker.start()
        try:
            scoped = {**env, "HEARTH_BROKER": f"http://127.0.0.1:{http.server_port}"}
            with child(BINARY, "watch", "--jsonl", "--interval", 1, job_id, env=scoped) as sub:
                first = read_event(sub, "snapshot")
                stale = read_event(sub, "stale", timeout=20)
                assert stale["seq"] == 2 and stale["stream"] == first["stream"]
                current = read_event(sub, "snapshot")
                assert current["job"]["shards"]["verified"] == 2
                assert current["stream"] != first["stream"] and current["seq"] == 1
                http.resume.set()
                assert http.returned.wait(6)
                newest = read_event(sub, "snapshot")
                assert newest["stream"] == current["stream"] and newest["seq"] == 2
                assert newest["job"]["shards"]["verified"] == 3
        finally:
            http.resume.set()
            http.shutdown()
            worker.join(timeout=5)


def test_observations(work):
    watch_cmd = [BINARY, "watch", "--jsonl", "--interval", "1"]
    with broker_fixture(work) as (env, manifest, broker, start, port):
        identity = Path(env["HEARTH_IDENTITY"])
        late_observation(env)
        job = test_decisions(work, manifest, env)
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
            term.send(b"1")
            term.wait("Open 4     Verified 0     Failed 0")
            term.send(b"\r")
            term.wait("Home Guild   guild.tokyo-oss-lab.example")
            term.send(b"4")
            term.wait("No compute worker managed")
            term.send(b"h")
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
                lost_reply(work, manifest, env, port)
                identity.rename(work / "old.key")
                assert watch.wait(timeout=6) == 3
                last = json.loads(watch.stdout.readlines()[-1])
                assert last["error"] == "unavailable" and "job_id" not in last
                setup = term.wait("First run", 8, full_frame=True)
                assert "No observation yet" in setup and job not in setup
                term.done()


if __name__ == "__main__":
    test_frame_boundaries()
    test_entrypoint()
    test_initial_selection()
    test_navigation()
    test_cleanup()
    test_interaction()
    print("Terminal navigation, resizing and cleanup passed.")
    with tempfile.TemporaryDirectory() as tmp:
        test_observations(Path(tmp))
    print("Broker scope and recovery passed.")
