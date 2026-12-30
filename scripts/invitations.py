from itertools import count
import hashlib
import json
import os
import pty
import subprocess
from pathlib import Path
import sqlite3
import tempfile

from introductions import BINARY, DAEMON, call, serving, setup
from terminal import Terminal


class Guild:
    def __init__(self, root, domain):
        self.domain = domain
        self.path = root / domain / "guild.db"
        self.config, self.key, self.port = setup(root, domain)
        self.origin = f"https://{domain}/"

    def run(self, action, *args, ok=True):
        raw = call(DAEMON, "invite", action, "--config", self.config, *args, "--json", ok=ok)
        if not ok:
            return None
        value = json.loads(raw)
        assert value["version"] == 1 and value["work_access"] is False
        assert value["source"] == ("document" if action == "review" else "stored")
        return value

    def no_work(self, other):
        with sqlite3.connect(f"file:{self.path}?mode=ro", uri=True) as conn:
            for name in ("members", "owner_devices", "leases", "jobs"):
                assert conn.execute(f"SELECT COUNT(*) FROM {name}").fetchone()[0] == 0
        assert other.domain not in call(DAEMON, "peer", "list", "--config", self.config)
        call(DAEMON, "peer", "jobs", "--config", self.config, other.domain, ok=False)

    def tui(self, other, document, phase, interact=False):
        args = ["--invitation", document, "--guild", self.domain, "--broker-key", self.key,
                "--peer-key", other.key]
        text = call(BINARY, "tui", *args, "--once")
        assert all(x in text for x in (self.domain, other.domain, self.key, other.key, phase.title()))
        assert "No job, GPU or credit access" in text
        original = document.read_bytes()
        output = call(BINARY, "tui", *args, "--once", "--json")
        reply = json.loads(output)
        assert reply["version"] == 1 and reply["ok"] is True
        pipe = [BINARY, "tui", *args[:4], "--pins-stdin", "--once", "--json"]
        keys = json.dumps({"broker_key": self.key, "peer_key": other.key})
        result = subprocess.run(pipe, input=keys, capture_output=True, text=True, timeout=10, check=True)
        verified = json.loads(result.stdout)
        assert verified["data"]["inspected"] >= reply["data"]["inspected"]
        verified["data"]["inspected"] = reply["data"]["inspected"]
        assert verified == reply
        duplicate = keys.replace("{", '{"broker_key":"' + self.key + '",', 1)
        for invalid in ["{}", " " * 1024 + keys, keys + keys, duplicate,
                        json.dumps([self.key, other.key]), json.dumps([other.key, self.key])]:
            result = subprocess.run(pipe, input=invalid, capture_output=True, text=True, timeout=10)
            assert result.returncode == 2 and json.loads(result.stdout)["error"] == "invalid_input"
            assert "data" not in json.loads(result.stdout)
            assert self.key not in result.stdout + result.stderr and other.key not in result.stdout + result.stderr
        call(BINARY, "tui", *args, "--once", "--pins-stdin", "--json", ok=False)
        data = reply["data"]
        assert data["phase"] == phase and data["source"] == "file"
        assert data["work_access"] is False and data["live"] is False
        assert len(data["reference"]) == 64 and data["inspected"] > 0
        saved = json.loads(original)
        assert data["expires"] == saved["invitation"]["body"]["expires"]
        assert saved["invitation"]["signature"] not in output
        assert str(document) not in output and document.read_bytes() == original
        for party, who in [(data["local"], self), (data["peer"], other)]:
            assert party["domain"] == who.domain and party["origin"] == who.origin
            assert who.key not in output
            assert party["fingerprint"] == hashlib.sha256(who.key.encode()).hexdigest()
            for field, records in [("approved", "approvals"), ("confirmed", "acknowledgements"),
                                   ("ended", "endings")]:
                assert party[field] is any(r["body"]["side"] == party["side"] for r in saved[records])
        bad = call(BINARY, "tui", *args[:-1], self.key, "--once", "--json", ok=False)
        assert json.loads(bad)["error"] == "invalid_input" and "data" not in json.loads(bad)
        call(BINARY, "tui", *args, "--json", ok=False)
        call(BINARY, "tui", *args[:-1], self.key, "--once", ok=False)
        call(BINARY, "tui", *args, "--demo", "--once", ok=False)
        if interact:
            master, slave = pty.openpty()
            try:
                for source in (slave, subprocess.DEVNULL):
                    failed = subprocess.run(pipe, stdin=source, capture_output=True, text=True, timeout=5)
                    assert failed.returncode == 2 and not failed.stderr
                    assert json.loads(failed.stdout)["error"] == "invalid_input"
                    assert "data" not in json.loads(failed.stdout)
            finally:
                os.close(master)
                os.close(slave)
            with Terminal(*args, cols=96, rows=32,
                          env={"HEARTH_IDENTITY": "missing", "HEARTH_BROKER": "file:///invalid"}) as term:
                frame = term.wait("Offline invitation", full_frame=True)
                assert self.key not in frame and "Approval" in frame and "Confirmation" in frame
                term.send(b"d")
                frame = term.wait(other.key, full_frame=True)
                assert self.key in frame and other.origin in frame
                term.resize(45, 10)
                term.send(b"j")
                term.wait("q quit")
                term.done()


