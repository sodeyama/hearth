"""Check offline member planning, approval and independent verification with the built CLI."""

import json
from pathlib import Path
import subprocess
import tempfile

from introductions import BINARY, call


def exercise(root):
    def identity(handle):
        path = root / handle
        public = call(BINARY, "keygen", "--guild", "home.example", "--handle", "github:" + handle, "--out", path)
        return path, public

    owner, member = identity("alice")
    stranger, other = identity("charlie")
    _, partner = identity("bob")
    _, broker = identity("operator")
    manifest = root / "job.toml"
    proof = root / "approval.json"
    original = (Path(__file__).resolve().parents[1] / "crates" / "hearth-client" /
                "src" / "managed" / "tests" / "owner.toml").read_text()
    prefix = original.split("[scheduling.assignment]")[0]
    body = f"""[scheduling.assignment]
mode = "named"

[[scheduling.assignment.writers]]
guild = {{domain="home.example", key="{broker}"}}
member = "github:bob@home.example"
key = "{partner}"
"""
    manifest.write_text(prefix + body)

    def scope(action, *args, ok=True):
        response = subprocess.run(
            [BINARY, "scope", action, manifest, *args, "--json"],
            capture_output=True, text=True, timeout=10,
            env={"HEARTH_HOME": str(root / "absent"), "HEARTH_IDENTITY": "/missing",
                 "HEARTH_BROKER": "http://127.0.0.1:1"},
        )
        assert (response.returncode == 0) == ok and not response.stderr, (action, response.returncode)
        data = json.loads(response.stdout)
        assert data["ok"] == ok and data["version"] == 1
        if ok:
            assert data["applied"] is False
            assert not data["submitted"] and not data["reserved"] and not data["live_eligibility_checked"]
        return data

    pins = ["--requester", "github:alice@home.example", "--member-key", member, "--broker-key", broker]
    preview = scope("plan", *pins)
    assert preview["state"] == "unsigned" and not proof.exists()
    assert preview["draft"]["assignment"]["writers"][0]["key"] == partner
    assert preview["draft"]["quote"]["shards"] == 4
    sign = ["--broker-key", broker, "--confirm", preview["reference"], "--out", proof, "--identity"]
    scope("sign", *sign, stranger, ok=False)
    scope("verify", *pins, "--approval", manifest, ok=False)
    assert not proof.exists()
    approved = scope("sign", *sign, owner)
    assert approved["state"] == "signed" and approved["draft"] == preview["draft"]
    assert proof.stat().st_mode & 0o077 == 0
    raw = proof.read_bytes()
    scope("sign", *sign, owner, ok=False)
    assert proof.read_bytes() == raw
    verified = scope("verify", *pins, "--approval", proof)
    assert verified["state"] == "verified" and verified["reference"] == preview["reference"]
    scope("verify", *pins[:-1], other, "--approval", proof, ok=False)
    first = root / "stage.json"
    end = root / "close.json"
    def authorization(action, destination, signer, reference, *extra, ok=True):
        return scope(action, "--approval", proof, "--broker-key", broker, "--identity", signer,
                     "--confirm", reference, "--out", destination, *extra, ok=ok)
    review = approved["reference"]
    authorization("prepare-stage", first, stranger, review, ok=False)
    authorization("prepare-stage", first, owner, "0" * 64, ok=False)
    assert not first.exists()
    intended = authorization("prepare-stage", first, owner, review)
    assert intended["state"] == "stage_prepared" and not intended["applied"]
    assert intended["expires_ms"] - intended["issued_ms"] == 60000
    assert first.stat().st_mode & 0o077 == 0
    original = first.read_bytes()
    authorization("prepare-stage", first, owner, review, ok=False)
    assert first.read_bytes() == original
    confirm = intended["reference"]
    retrieval = root / "retrieval.json"
    authorization("prepare-fetch", retrieval, stranger, review, ok=False)
    authorization("prepare-fetch", retrieval, owner, confirm, ok=False)
    assert not retrieval.exists()
    fetch = authorization("prepare-fetch", retrieval, owner, review)
    assert fetch["state"] == "fetch_prepared" and fetch["job"] == intended["job"]
    assert fetch["expires_ms"] - fetch["issued_ms"] == 60000
    assert fetch["reference"] != intended["reference"]
    assert retrieval.stat().st_mode & 0o077 == 0
    stored = retrieval.read_bytes()
    assert json.loads(stored)["body"]["requester"]["key"] == member
    authorization("prepare-fetch", retrieval, owner, review, ok=False)
    assert stored == retrieval.read_bytes()
    authorization("prepare-close", end, owner, review, "--stage", first, ok=False)
    authorization("prepare-close", end, stranger, confirm, "--stage", first, ok=False)
    assert not end.exists()
    closed = authorization("prepare-close", end, owner, confirm, "--stage", first)
    assert closed["state"] == "close_prepared" and closed["job"] == intended["job"]
    assert not closed["applied"] and end.stat().st_mode & 0o077 == 0
    assert json.loads(end.read_bytes())["body"]["stage"] == confirm
    assert json.loads(original)["body"]["request"] != json.loads(end.read_bytes())["body"]["request"]
    manifest.write_text(prefix + body + "\n")
    second = scope("plan", *pins)
    assert second["draft"]["review"]["job"] != preview["draft"]["review"]["job"]
    assert second["reference"] != preview["reference"]
    scope("verify", *pins, "--approval", proof, ok=False)
    refused = root / "second.json"
    authorization("prepare-stage", refused, owner, review, ok=False)
    authorization("prepare-fetch", refused, owner, review, ok=False)
    scope("sign", *sign[:5], refused, "--identity", owner, ok=False)
    assert not refused.exists()
    manifest.write_text(prefix.replace("[scheduling]", "[scheduling]\npeers = false") + body)
    scope("plan", *pins, ok=False)
    assert not (root / "absent").exists()
    print("Offline public review, owner-only approval, independent verification and changed job ID passed.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        exercise(Path(directory))
