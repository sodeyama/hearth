import json
from pathlib import Path
import tempfile

from introductions import BINARY, DAEMON, call, setup, serving, unused_port
from setup import invoke


def exercise(root):
    home = root / "control"
    path = root / "guild"
    port = unused_port()

    def owner(*args, **opts):
        return invoke(home, list(args) + ["--profile", "home"], **opts)

    def operator(*args, **opts):
        return invoke(home, ["operator", "--profile", "home", *args], **opts)

    runtime = next(r["reference"] for r in invoke(home, ["config", "schema"])["runtimes"]
                   if r["runner"] == "dry-run")
    plan = owner("setup", "plan", "--role", "controller",
                 "--set", "controller.domain=home.example",
                 "--set", "controller.approved_runtimes=" + json.dumps([runtime]),
                 "--set", f"controller.listen=127.0.0.1:{port}",
                 "--set", f"controller.data_dir={path}")
    if plan["approval_required"]:
        owner("approve", "--plan", "-", stdin=plan)
    owner("setup", "apply", "--plan", "-", stdin=plan)
    key = owner("device", "broker-key", "--create")["broker_key"]
    enabled = owner("config", "set", "controller.device_control=true")
    owner("approve", "--plan", "-", stdin=enabled)
    owner("config", "apply", "--plan", "-", stdin=enabled)
    audience = operator("audience")
    assert audience["broker_key"] == key and not audience["partners"]
    assert audience["profile_revision"] == 2

    application = root / "form"
    identity = root / "member.key"
    unsigned = root / "plan"
    decision = root / "reply"
    call(BINARY, "keygen", "--guild", "home.example", "--handle", "github:lin", "--out", identity)
    pin = ["--identity", identity, "--broker-key", key]
    preview = json.loads(call(BINARY, "join", "plan", *pin, "--no-partners", "--out", unsigned, "--json"))
    call(BINARY, "join", "sign", *pin, "--plan", unsigned, "--approve", preview["reference"], "--out", application)
    review = operator("member-review", "--application", application)
    assert review["reference"] == preview["reference"] and review["audience_matches"]
    accept = ["member-decide", "--application", application, "--verified-handle", "github:lin",
              "--confirm", review["reference"], "--out"]
    operator(*accept, unsigned, status=3)
    reply = operator(*accept, decision)
    assert reply["exported"]
    assert json.loads(call(BINARY, "join", "verify", *pin, "--application", application,
                           "--decision", decision, "--json"))["decision"] == "approve"

    config, peer, _ = setup(root, "peer.example")
    doc = root / "invitation"
    proposal = operator("propose", "--origin", "https://home.example/", "--peer", "peer.example",
                        "--peer-origin", "https://peer.example/", "--peer-key", peer, "--out", doc)
    assert proposal["phase"] == "pending"
    received = ["--document", doc, "--peer-key", peer]
    ref = operator("review", *received)["reference"]
    assert ref == proposal["reference"]
    approved = operator("approve", *received, "--confirm", ref, "--out", root / "approval")
    assert approved["local"]["approved"] and not approved["peer"]["approved"]
    access = ["capacity", "--id", proposal["terms"]["id"], "--peer", "peer.example",
              "--peer-key", peer, "--confirm", ref, "--out", root / "approval-capacity"]
    operator(*access, status=2)
    call(DAEMON, "invite", "approve", "--config", config, "--document", root / "approval",
         "--peer-key", key, "--confirm", ref, "--out", root / "agreed")
    operator("exchange", "--document", root / "agreed", "--peer-key", peer,
             "--confirm", ref, "--out", root / "active")
    data = operator(*access)
    assert not data["work_access"] and not data["exposure"]
    assert data["approval"]["issuer"]["key"] == key
    assert json.loads((root / "approval-capacity").read_bytes())["body"] == data["approval"]
    operator(*access, status=2)
    ended = operator("end", "--document", root / "active", "--peer-key", peer,
                     "--confirm", ref, "--out", root / "ended")
    operator(*access[:-1], root / "closed-approval", status=2)
    assert not (root / "closed-approval").exists()
    assert ended["phase"] == "closed"
    assert operator("show", "--id", proposal["terms"]["id"])["phase"] == "closed"
    invoke(root / "viewer", ["operator", "--profile", "home", "audience"], status=3)
    wrong = root / "other.toml"
    wrong.write_text(f'domain="home.example"\ndata_dir="guild"\napproved_runtimes=[]\nlisten="127.0.0.1:{port}"\n')
    with serving(wrong, port):
        operator("audience", status=3)
    assert operator("audience")["profile_revision"] == 2
    print("ok   managed controller, member consent, invitation recovery and offline ownership")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        exercise(Path(directory))
