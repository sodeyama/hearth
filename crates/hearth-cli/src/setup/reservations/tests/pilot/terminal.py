import fcntl
import json
import os
import re
import select
import struct
import subprocess
import sys
import termios
import time
from pathlib import Path


def export(filename, detailed):
    full = [binary, "managed", "handoff", job, "--profile", "desk", "--out", filename]
    return subprocess.run(full + (["--detail"] if detailed else []), env=env, capture_output=True, timeout=6)


def compare(filename):
    assert export(filename, True).returncode == 0
    raw = Path(filename).read_text()
    for token in [job, "01" * 16, "02" * 16, "home.example", "github:", "desk", "model", "output", str(Path.cwd())]:
        assert token not in raw
    view = [binary, "agent", "--summary", filename, "--brief"]
    result = json.loads(subprocess.check_output([*view, "--json"], env=env, timeout=6))
    summary = result["jobs"][0]
    assert result["mode"] == "managed_progress" and result["live"] is False
    assert summary["total"] == 4 and summary["queued"] == 2 and summary["held"] == 2
    assert summary["received"] == summary["pending_audit"] == summary["verified"] == 0
    assert summary["published"] is summary["settled"] is summary["artifact_ready"] is False
    text = subprocess.check_output(view, env=env, timeout=6)
    assert b"2 queued, 2 held" in text and b"0 verified" in text
    assert b"No settlement" in text
    headers = {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
               "io.modelcontextprotocol/clientInfo": {"name": "check", "version": "1"},
               "io.modelcontextprotocol/clientCapabilities": {}}
    calls = [
        ("hearth_list_jobs", {}),
        ("hearth_get_job", {"job_id": summary["job_id"]}),
        ("hearth_get_job", {"job_id": job}),
        ("hearth_get_job", {"job_id": summary["job_id"], "device": "01" * 16}),
        ("hearth_prepare", {"template": summary["job_id"]}),
        ("hearth_get_setup", {}),
    ]
    requests = "".join(json.dumps({
        "jsonrpc": "2.0", "method": "tools/call", "id": i,
        "params": {"_meta": headers, "name": name, "arguments": arguments},
    }) + "\n" for i, (name, arguments) in enumerate(calls))
    replies = subprocess.check_output(
        [binary, "mcp", "--summary", filename], env=env, timeout=6,
        input=requests.encode(),
    ).splitlines()
    rows = [json.loads(line) for line in replies]
    assert len(rows) == len(calls)
    assert rows[0]["result"]["structuredContent"] == result
    assert rows[1]["result"]["structuredContent"]["job"] == summary
    for row in rows[2:]:
        assert "error" in row or row["result"]["isError"] is True
    return summary["job_id"]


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


def previous_while_offline():
    global master
    original = master
    master, secondary = os.openpty()
    fcntl.ioctl(secondary, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 96, 0, 0))
    other = subprocess.Popen(
        [*args, "--from", "64"], env=env, stdin=secondary, stdout=secondary, stderr=secondary,
        start_new_session=True,
    )
    os.close(secondary)
    try:
        observe(b"OFFLINE", b"Previous data cleared", b"d devices")
        os.write(master, b"[d")
        moved = observe(b"d shards")
        assert b"OFFLINE" in moved and b"Reading controller" not in moved
        os.write(master, b"q")
        assert other.wait(timeout=6) == 0
    finally:
        if other.poll() is None:
            other.kill()
            other.wait()
        os.close(master)
        master = original


binary, job = sys.argv[1:]
env = {"HEARTH_HOME": os.getcwd(), "TERM": "xterm-256color", "NO_COLOR": "1"}
args = [binary, "tui", "--managed", job, "--profile", "desk"]
for extra, label in [([], b"Last device"), (["--by-device"], b"Last attempt by device")]:
    page = subprocess.check_output([*args, "--once", *extra], env=env, timeout=8)
    assert label in page and b"0 verified" in page and b"2 held" in page

assert export("basic", False).returncode == 0
assert json.loads(Path("basic").read_text())["version"] == 1
first = compare("before")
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
    assert export("disconnected", True).returncode != 0 and not Path("disconnected").exists()
    previous_while_offline()
    Path("reconnect").touch()
    fresh = observe(b"Last attempt by device", b"2 held", b"d shards")
    assert job.encode() in fresh and times[0] not in fresh
    assert compare("after") != first
    os.write(master, b"d")
    observe(b"Last device", b"2 held", b"d devices")
    os.write(master, b"q")
    assert proc.wait(timeout=6) == 0
finally:
    if proc.poll() is None:
        proc.kill()
        proc.wait()
    os.close(master)
