"""An isolated progress screen on a private Guild with an off-by-default intake."""
import json
from pathlib import Path
import sqlite3

from terminal import BINARY, Terminal, run


def exercise(root, call, configure, url, pin, owner, domain):
    source = Path(__file__).resolve().parents[1] / "examples/dry-run.hearth.toml"
    manifest = root / "test.hearth.toml"
    manifest.write_text(source.read_text().replace("sodeyama", "alice")
                        .replace("guild.tokyo-oss-lab.example", domain))
    desk = {"HEARTH_HOME": str(root / "desk")}
    job = run(BINARY, "submit", manifest, "--profile", "lab", env=desk).split()[0]
    configure("panel", "console", "console.broker=" + url, "console.broker_key=" + pin)
    doctor = call("panel", "doctor")["checks"][0]
    assert doctor["can_prepare_display"] and doctor["state"] == "display_configured"
    assert not doctor["missing"] and doctor["membership"] is None
    assert not call("desk", "doctor")["checks"][0]["can_prepare_display"]
    panel = {"HEARTH_HOME": str(root / "panel"), "HEARTH_BROKER": "http://127.0.0.1:1",
             "HEARTH_IDENTITY": "/invalid", "HEARTH_INBOX": "/invalid"}
    call("desk", "display", "request", "--owner", owner, "--out", root / "bad.json", status=3)

    def authorize(alias, fields):
        public = root / f"{alias}.json"
        request = call("panel", "display", "request", "--owner", owner, "--out", public)
        assert request["scope"] == "one-job" and "secret" not in public.read_text()
        code = request["id"]
        assert json.loads(public.read_text())["id"] == code
        saved = root / "panel" / "profiles-v1" / f"display-{code}.key"
        assert saved.stat().st_mode & 0o077 == 0 and saved.stat().st_nlink == 1
        call("panel", "display", "read", "--id", code, status=4)
        args = ["display", "grant", "--request", public, "--job", job, "--alias", alias,
                "--fields", fields, "--fingerprint"]
        call("desk", *args, "0" * 64, "--ttl-secs", "300", status=2)
        args.append(request["fingerprint"])
        grant, = call("desk", *args, "--ttl-secs", "300")["grants"]
        assert grant["job"] == job and grant["fields"] == fields and grant["alias"] == alias
        assert grant["id"] == code and grant["expires"] - grant["issued"] == 300
        assert call("desk", *args, "--ttl-secs", "300")["grants"] == [grant]
        call("desk", *args, "--ttl-secs", "3600", status=3)
        return code

    count = authorize("progress-only", "counts")
    phase = authorize("status-only", "phase")
    grants = call("desk", "display", "list")["grants"]
    assert {grant["id"] for grant in grants} == {count, phase}
    call("panel", "display", "list", status=3)
    call("panel", "display", "revoke", "--id", phase, status=3)
    call("panel", "devices", status=3)
    call("panel", "device", "stop", "--owner", owner, "--request-id", count, "--all", status=3)
    view = call("panel", "display", "read", "--id", count, env=panel)
    assert set(view) == {"id", "fingerprint", "version", "alias", "fields", "expires", "at", "at_ms", "counts"}
    assert view["counts"] == {"total": 4, "open": 4, "verified": 0, "audited": 0, "failed": 0}
    for private in (job, domain, owner, pin, phase, "status-only"):
        assert private not in json.dumps(view)
    args = ("--profile", "lab", "--display", count)
    frame = run(BINARY, "tui", *args, "--once", env=panel)
    assert "READ ONLY" in frame and "0 / 4 verified" in frame and "Experiment  open" not in frame
    assert all(value not in frame for value in (owner, job, domain, pin, count, "DEMO"))
    with Terminal(*args, env=panel) as terminal:
        shown = terminal.wait("progress-only", timeout=10, full_frame=True)
        assert "READ ONLY" in shown and "0 / 4 verified" in shown
        terminal.send(b"4!SYAYX")
        terminal.resize(62, 14)
        assert "READ ONLY" in terminal.wait("progress-only", full_frame=True)
        assert len(call("desk", "display", "list")["grants"]) == 2
        revoked, = call("desk", "display", "revoke", "--id", count)["grants"]
        assert revoked["id"] == count and revoked["revoked"]
        after = terminal.wait("No verified update", timeout=12, full_frame=True)
        assert "progress-only" not in after and "0 / 4 verified" not in after
        terminal.done()
    call("panel", "display", "read", "--id", count, status=3)
    view = call("panel", "display", "read", "--id", phase)
    assert view["phase"] == "open" and "counts" not in view
    assert view["alias"] == "status-only" and job not in json.dumps(view)

    def compare():
        owner_frame = run(BINARY, "tui", "--profile", "lab", "--job", job, "--once", env=desk)
        assert job in owner_frame and "Verified 0/4" in owner_frame
        assert "Audited 0" in owner_frame and "DEMO" not in owner_frame
        frame = run(BINARY, "tui", "--profile", "lab", "--display", phase, "--once", env=panel)
        assert "READ ONLY" in frame and "status-only" in frame and "Experiment  open" in frame
        assert all(item not in frame for item in (owner, job, domain, pin, count, "0 / 4"))
        call("panel", "display", "read", "--id", count, status=3)
        call("hub", "devices", status=3)
        call("desk", "device", "broker-key", status=3)
        with sqlite3.connect(f"file:{root}/guild/guild.db?mode=ro", uri=True) as db:
            assert db.execute("SELECT id FROM jobs").fetchall() == [(job,)]
            assert db.execute("SELECT COUNT(*) FROM leases").fetchone() == (0,)
            assert db.execute("SELECT COUNT(*) FROM members").fetchone() == (1,)

    def reconnect():
        compare()
        call("desk", "display", "revoke", "--id", phase)
        assert not call("desk", "display", "list")["grants"]
        call("panel", "display", "read", "--id", phase, status=3)
        print("Single-job display, independent grants, reconnection and revocation passed.")

    compare()
    return phase, reconnect
