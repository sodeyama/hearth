from contextlib import contextmanager
import json
import os
from pathlib import Path
import socket
import sqlite3
import subprocess
import tempfile
import time

from terminal import BINARY, child, unused_port


DAEMON = BINARY.with_name("hearthd")


def call(binary, *args, ok=True):
    result = subprocess.run(
        [binary, *args], capture_output=True, text=True, timeout=15,
        env={k: v for k, v in os.environ.items() if not k.startswith("HEARTH_")},
    )
    assert (result.returncode == 0) == ok, (args[:2], result.returncode, result.stderr)
    return result.stdout.strip()


def setup(root, domain):
    config = root / f"{domain}.toml"
    port = unused_port()
    config.write_text(
        f'domain="{domain}"\ndata_dir="{domain}"\napproved_runtimes=[]\n'
        f'listen="127.0.0.1:{port}"\n'
    )
    public = call(DAEMON, "peer", "key", "--config", config)
    return config, public, port


@contextmanager
def serving(config, port):
    with child(DAEMON, "broker", "--config", config) as broker:
        for _ in range(100):
            assert broker.poll() is None
            try:
                with socket.create_connection(("127.0.0.1", port), timeout=0.3):
                    break
            except OSError:
                time.sleep(0.05)
        else:
            raise AssertionError("the isolated broker did not start")
        yield


def membership(root):
    config, public, port = setup(root, "home.example")
    elsewhere, other, _ = setup(root, "elsewhere.example")
    db = root / "home.example" / "guild.db"

    def member(command, *args, **options):
        return call(DAEMON, "member", command, "--config", config, *args, **options)

    def counts():
        with sqlite3.connect(f"file:{db}?mode=ro", uri=True) as conn:
            return tuple(conn.execute(f"SELECT COUNT(*) FROM {name}").fetchone()[0]
                         for name in ("members", "member_decisions", "owner_devices", "leases"))

    info = json.loads(member("audience"))
    assert info["broker_key"] == public and not info["partners"]
    assert counts() == (0, 0, 0, 0)
    for handle, approved in [("alice", True), ("bill", False)]:
        key = root / f"{handle}.key"
        applicant = "github:" + handle
        member_key = call(BINARY, "keygen", "--handle", applicant, "--guild",
                          "home.example", "--out", key)
        pin = ["--identity", key, "--broker-key", public]
        plan = root / f"{handle}.plan"
        request = root / f"{handle}.application"
        decision = root / f"{handle}.decision"
        preview = json.loads(call(BINARY, "join", "plan", *pin, "--no-partners",
                                  "--out", plan, "--json"))
        assert preview["application"]["member_key"] == member_key
        assert preview["state"] == "unsigned"
        assert "secret_key" not in plan.read_text()
        ref = preview["reference"]
        sign = ["join", "sign", *pin, "--plan", plan, "--out", request, "--approve"]
        call(BINARY, *sign, "0" * 64, ok=False)
        assert not request.exists()
        call(BINARY, *sign, ref)
        call(BINARY, *sign, ref, ok=False)
        assert "secret_key" not in request.read_text()
        form = ["--application", request]
        review = json.loads(member("review", *form))
        assert review["in_window"] and review["audience_matches"] and review["reference"] == ref
        call(DAEMON, "member", "review", "--config", elsewhere, *form, ok=False)
        operation = [*form, "--confirm", ref]
        choice = ["--verified-handle", applicant] if approved else ["--decline"]
        member("decide", *operation, "--verified-handle", "github:wrong", "--out", decision, ok=False)
        before = counts()
        balance = ["balance", "--identity", key, "--json", "--broker", f"http://127.0.0.1:{port}"]
        with serving(config, port):
            assert json.loads(call(BINARY, *balance, ok=False))["error"] == "unavailable"
            member("decide", *operation, *choice, "--out", decision, ok=False)
        assert not decision.exists() and counts() == before
        member("decide", *operation, *choice, "--out", decision)
        retry = root / f"{handle}.copy"
        member("decide", *operation, *choice, "--out", retry)
        assert retry.read_bytes() == decision.read_bytes()
        verify = ["join", "verify", *form, "--decision", decision, "--json"]
        call(BINARY, *verify, "--identity", key, "--broker-key", other, ok=False)
        verified = json.loads(call(BINARY, *verify, *pin))
        assert verified["decision"] == ("approve" if approved else "decline")
        with serving(config, port):
            status = json.loads(call(BINARY, *balance, ok=approved))
            assert status["ok"] is approved
            if approved:
                assert status["balance"]["open_cases"] == 0
            else:
                assert status["error"] == "unavailable"
        assert counts() == (1, 1 if approved else 2, 0, 0)
    assert "github:alice" in member("list") and "github:bill" not in member("list")
    print("ok   signed membership, rejection, replay and controller exclusion")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        membership(Path(directory))