def exercise(root, a, b, third, sequence):
    def output():
        return root / f"message-{next(sequence)}.json"

    invite = output()
    proposal = ["--origin", a.origin, "--peer", b.domain, "--peer-key", b.key,
                "--peer-origin", b.origin, "--out", invite]
    a.run("propose", *proposal[:-3], b.origin + "details", "--out", invite, ok=False)
    assert not invite.exists()
    start = a.run("propose", *proposal)
    assert start["phase"] == "pending"
    assert not start["local"]["approved"] and not start["peer"]["approved"]
    reference = start["reference"]
    identifier = start["terms"]["id"]

    def transfer(home, peer, action, received, expected, confirm=reference):
        path = output()
        data = home.run(action, "--document", received, "--peer-key", peer.key,
                        "--confirm", confirm, "--out", path, ok=expected is not None)
        if expected is None:
            assert not path.exists()
            return None
        assert data["phase"] == expected and data["reference"] == confirm
        assert path.is_file() and path.stat().st_mode & 0o077 == 0
        return path

    def capacity(home, peer, ok, confirm=reference):
        path = output()
        args = ["--id", identifier, "--peer", peer.domain, "--peer-key", peer.key,
                "--confirm", confirm, "--out", path]
        report = home.run("capacity", *args, ok=ok)
        if not ok:
            assert not path.exists()
            return
        assert path.is_file() and path.stat().st_mode & 0o077 == 0
        assert not report["exposure"] and report["peer"]["domain"] == peer.domain
        record = json.loads(path.read_bytes())
        assert report["approval"] == record["body"]
        body = record["body"]
        assert body["issuer"] == {"domain": home.domain, "key": home.key}
        assert body["protocol"] == "capacity/1" and body["invitation"] == reference
        assert body["expires"] - body["issued"] == 900
        home.run("capacity", *args, ok=False)
        assert json.loads(path.read_bytes()) == record

    def show(home, expected):
        path = output()
        data = home.run("show", "--id", identifier, "--out", path)
        assert data["phase"] == expected
        return path

    def review(home, peer, path, ok=True):
        return home.run("review", "--document", path, "--peer-key", peer.key, ok=ok)

    review(third, a, invite, False)
    review(b, third, invite, False)
    transfer(b, a, "exchange", invite, None)
    transfer(b, a, "approve", invite, None, "0" * 64)
    changed = json.loads(invite.read_text())
    changed["invitation"]["body"]["recipient"]["origin"] = third.origin
    forged = output()
    forged.write_text(json.dumps(changed))
    review(b, a, forged, False)
    broken = call(BINARY, "tui", "--invitation", forged, "--guild", b.domain,
                  "--broker-key", b.key, "--peer-key", a.key, "--once", "--json", ok=False)
    assert not json.loads(broken)["ok"] and "data" not in json.loads(broken)
    assert review(b, a, invite)["reference"] == reference
    b.run("show", "--id", identifier, ok=False)
    b.tui(a, invite, "pending", True)
    a.tui(b, invite, "pending")
    a.no_work(b)
    b.no_work(a)
    capacity(a, b, False)
    left = transfer(a, b, "approve", invite, "pending")
    assert show(a, "pending").read_bytes() == left.read_bytes()
    with serving(b.config, b.port):
        transfer(b, a, "approve", left, None)
    right = transfer(b, a, "approve", left, "agreed")
    assert transfer(b, a, "approve", left, "agreed").read_bytes() == right.read_bytes()
    b.tui(a, right, "agreed")
    active = transfer(a, b, "exchange", right, "active")
    assert show(b, "agreed").read_bytes() == right.read_bytes()
    a.no_work(b)
    b.no_work(a)
    capacity(b, a, False)
    both = transfer(b, a, "exchange", active, "active")
    assert show(b, "active").read_bytes() == both.read_bytes()
    b.tui(a, both, "active")
    a.tui(b, both, "active")
    capacity(a, b, False, "0" * 64)
    capacity(a, third, False)
    capacity(third, b, False)
    capacity(a, b, True)
    capacity(b, a, True)
    a.no_work(b)
    b.no_work(a)
    notice = transfer(b, a, "end", both, "closed")
    capacity(b, a, False)
    assert show(b, "closed").read_bytes() == notice.read_bytes()
    assert show(a, "active").read_bytes() == active.read_bytes()
    transfer(b, a, "exchange", active, None)
    closed = transfer(a, b, "exchange", notice, "closed")
    assert transfer(a, b, "exchange", notice, "closed").read_bytes() == closed.read_bytes()
    transfer(a, b, "exchange", right, None)
    a.tui(b, closed, "closed")
    capacity(a, b, False)
    a.no_work(b)
    b.no_work(a)
    for action in ["cancel", "decline", "notice-first"]:
        fresh = output()
        new = a.run("propose", *proposal[:-1], fresh)
        assert new["terms"]["id"] != identifier and new["reference"] != reference
        new_ref = new["reference"]
        if action == "cancel":
            delayed = transfer(b, a, "approve", fresh, "pending", new_ref)
            ended = transfer(a, b, "end", fresh, "closed", new_ref)
            transfer(a, b, "exchange", delayed, None, new_ref)
            transfer(b, a, "exchange", ended, "closed", new_ref)
        elif action=="decline":
            ended = transfer(b, a, "end", fresh, "closed", new_ref)
            transfer(a, b, "exchange", ended, "closed", new_ref)
        else:
            ended = transfer(a, b, "end", fresh, "closed", new_ref)
            transfer(b, a, "exchange", ended, "closed", new_ref)
            transfer(b, a, "approve", fresh, None, new_ref)
    print(f"ok   {a.domain} to {b.domain}: consent, lost replies, withdrawal, cancel and decline")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        left, right, other = [Guild(base, domain) for domain in
                              ("left.example", "right.example", "other.example")]
        ids = count()
        exercise(base, left, right, other, ids)
        exercise(base, right, left, other, ids)
