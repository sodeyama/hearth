"""Check both owner views against an ephemeral private queue supplied by the Rust test."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile

from setup import invoke
from terminal import BINARY, Terminal, run

if not __debug__:
    raise RuntimeError("Managed checks require Python assertions")


def check_receipts(root, job, env, profile, call, step, expired):
    assert 0 <= step <= 5
    received = [0, 1, 1, 2, 3, 4][step]
    assert expired == 0 or 3 <= step <= 5 and expired == received - 1
    pending = received - expired
    queued = 4 - received
    next_action = "owner_review" if expired else ("await_audit" if received == 4 else "wait")
    page = call("status", job, *profile)["page"]
    extra = {"audit_expired": expired} if expired else {}
    assert page["counts"] == dict(total=4, open=queued, held=0, pending_audit=pending,
                                  exhausted=0, **extra)
    phases = ["pending_audit"] * pending + ["audit_expired"] * expired + ["waiting"] * queued
    if step == 2:
        phases[1] = "retry"
    assert [r["phase"] for r in page["rows"]] == phases
    for r in page["rows"][:received]:
        proof = r["last"]["returned"]
        if r["phase"] == "audit_expired":
            assert proof["audit_deadline_ms"] == proof["recorded_ms"]
        else:
            assert "audit_deadline_ms" not in proof
    if step >= 2:
        assert page["rows"][1]["last"]["attempt"] == (1 if step == 2 else 2)
    for flags in ([], ["--by-device"]):
        text = run(BINARY, "tui", "--managed", job, *profile, "--once", *flags, env=env)
        assert f"{received}/4 received   {pending} awaiting audit   0 verified" in text
        assert f"{queued} queued   0 held   0 exhausted   0 NCU posted" in text
        assert text.count("Awaiting independent audit") == pending
        assert text.count("Audit expired. Unverified") == expired
        assert text.count("Audit deadline ") == expired
        assert ("Returned. Waiting to retry" in text) == (step == 2)

    basic = root / "ordinary"
    call("handoff", job, *profile, "--out", basic)
    assert basic.stat().st_mode & 0o077 == 0
    ordinary = json.loads(basic.read_text())
    earlier = ordinary["job"]
    assert ordinary == dict(version=1, observed_at=ordinary["observed_at"],
                            expires_at=ordinary["expires_at"], job=earlier)
    assert 0 < ordinary["observed_at"] < ordinary["expires_at"]
    assert earlier == dict(job_id=earlier["job_id"], total=4, open=4 - expired, verified=0,
                           audited=0, failed=expired, doubtful=0, closed=False, cancelled=False,
                           artifact_ready=False, next="owner_review" if expired else "wait")
    assert earlier["job_id"] not in [job, *(target["id"] for target in page["targets"])]

    dest = root / "receipt-view"
    call("handoff", job, *profile, "--out", dest, "--detail")
    assert dest.stat().st_mode & 0o077 == 0
    raw = dest.read_text()
    saved = json.loads(raw)
    ref = saved["planning"]["reference"]
    counts = dict(total=4, queued=queued, held=0, pending_audit=pending, exhausted=0,
                  order_expired=False, **extra)
    assert saved == dict(version=3, observed_at=saved["observed_at"], expires_at=saved["expires_at"],
                         planning=dict(reference=ref, content=dict(kind="managed_progress", counts=counts)))
    assert not any(private in raw for private in [job, *(target["id"] for target in page["targets"])])
    assert 0 < saved["observed_at"] < saved["expires_at"]

    with tempfile.TemporaryDirectory() as reader:
        copy = Path(reader, "view")
        copy.touch(mode=0o600, exist_ok=False)

        def read(*args, stdin=None):
            return subprocess.check_output(
                [BINARY, *args, "--summary", "view"], text=True, input=stdin, timeout=8,
                cwd=reader, env={"HEARTH_HOME": reader},
            )

        def query(i, name, **args):
            meta = {"io.modelcontextprotocol/protocolVersion": "2026-07-28"}
            return json.dumps({"jsonrpc": "2.0", "id": i, "method": "tools/call",
                               "params": {"name": name, "arguments": args, "_meta": meta}}) + "\n"

        copy.write_bytes(basic.read_bytes())
        plain = json.loads(read("agent", "--brief", "--json"))
        assert plain == dict(version=1, ok=True, mode="snapshot", jobs=[earlier],
                             observed_at=ordinary["observed_at"], expires_at=ordinary["expires_at"],
                             cursor=plain["cursor"])
        plain_text = read("agent", "--brief")
        assert f"{4 - expired} open, {expired} failed, 0 doubtful. Artifact pending." in plain_text
        assert ("The owner needs to review this job." in plain_text) == bool(expired)
        plain_mcp = json.loads(read("mcp", "--brief", stdin=query(1, "hearth_brief")))["result"]
        assert plain_mcp["structuredContent"] == plain
        assert plain_mcp["content"][0]["text"] == plain_text.strip()
        plain_jobs = json.loads(read("mcp", stdin=query(2, "hearth_list_jobs")))["result"]
        assert plain_jobs["structuredContent"] == {k: v for k, v in plain.items() if k != "mode"}
        assert json.loads(plain_jobs["content"][0]["text"]) == plain_jobs["structuredContent"]
        copy.write_bytes(dest.read_bytes())
        answer = json.loads(read("agent", "--brief", "--json"))
        row = dict(**counts, job_id=ref, open=4 - expired, received=received, failed=expired,
                   verified=0, audited=0,
                   settled=False, published=False, artifact_ready=False, next=next_action)
        assert answer == dict(version=1, ok=True, read_only=True, live=False, mode="managed_progress",
                              observed_at=saved["observed_at"], expires_at=saved["expires_at"],
                              cursor=answer["cursor"], jobs=[row])
        brief = read("agent", "--brief")
        assert f"{received} of 4 shards received, {pending} awaiting independent audit" in brief
        assert (f"{expired} unverified after audit expiry." in brief) == bool(expired)
        assert "0 verified. No settlement, publication or artifact." in brief
        assert ("Wait for independent audit." in brief) == (next_action == "await_audit")
        assert ("Wait for progress." in brief) == (next_action == "wait")
        assert ("Ask the owner to review the job." in brief) == (next_action == "owner_review")

        other = ("0" if ref[0] != "0" else "1") + ref[1:]
        requests = query(1, "hearth_list_jobs") + query(2, "hearth_get_job", job_id=ref)
        requests += query(3, "hearth_changes", job_id=ref, cursor=answer["cursor"])
        requests += query(4, "hearth_get_job", job_id=other) + query(5, "hearth_prepare", template=ref)
        replies = read("mcp", stdin=requests).splitlines()
        listing, one, same, wrong, denied = map(json.loads, replies)
        assert listing["result"]["structuredContent"] == answer
        assert json.loads(listing["result"]["content"][0]["text"]) == answer
        assert one["result"]["structuredContent"]["job"] == row
        change = same["result"]["structuredContent"]
        assert change["changed"] is False and change["cursor"] == answer["cursor"] and "job" not in change
        assert wrong["result"]["isError"] and denied["error"]["code"] == -32602
        fresh = read("mcp", "--brief", stdin=query(6, "hearth_brief"))
        reduced = json.loads(fresh)["result"]
        assert reduced["structuredContent"] == answer and reduced["content"][0]["text"] == brief.strip()
    assert page == call("status", job, *profile)["page"]
    fields = ("queued", "held", "received", "pending_audit", "verified", "audited",
              "settled", "published", "next")
    if expired:
        fields += ("audit_expired", "failed", "open")
    print(f"Agent step={step}", json.dumps({k: answer["jobs"][0][k] for k in fields}))


def check_expired_order(root, job, env, profile, call):
    report = call("status", job, *profile)
    page = report["page"]
    assert report["as_of_ms"] >= page["order_expires_ms"]
    assert page["counts"] == dict(total=4, open=3, held=1, pending_audit=0, exhausted=0)
    assert [r["phase"] for r in page["rows"]] == ["retry", "awaiting_return", "waiting", "waiting"]
    assert page["rows"][0]["last"]["returned"]["ending"] == "interrupted"
    assert not page["rows"][1]["last"].get("returned")

    def view(text, devices):
        assert "Order expired. No new grants. Owner review required." in text
        assert "3 queued   1 held   0 exhausted   0 NCU posted" in text
        assert "Returned. Order expired" in text
        assert "Permit expired. Return pending" in text
        assert "Waiting to retry" not in text and "Waiting for assignment" not in text
        if devices:
            assert "Unassigned   #2, #3   Order expired" in text
        else:
            assert text.count("Unassigned. Order expired") == 2

    view(run(BINARY, "managed", "status", job, *profile, env=env), False)
    with Terminal("--managed", job, *profile, cols=100, rows=36, env=env) as term:
        view(term.wait("Last device", full_frame=True), False)
        term.send(b"d")
        view(term.wait("Last attempt by device", full_frame=True), True)
        term.send(b"d")
        view(term.wait("Last device", full_frame=True), False)
        term.done()

    for detail in (False, True):
        dest = root / ("detailed" if detail else "ordinary")
        call("handoff", job, *profile, "--out", dest, *(["--detail"] if detail else []))
        check_expired_snapshot(page, dest, detail)
    assert call("status", job, *profile)["page"] == page
    print("Expired order. CLI, both views, both exports and both MCP readers agree.")


def check_expired_snapshot(page, dest, detail):
    from datetime import datetime, timezone

    def stamp(seconds):
        return datetime.fromtimestamp(seconds, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

    assert dest.stat().st_mode & 0o077 == 0
    raw = dest.read_text()
    saved = json.loads(raw)
    times = dict(observed_at=saved["observed_at"], expires_at=saved["expires_at"])
    assert 0 < times["observed_at"] < times["expires_at"]
    ref = saved["planning"]["reference"] if detail else saved["job"]["job_id"]
    assert len(ref) == 32 and all(c in "0123456789abcdef" for c in ref)
    assert not any(v in raw for v in (page["job"], *(target["id"] for target in page["targets"])))
    shared = dict(job_id=ref, total=4, open=4, verified=0, audited=0, failed=0,
                  artifact_ready=False, next="owner_review")
    mode = "managed_progress" if detail else "snapshot"
    if detail:
        counts = dict(total=4, queued=3, held=1, pending_audit=0, exhausted=0, order_expired=True)
        content = dict(kind="managed_progress", counts=counts)
        assert saved == dict(version=3, **times, planning=dict(reference=ref, content=content))
        shared.update(counts, received=0, settled=False, published=False)
        headline = ("Private job snapshot. 0 of 4 shards received, 0 awaiting independent audit.\n"
                    "3 queued, 1 held, 0 exhausted. Current GPU use unknown.\n"
                    "0 verified. No settlement, publication or artifact. "
                    "Order expired. Ask the owner to review the job.")
    else:
        shared.update(doubtful=0, closed=False, cancelled=False)
        assert saved == dict(version=1, **times, job=shared)
        headline = ("Progress snapshot. Open.\n0 of 4 shards verified. 0 audited.\n"
                    "4 open, 0 failed, 0 doubtful. Artifact pending.\nThe owner needs to review this job.")
    text = f"{headline}\nObserved {stamp(times['observed_at'])}. Expires {stamp(times['expires_at'])}."

    with tempfile.TemporaryDirectory() as reader:
        copy = Path(reader, "snapshot")
        copy.touch(mode=0o600, exist_ok=False)
        copy.write_bytes(dest.read_bytes())

        def read(*args, stdin=None):
            return subprocess.check_output(
                [BINARY, *args, "--summary", "snapshot"], text=True, input=stdin, timeout=8,
                cwd=reader, env={"HEARTH_HOME": reader},
            )

        cli = json.loads(read("agent", "--brief", "--json"))
        expected = dict(version=1, ok=True, mode=mode, **times, cursor=cli["cursor"], jobs=[shared])
        if detail:
            expected.update(live=False, read_only=True)
        assert cli == expected and read("agent", "--brief").strip() == text
        for args, name in [([], "hearth_list_jobs"), (["--brief"], "hearth_brief")]:
            meta = {"io.modelcontextprotocol/protocolVersion": "2026-07-28"}
            params = {"_meta": meta, "name": name, "arguments": {}}
            query = dict(jsonrpc="2.0", id=1, method="tools/call", params=params)
            reply = json.loads(read("mcp", *args, stdin=json.dumps(query) + "\n"))["result"]
            data = dict(expected)
            if not args and not detail:
                del data["mode"]
            assert reply["structuredContent"] == data
            assert len(reply["content"]) == 1
            body = reply["content"][0]["text"]
            if args:
                assert body == text
            else:
                assert json.loads(body) == data


def exercise(root, url, pin, job, stop_id=None, *, receipt_step=None, expired_order=False):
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

    if expired_order:
        check_expired_order(root, job, env, profile, call)
        return

    if receipt_step is not None:
        check_receipts(root, job, env, profile, call, *receipt_step)
        return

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
        path = root / "one-stop.json"
        export = ["handoff-stop", stop_id, *profile, "--out", path]
        result = call(*export)
        original = path.read_text()
        assert result["scope"] == "stop_counts" and result["read_only"]
        assert all(field not in original for field in (stop_id, job, url, pin, "request_id", "revision"))
        assert path.stat().st_mode & 0o077 == 0
        assert len(original) < 4096
        call(*export, success=False)
        assert path.read_text() == original
        call("handoff-stop", "f" * 32, *profile, "--out", root / "missing", success=False)
        assert not (root / "missing").exists()
        def ask(op, **fields):
            proc = subprocess.run(
                [BINARY, "agent", "--summary", path, "--json"],
                input=json.dumps({"op": op, **fields}), capture_output=True,
                text=True, env={}, timeout=10,
            )
            body = json.loads(proc.stdout)
            assert (proc.returncode == 0) == body["ok"] and not proc.stderr
            return body
        caps = ask("hearth_capabilities")
        assert caps["tools"] == ["hearth_capabilities", "hearth_get_stop"]
        view = ask("hearth_get_stop")
        assert view["expires_at"] == result["expires_at"] == view["observed_at"] + 60
        assert view["read_only"] and not view["live"]
        assert view["stop_counts"] == response["stop_counts"]
        assert not ask("hearth_list_jobs")["ok"]
        assert not ask("hearth_get_stop", request_id=stop_id)["ok"]
        assert not ask("hearth_stop")["ok"]
        meta = {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientInfo": {"name": "test", "version": "1"},
                "io.modelcontextprotocol/clientCapabilities": {}}
        def message(n, method, **params):
            return json.dumps({"jsonrpc": "2.0", "id": str(n), "method": method,
                               "params": {"_meta": meta, **params}}) + "\n"
        payload = message(1, "tools/list") + message(2, "tools/call", name="hearth_get_stop")
        payload += message(3, "tools/call", name="hearth_get_job")
        proc = subprocess.run([BINARY, "mcp", "--summary", path], input=payload, text=True,
                              capture_output=True, env={}, timeout=10, check=True)
        assert not proc.stderr
        listing, get, denied = map(json.loads, proc.stdout.splitlines())
        assert [t["name"] for t in listing["result"]["tools"]] == caps["tools"]
        assert get["result"]["structuredContent"]["stop_counts"] == response["stop_counts"]
        assert denied["error"]["code"] == -32602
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
        assert "hearth managed handoff-stop" in {c["path"] for c in commands}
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
    if sys.argv[1] == "--receipt-step":
        exercise(Path(sys.argv[4]), *sys.argv[5:], receipt_step=(int(sys.argv[2]), int(sys.argv[3])))
    elif sys.argv[1] == "--expired-order":
        exercise(Path(sys.argv[2]), *sys.argv[3:], expired_order=True)
    else:
        exercise(Path(sys.argv[1]), *sys.argv[2:])
