"""Read a signed advertisement as its intended viewer on an ephemeral home broker."""

import json
import os
from pathlib import Path
import subprocess
import sys

from setup import invoke
from terminal import BINARY, Terminal, run


def exercise(root, url, pin, key, runtime):
    profile = ["--profile", "lab"]
    homes = {}
    for who in ("alice", "bob"):
        home = root / who / ".hearth"
        home.parent.mkdir(mode=0o700)
        identity = root / f"{who}.toml"
        plan = invoke(home, ["setup", "plan", "--role", "console", *profile,
                             "--set", f"console.identity={identity}", "--set", f"console.broker={url}",
                             "--set", f"console.broker_key={pin}"])
        if plan["approval_required"]:
            invoke(home, ["approve", "--plan", "-", *profile], stdin=plan)
        invoke(home, ["setup", "apply", "--plan", "-", *profile], stdin=plan)
        homes[who] = {"HEARTH_HOME": str(home), "HEARTH_IDENTITY": "/missing",
                      "HEARTH_BROKER": "http://127.0.0.1:1"}

    def client(who, *args, ok=True):
        proc = subprocess.run([BINARY, "network", *profile, *args, "--json"], env=homes[who],
                              capture_output=True, text=True, timeout=15)
        result = json.loads(proc.stdout)
        assert (proc.returncode == 0) == ok and not proc.stderr, (args[0], proc.returncode)
        assert result["version"] == 1 and result["ok"] == ok
        return result

    def desktop(who, state):
        if check := os.environ.get("HEARTH_DESKTOP_CHECKS"):
            subprocess.run([check, BINARY, root / who, state], check=True, timeout=18)

    alice, bob = homes["alice"], homes["bob"]
    devices = json.loads(run(BINARY, "managed", "inventory", *profile, "--json", env=alice))["targets"]
    assert len(devices) == 2
    target = devices[0]
    doc = root / "advertise.json"
    prepare = ["plan", "--viewer", "github:bob@home.example", "--viewer-key", key,
               "--device", target["id"], "--generation", str(target["generation"]),
               "--runtime", runtime, "--memory-gib", "4", "--state", "accepting",
               "--label", "Studio", "--out", doc]
    result = client("alice", *prepare)
    assert not result["published"] and not result["compute_enabled"] and doc.stat().st_mode & 0o077 == 0
    assert client("bob", "list")["directory"]["rows"] == []
    desktop("bob", "empty")
    client("alice", "share", "--plan", doc, "--confirm", "0" * 64, ok=False)
    review = ["--plan", doc, "--confirm", result["reference"]]
    client("bob", "share", *review, ok=False)
    assert not client("bob", "list")["directory"]["rows"]
    issued = client("alice", "share", *review)
    ref = issued["slot"]
    assert issued["changed"] and not issued["compute_enabled"]
    assert not client("alice", "list")["directory"]["rows"]
    assert not client("alice", "show", ref)["directory"]["rows"]
    available = client("bob", "list")["directory"]["rows"]
    assert len(available) == 1 and available[0]["slot"] == ref
    assert available[0]["disclosure"]["free"]
    desktop("alice", "owner")
    desktop("bob", "free")
    private = json.loads(doc.read_text())["host"]
    hidden = [d["id"] for d in devices] + [private["pool"], private["instance"], private["enforcer"],
              private["device"]["execution"], private["device"]["pairing"]]
    assert not any(v in json.dumps(available) for v in hidden)
    sample = Path(__file__).resolve().parents[1] / "crates" / "hearth-client" / "src" / "managed" / "tests" / "owner.toml"
    template = root / "template.toml"
    prefix = sample.read_text().split("[scheduling.assignment]")[0].replace("github:alice", "github:bob")
    prefix = prefix.replace("10" * 20, "c4" * 20).replace("hearth/mlx-lm@sha256:" + "0c" * 32, runtime)
    assert not any(v in prefix for v in hidden)
    template.write_text(prefix + "[scheduling.assignment]\nmode = 'named'\n")
    output = root / "draft.toml"
    request = ["draft", "--template", template, "--slot", ref, "--out", output]
    client("alice", *request, ok=False)
    assert not output.exists()
    written = client("bob", *request)
    assert written["state"] == "unsigned" and not written["submitted"] and not written["reserved"]
    assert output.stat().st_mode & 0o077 == 0
    client("bob", *request, ok=False)
    assert not any(v in output.read_text() for v in [*hidden, ref, "Studio"])
    public = ["--requester", "github:bob@home.example", "--member-key", key, "--broker-key", pin]
    result = json.loads(run(BINARY, "scope", "plan", output, *public, "--json", env=bob))
    assert result["reference"] == written["reference"]
    assert result["draft"]["assignment"]["writers"] == [available[0]["owner"]]
    pick = ["--network", *profile, "--draft-template", template, "--draft-out"]
    chosen = root / "selected.toml"
    with Terminal(*pick, str(chosen), env=bob, cols=110, rows=22) as t:
        t.wait("Studio", full_frame=True)
        t.send(b" ")
        t.wait("1 selected", full_frame=True)
        assert not chosen.exists()
        t.send(b"W")
        t.wait("Unsigned draft saved", full_frame=True)
        assert chosen.read_bytes() == output.read_bytes()
        t.done()
    once = run(BINARY, "tui", "--network", *profile, "--once", env=bob)
    assert "Studio" in once and "4 GiB" in once and not any(v in once for v in hidden)
    with Terminal("--network", *profile, env=bob, cols=100, rows=23) as t:
        frame = t.wait("Studio", full_frame=True)
        assert "1/1 free" in frame and "github:alice@home.example" in frame
        t.send(b"\r")
        frame = t.wait("Slot details", full_frame=True)
        assert ref in frame and not any(v in frame for v in hidden)
        refresh = ["refresh", *review, "--sequence", "2", "--state", "busy"]
        assert client("alice", *refresh)["changed"]
        client("alice", *refresh, ok=False)
        desktop("bob", "busy")
        t.send(b"r")
        t.wait("0/1 busy", full_frame=True)
        missing = root / "revoked.toml"
        with Terminal(*pick, str(missing), env=bob, cols=110, rows=22) as chooser:
            chooser.wait("0/1 busy", full_frame=True)
            chooser.send(b" ")
            chooser.wait("1 selected", full_frame=True)
            assert client("alice", "withdraw", *review)["withdrawal"]
            chooser.send(b"W")
            chooser.wait("Selection changed", full_frame=True)
            assert not missing.exists()
            chooser.done()
        client("bob", *request[:-1], missing, ok=False)
        assert not missing.exists()
        client("alice", "share", *review, ok=False)
        t.send(b"r")
        frame = t.wait("no longer visible", full_frame=True)
        assert "Studio" not in frame and ref not in frame
        t.send(b"b")
        t.wait("No current advertisements", full_frame=True)
        t.done()
    assert not client("bob", "list")["directory"]["rows"]
    assert not client("bob", "show", ref)["directory"]["rows"]
    desktop("bob", "empty")
    commands = json.loads(run(BINARY, "-h", "--json", env=bob))["data"]["commands"]
    paths = {c["path"] for c in commands}
    assert all("hearth network " + s in paths for s in ("plan", "share", "list", "refresh", "show", "withdraw", "draft"))
    print("Private owner confirmation, viewer keys, direct lookup, busy slot and withdrawal passed.")


if __name__ == "__main__":
    exercise(Path(sys.argv[1]), *sys.argv[2:])
