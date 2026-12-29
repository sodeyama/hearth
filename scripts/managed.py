"""Check both owner views against an ephemeral private queue supplied by the Rust test."""

import json
from pathlib import Path
import subprocess
import sys

from setup import invoke
from terminal import BINARY, Terminal, run


def exercise(root, url, pin, job, stop_id=None):
    desk = root / "owner"
    identity, template = root / "member.toml", root / "draft.toml"
    private = root / "inventory.json"
    env = {"HEARTH_HOME": str(desk), "HEARTH_IDENTITY": "/missing",
           "HEARTH_BROKER": "http://127.0.0.1:1"}
    profile = ["--profile", "lab"]

    def setup(*args, **opts):
        return invoke(desk, [*args, *profile], **opts)

    plan = setup("setup", "plan", "--role", "console", "--set", f"console.identity={identity}",
                 "--set", f"console.broker={url}", "--set", f"console.broker_key={pin}")
    if plan["approval_required"]:
        setup("approve", "--plan", "-", stdin=plan)
    setup("setup", "apply", "--plan", "-", stdin=plan)

    def call(*args, success=True):
        proc = subprocess.run([BINARY, "managed", *args, "--json"], env=env,
                              capture_output=True, text=True, timeout=15)
        assert (proc.returncode == 0) == success and not proc.stderr, (args[0], proc.returncode)
        answer = json.loads(proc.stdout)
        assert answer["version"] == 1 and answer["ok"] == success
        return answer

    if stop_id is not None:
        response = call("stop-status", stop_id, *profile)
        assert response["read_only"] and response["revision"] == 1
        assert response["request_id"] == stop_id and response["as_of_ms"] > 0
        assert response["stop_counts"] == {
            "total": 2, "intake_closed": 2, "execution_confirmed": 1,
            "handback_confirmed": 1, "exit_unconfirmed": 1, "idle": 0,
            "interruption_pending": 0,
        }
        assert "devices" not in response and "grants" not in response
        call("stop-status", "bad", *profile, success=False)
        call("stop-status", "f" * 32, *profile, success=False)
        args = ["--managed-stop", stop_id, *profile]
        cli = run(BINARY, "managed", "stop-status", stop_id, *profile, env=env)
        once = run(BINARY, "tui", *args, "--once", env=env)
        def visible(text):
            return [s for s in text.splitlines() if not s.startswith("As of ")]
        assert visible(cli) == visible(once)
        assert "1 exit unconfirmed" in once
        with Terminal(*args, env=env, cols=110, rows=22) as term:
            frame = term.wait("1 exit unconfirmed", full_frame=True)
            assert "Stop progress" in frame and "read only" in frame
            assert "[################] 2/2" in frame
            assert frame.count("[########........] 1/2") == 2
            term.send(b"sS[]")
            term.done()
        assert response["stop_counts"] == call("stop-status", stop_id, *profile)["stop_counts"]
        commands = json.loads(run(BINARY, "-h", "--json", env=env))["data"]["commands"]
        assert "hearth managed stop-status" in {c["path"] for c in commands}
        print("Two intake acknowledgements, one attested exit and one handback in CLI, JSON and TUI.")
        return

    result = call("inventory", *profile, "--out", private)
    assert not result["managed_intake"] and private.stat().st_mode & 0o077 == 0
    contents = private.read_bytes()
    call("inventory", *profile, "--out", private, success=False)
    assert contents == private.read_bytes()
    first, second = [d["id"] for d in result["targets"]]
    assert "salt" not in result and "execution" not in result
    save = json.loads(contents)
    review = ["preview", template, "--inventory", private]
    single = call(*review, "--device", first)
    both = call(*review, "--device", second, "--device", first)
    assert single["preview"]["job"] != both["preview"]["job"]
    assert not both["signed"] and not both["submitted"] and both["posted_ncu"] == 0
    assert save["salt"] not in json.dumps(both)
    quote = both["preview"]["quote"]
    assert quote["shards"] == 4 and quote["estimated_ncu"] == 15
    call(*review, "--device", first, "--device", first, success=False)
    call(*review, "--device", "ff" * 16, success=False)
    call(*review, success=False)
    picker = ["--managed-draft", template, "--inventory", private]
    plain = run(BINARY, "tui", *picker, "--once", "--select", first, env=env)
    assert single["preview"]["job"] in plain and "15 NCU" in plain
    with Terminal(*picker, env=env, cols=112, rows=38) as term:
        term.wait("0 selected", full_frame=True)
        term.send(b" ")
        term.wait("1 selected")
        term.send(b"j ")
        term.wait("2 selected")
        term.send(b"\r")
        frame = term.wait("Unsigned preview", full_frame=True)
        assert both["preview"]["job"] in frame and "15 NCU" in frame
        term.send(b"\x1b")
        term.wait("Choose devices")
        term.send(b"1")
        term.wait("1 selected")
        term.send(b"x")
        term.wait("0 selected")
        term.done()

    page = call("status", job, *profile)["page"]
    assert [r["phase"] for r in page["rows"]] == [
        "pending_audit", "start_reported", "waiting", "waiting"]
    assert page["rows"][1]["last"]["device"]["id"] == second
    assert page["rows"][1]["last"]["attempt"] == 1
    call("status", job, *profile, "--from", "4", success=False)
    args = ["--managed", job, *profile]
    for _ in range(2):
        with Terminal(*args, env=env, cols=110, rows=30) as term:
            screen = term.wait("Start reported", full_frame=True)
            assert "1/4 received" in screen and first in screen and second in screen
            assert "running" not in screen.lower() and "0 verified" in screen
            term.done()
    plain = run(BINARY, "tui", *args, "--once", env=env)
    assert job in plain and "Start reported" in plain
    cli = run(BINARY, "managed", "status", job, *profile, env=env)

    def stable(text):
        return [line for line in text.splitlines() if not line.startswith("As of ")]

    assert stable(plain) == stable(cli)

    summary = root / "share.json"
    call("handoff", job, *profile, "--out", summary)
    data = summary.read_text()
    assert summary.stat().st_mode & 0o077 == 0
    assert not any(s in data for s in (job, first, second, "alice", "owner", "hf://", pin,
                                       "ncu", "device", "home.example", "http://"))
    for operation in ["list_jobs", "prepare", "approve", "stop"]:
        result = subprocess.run([BINARY, "agent", "--json", "--summary", summary],
                                input=json.dumps({"op": "hearth_" + operation}),
                                capture_output=True, timeout=8, text=True, env={})
        reply = json.loads(result.stdout)
        if operation == "list_jobs":
            assert result.returncode == 0 and reply["jobs"][0]["total"] == 4
            assert reply["jobs"][0]["open"] == 4 and reply["jobs"][0]["verified"] == 0
        else:
            assert result.returncode != 0 and not reply["ok"]
    assert page == call("status", job, *profile)["page"]
    commands = json.loads(run(BINARY, "-h", "--json", env=env))["data"]["commands"]
    paths = {c["path"] for c in commands}
    assert all("hearth managed " + op in paths for op in ("inventory", "preview", "status", "handoff"))
    print("Owner inventory, exact preview, private pages, reconnect and tool isolation passed.")


if __name__ == "__main__":
    exercise(Path(sys.argv[1]), *sys.argv[2:])
