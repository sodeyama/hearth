"""Two independent worker stores, one member and no GPU or external network."""
from contextlib import contextmanager
import json
import os
import sqlite3
import subprocess
from pathlib import Path
import tempfile
import time

from display import exercise as check_display
from setup import invoke
from sharing import exercise as check_slot
from recovery import exercise as check_crash
from terminal import BINARY, Terminal, child, run, unused_port


def exercise(root, remote=None):
    domain = "lab.example"
    owner = f"github:alice@{domain}"
    port = unused_port()
    url = f"http://127.0.0.1:{port}"
    identity = root / "desk-member.toml"
    controller = root / "guild"
    config = root / "lab.toml"
    assert not controller.exists()

    def call(host, *args, **options):
        return invoke(root / host, [*args, "--profile", "lab"], **options)

    def configure(host, role, *settings):
        cmd = ["setup", "plan", "--role", role]
        for setting in settings:
            cmd += ["--set", setting]
        plan = call(host, *cmd)
        if plan["approval_required"]:
            call(host, "approve", "--plan", "-", stdin=plan)
        result = call(host, "setup", "apply", "--plan", "-", stdin=plan)
        assert result["intake"] == "off"

    def devices():
        result = call("desk", "devices", env={
            "HEARTH_IDENTITY": "/missing", "HEARTH_BROKER": "http://127.0.0.1:1",
        })
        assert result["owner"] == owner and result["scope"] == "control-only"
        return {d["target"]["id"]: d for d in result["devices"]}

    def until(read, ready):
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            data = read()
            if ready(data):
                return data
            time.sleep(0.1)
        raise AssertionError("control status did not converge")

    @contextmanager
    def active(host, role):
        args = ["--profile", "lab", "--role", role]
        with child(BINARY, "service", "run", *args, env={"HEARTH_HOME": str(root / host)}) as proc:
            status = until(lambda: call(host, "service", "status", "--role", role),
                           lambda s: s["running"] is True)
            assert status["intake"] == "off"
            yield
            call(host, "service", "stop", "--role", role, "--instance", status["instance"])
            assert proc.wait(timeout=10) == 0

    public = run(BINARY, "keygen", "--handle", "github:alice", "--guild", domain,
                 "--out", identity, env={})
    runtime = next(item["reference"] for item in
                   json.loads(run(BINARY, "config", "schema", "--json", env={}))["data"]["runtimes"]
                   if item["runner"] == "dry-run")
    configure("hub", "controller", "controller.domain=" + domain,
              "controller.approved_runtimes=" + json.dumps([runtime]),
              f"controller.listen=127.0.0.1:{port}", f"controller.data_dir={controller}")
    call("hub", "config", "export", "--local", "--format", "guild-toml", "--out", config)
    run(BINARY.with_name("hearthd"), "member", "add", "--config", config, "github:alice", public, env={})
    assert controller.is_dir() and not (controller.stat().st_mode & 0o077)
    call("hub", "device", "broker-key", status=3)
    pin = call("hub", "device", "broker-key", "--create")["broker_key"]
    assert pin == call("hub", "device", "broker-key")["broker_key"]
    opt_in = call("hub", "config", "set", "controller.device_control=true")
    assert opt_in["approval_required"]
    call("hub", "config", "apply", "--plan", "-", stdin=opt_in, status=7)
    call("hub", "approve", "--plan", "-", stdin=opt_in)
    call("hub", "config", "apply", "--plan", "-", stdin=opt_in)
    configure("desk", "console", f"console.identity={identity}", "console.broker=" + url,
              "console.broker_key=" + pin)

    def enroll(host, *replace):
        proof = root / f"{host}-{len(replace)}.json"
        args = ["device", "enroll", "--owner", owner, "--broker-key", pin, "--out", proof, *replace]
        prepared = call(host, *args)
        assert prepared["state"] == "pending" and prepared["intake"] == "off"
        assert "secret" not in proof.read_text()
        call(host, *args, status=2)
        return proof, prepared

    def confirm(proof, prepared):
        cmd = ["device", "confirm", "--request", proof, "--fingerprint"]
        call("desk", *cmd, "0" * 64, status=2)
        result = call("desk", *cmd, prepared["fingerprint"])
        assert result["device"]["target"] == prepared["target"]
        return result["device"]

    def sync(host):
        data = call(host, "device", "sync")
        assert data["intake"] == "off" and data["owner"] == owner
        return data

    def history(req=None, desk="desk"):
        extra = [] if req is None else ["--request-id", req]
        data = call(desk, "device", "history", *extra)
        assert data["owner"] == owner and data["source"] == "saved"
        if req is None:
            return data
        item, = data["stops"]
        assert item["request_id"] == req
        return item

    def progress(req):
        return call("desk", "device", "progress", "--request-id", req)

    def stop(req, *scope, status=0):
        return call("desk", "device", "stop", "--owner", owner, "--request-id", req, *scope, status=status)

    if remote is not None:
        configure("a", "worker", "worker.broker=" + url)
        local = enroll("a")
        with remote(port, pin) as (other, remote_sync):
            a, b = [data["target"]["id"] for _, data in (local, other)]
            assert a != b
            one = ["--device", b, "--generation", "1"]
            selective, both = "1" * 32, "2" * 32
            with active("hub", "controller"):
                confirm(*local)
                confirm(*other)
                assert sync("a")["state"] == remote_sync()["state"] == "confirmed"
                assert set(devices()) == {a, b}
                assert stop(selective, *one)["pending"] == 1
                assert remote_sync()["observed_stop"] == 1
                assert progress(selective)["pending"] == 1
            failed = call("desk", "device", "progress", "--request-id", selective, status=4)
            assert failed["delivery"] == "delivery_unconfirmed"
            assert history()["next_pending"] == selective
            with active("hub", "controller"):
                assert remote_sync()["acknowledged"] == 1
                assert progress(selective)["pending"] == 0
                assert stop(selective, *one)["state"] == "intake_closed"
                assert devices()[a]["stop_revision"] == 0
                assert stop(both, "--all")["pending"] == 2
                for remaining, update in [(1, lambda: sync("a")), (0, remote_sync)]:
                    update()
                    update()
                    assert progress(both)["pending"] == remaining
                result = progress(both)
                assert result["state"] == "intake_closed"
                assert not result["process_termination_verified"]
        return

    for host in ("a", "b"):
        configure(host, "worker", "worker.broker=" + url)
        assert call(host, "device", "status")["state"] == "not_enrolled"
    change = call("a", "config", "set", "worker.poll_secs=12")
    prereg = call("a", "service", "plan", "--role", "worker", "--action", "install")
    call("a", "approve", "--plan", "-", stdin=prereg)
    def grant():
        helper = 42002 if os.geteuid() == 42001 else 42001
        permit = call("a", "access", "grant", "--role", "worker",
                      "--allow", "worker.poll_secs", "--range", "5..30",
                      "--ttl", "15m", "--principal", str(helper))
        return permit["grant"]["id"]

    def grant_status(grant_id):
        grants = call("a", "access", "list")["grants"]
        return next(g["status"] for g in grants if g["id"] == grant_id)

    expired = grant()
    with sqlite3.connect(root / "a" / "profiles-v1" / "settings.db") as db:
        db.execute("UPDATE grants SET expires=0 WHERE id=?", (expired,))
    before = grant()
    first, second = enroll("a"), enroll("b")
    assert grant_status(before) == "revoked"
    with sqlite3.connect(root / "a" / "profiles-v1" / "settings.db") as db:
        db.execute("UPDATE grants SET expires=? WHERE id=?", (int(time.time()) + 500, expired))
    assert grant_status(expired) == "revoked"
    call("a", "config", "apply", "--plan", "-", stdin=change, status=6)
    call("a", "service", "apply", "--plan", "-", stdin=prereg, status=6)
    pending = grant()
    staged = call("a", "config", "set", "worker.poll_secs=11")
    assert staged["device_generation"] == 1
    a, b = [row["target"]["id"] for _, row in [first, second]]
    assert a != b
    one = ["--device", a, "--generation", "1"]
    selective, all_hosts = "1" * 32, "2" * 32
    with active("hub", "controller"):
        assert not devices()
        display, reconnect = check_display(root, call, configure, url, pin, owner, domain)
        assert not devices()
        with active("a", "worker"):
            assert confirm(*first)["presence"] == "never_seen"
            assert call("a", "device", "status")["last_attempt"] == 0
        assert confirm(*second)["presence"] == "never_seen"
        for host in ("a", "b"):
            assert sync(host)["state"] == "confirmed"
            observed = call(host, "doctor")["checks"][0]
            assert observed["state"] == "control_only" and "worker.identity" not in observed["missing"]
            assert "execution_unsupported" in observed["blocked_by"]
            assert observed["managed_execution"]["supported"] is False
            assert observed["managed_execution"]["shutdown_bound_ms"] is None
            assert observed["intake"] == "off"
            call(host, "devices", status=3)
        assert grant_status(pending) == "revoked"
        call("a", "config", "apply", "--plan", "-", stdin=staged, status=6)
        steady = grant()
        assert all(d["available_slots"] == 0 for d in devices().values())
        label = ["device", "label", "--owner", owner]
        assert all(d["local_name"] is None for d in devices().values())
        call("desk", *label, *one, "--name", "two words", status=2)
        result = call("desk", *label, *one, "--name", "North-1")
        assert result["local_only"] and result["local_name"] == "North-1"
        call("desk", *label, "--device", b, "--generation", "1", "--name", "north-1", status=6)
        call("desk", *label, *one, "--clear")
        assert devices()[a]["local_name"] is None
        call("desk", *label, *one, "--name", "North-1")
        assert devices()[a]["local_name"] == "North-1"
        assert devices()[b]["local_name"] is None
        call("desk", "device", "stop", "--owner", "github:other@lab.example", "--all",
             "--request-id", selective, status=6)
        assert stop(selective, *one)["pending"] == 1
        assert history(selective)["state"] == "awaiting_confirmation"
        assert history()["next_pending"] == selective
        assert devices()[b]["stop_revision"] == 0
        assert sync("a")["observed_stop"] == 1
        assert progress(selective)["pending"] == 1
        assert sync("a")["acknowledged"] == 1
        assert stop(selective, *one)["state"] == "intake_closed"
        assert stop(selective, "--all", status=6)["delivery"] == "not_sent"
        assert stop(all_hosts, "--all")["pending"] == 2
        with active("a", "worker"):
            reply = until(lambda: progress(all_hosts), lambda r: r["pending"] == 1)
            assert not reply["process_termination_verified"]
            assert reply["stop_counts"] == history(all_hosts)["stop_counts"]
            assert reply["stop_counts"] == dict(
                total=2, intake_closed=1, execution_confirmed=0, interruption_pending=0,
                exit_unconfirmed=2, idle=0, handback_confirmed=0)
            pending = [d["target"]["id"] for d in reply["targets"] if not d["acknowledged"]]
            assert pending == [b]
        assert sync("b")["observed_stop"] == 2
        assert progress(all_hosts)["pending"] == 1

    failed = call("desk", "device", "progress", "--request-id", all_hosts, status=4)
    assert failed["request_id"] == all_hosts and failed["delivery"] == "delivery_unconfirmed"
    assert failed["next_action"] == "check_device_progress"
    assert history(selective)["state"] == "intake_closed"
    assert history(all_hosts)["pending"] == 1
    assert history()["next_pending"] == all_hosts
    result = subprocess.run([BINARY, "tui", "--profile", "lab", "--once"],
                            env={"HEARTH_HOME": str(root / "desk")}, text=True,
                            capture_output=True, stdin=subprocess.DEVNULL, timeout=15)
    assert result.returncode == 1 and "Stop pending" in result.stdout, result.stdout
    assert all_hosts in result.stdout and "1/2 acknowledged" in result.stdout
    assert "exit 0/2" in result.stdout
    configure("other", "console", f"console.identity={identity}", "console.broker=" + url,
              "console.broker_key=" + pin)
    assert not history(desk="other")["stops"]
    disconnected = "d" * 32
    command = ["device", "stop", "--owner", owner, "--request-id", disconnected, "--all"]
    assert call("other", *command, status=4)["delivery"] == "delivery_unconfirmed"
    assert history(disconnected, "other")["state"] == "delivery_unconfirmed"
    assert history(disconnected, "other")["stop_counts"] is None
    collision = ["device", "stop", "--owner", owner, "--request-id", selective, "--all"]
    assert call("other", *collision, status=4)["request_id"] == selective
    archive = ["device", "archive-unknown", "--owner", owner, "--request-id"]
    call("desk", *archive, all_hosts, status=6)
    assert history()["next_pending"] == all_hosts
    call("b", "device", "sync", status=4)
    call("panel", "display", "read", "--id", display, status=4)
    emergency = check_slot(root, call, active, until)
    with active("hub", "controller"):
        reconnect()
        assert call("other", *command, status=3)["delivery"] == "delivery_unconfirmed"
        assert all(d["local_name"] is None for d in call("other", "devices")["devices"])
        assert devices()[a]["local_name"] == "North-1"
        assert all(d["stop_revision"] == 2 for d in devices().values())
        assert history(desk="other")["next_pending"] == selective
        call("other", *collision, status=6)
        assert history(desk="other")["next_pending"] == disconnected
        assert history(selective, "other")["state"] == "delivery_unconfirmed"
        archived = call("other", *archive, disconnected)
        assert archived["state"] == "delivery_unconfirmed" and archived["archived"]
        assert not history(selective, "other")["archived"]
        call("other", *archive, selective)
        assert history(desk="other")["next_pending"] is None
        refused = ["device", "stop", "--owner", owner, "--request-id", all_hosts, *one]
        assert call("other", *refused, status=6)["delivery"] == "refused"
        assert call("other", *refused, status=6)["delivery"] == "refused"
        assert history(all_hosts, "other")["state"] == "refused"
        call("other", *archive, all_hosts, status=6)
        assert progress(selective)["requested_scope"]["scope"] == "one"
        assert progress(all_hosts)["requested_scope"] == {"scope": "all"}
        assert stop(all_hosts, "--all")["pending"] == 1
        with active("b", "worker"):
            reply = until(lambda: progress(all_hosts), lambda r: r["pending"] == 0)
            assert reply["state"] == "intake_closed"
        assert call("b", "device", "status")["acknowledged"] == 2
        assert progress(all_hosts)["state"] == "intake_closed"
        assert history(all_hosts)["stop_counts"]["intake_closed"] == 2
        assert history(all_hosts)["stop_counts"]["execution_confirmed"] == 0
        call("desk", "device", "revoke", "--owner", owner, *one)
        assert grant_status(steady) == "active"
        assert sync("a")["state"] == "revoked"
        assert grant_status(steady) == "revoked"
        assert confirm(*first)["presence"] == "revoked"
        assert sync("b")["state"] == "confirmed"
        new = enroll("a", "--device", a, "--generation", "2")
        assert confirm(*new)["presence"] == "never_seen"
        assert sync("a")["observed_stop"] == 0
        assert call("a", "sharing", "status")["emergency_lock"] == emergency
        result = call("a", "sharing", "unlock", "--lock", emergency)
        assert result["intake"] == "off" and result["emergency_lock"] is None
        call("a", "sharing", "unlock", "--lock", emergency, status=6)
        assert devices()[a]["target"]["generation"] == 2
        assert devices()[a]["local_name"] is None
        call("desk", *label, *one, "--name", "obsolete", status=6)
        assert devices()[a]["local_name"] is None
        assert all(d["target"]["generation"] == 1 for d in progress(all_hosts)["targets"])
        saved = history(all_hosts)
        assert saved["state"] == "intake_closed" and saved["acknowledged"] == 2
        assert all(d["target"]["generation"] == 1 for d in saved["targets"])
        assert call("desk", "device", "progress", "--request-id", all_hosts)["acknowledged"] == 2
        env = {"HEARTH_HOME": str(root / "desk")}
        relabel = [*label, "--device", a, "--generation", "2", "--name"]
        call("desk", *relabel, "Cabinet-A")
        call("desk", *label, "--device", b, "--generation", "1", "--name", "Cabinet-B")
        args = ("--profile", "lab", "--devices")
        frame = run(BINARY, "tui", *args, "--once", env=env)
        assert "04  Private devices" in frame and "2 of 2 reporting" in frame
        assert a[:14] in frame and b[:14] in frame and pin not in frame
        for machine, name in ((a, "Cabinet-A"), (b, "Cabinet-B")):
            assert any(machine[:14] in line and name in line for line in frame.splitlines())
        assert "DEMO" not in frame and "Jo " not in frame
        generation = "2"
        focus = ("--profile", "lab", "--device", a, "--generation", generation)
        frame = run(BINARY, "tui", *focus, "--once", env=env)
        assert a in frame and "generation 2" in frame and b[:14] not in frame
        assert "Cabinet-A" in frame and "Cabinet-B" not in frame
        for device, version in ((a, "1"), ("0" * 32, "1")):
            result = subprocess.run([BINARY, "tui", "--profile", "lab", "--device", device,
                              "--generation", version, "--once"], env=env, text=True,
                             capture_output=True, timeout=12)
            assert result.returncode == 1
            assert "Check the ID and your access." in result.stdout
            assert a[:14] not in result.stdout and b[:14] not in result.stdout
        with Terminal(*focus, env=env) as term:
            term.wait(f"Device {a}   generation 2")
            term.send(b"S")
            term.wait(f"Close intake {a} g2")
            call("desk", *relabel, "Cabinet-C")
            term.wait("Device changed. Stop cancelled.", timeout=20)
            term.send(b"Y")
            assert devices()[a]["stop_revision"] == 0
            term.send(b"S")
            term.wait(f"Close intake {a} g2")
            term.send(b"\x1b")
            term.wait("S close intake")
            term.done()
        selected = max(a, b)
        with Terminal(*args, env=env) as term:
            term.wait("S close intake", timeout=12)
            term.send(b"jS")
            term.wait(f"Close intake {selected} g")
            term.send(b"\x1b")
            term.wait("S close intake")
            term.send(b"A")
            term.wait("ALL your devices")
            term.send(b"\x1b")
            term.wait("S close intake")
            assert [d["stop_revision"] for d in devices().values()] == ([0, 2] if a < b else [2, 0])
            term.send(b"S")
            term.wait(f"Close intake {selected} g")
            term.send(b"Y")
            term.wait("0/1 acknowledged", timeout=12)
            issued = history()["next_pending"]
            assert issued and history(issued)["targets"][0]["target"]["id"] == selected
            reopened = run(BINARY, "tui", "--profile", "lab", "--once", env=env)
            assert "Stop pending" in reopened and issued in reopened
            assert "04  Private devices" in reopened
            rows = devices()
            assert rows[selected]["stop_revision"] == 3
            other = min(a, b)
            assert rows[other]["stop_revision"] == (0 if a == other else 2)
            term.send(b"A")
            term.wait("ALL your devices")
            term.send(b"Y")
            term.wait("0/2 acknowledged", timeout=12)
            assert [d["stop_revision"] for d in devices().values()] == [4, 4]
            for host in ("a", "b"):
                assert sync(host)["observed_stop"] == 4
                assert sync(host)["acknowledged"] == 4
            term.wait("2/2 acknowledged  exit 0/2", timeout=18)
            until(lambda: history(), lambda report: report["next_pending"] is None)
            assert history(issued)["state"] == "intake_closed"
            term.done()
    check_crash(root, until)
    for host in ("a", "b"):
        for path in (root / host).rglob("*"):
            if path.is_file():
                assert identity.read_bytes() not in path.read_bytes()
                if path.suffix == ".key":
                    assert json.loads(path.read_text())["kind"] == "hearth/device-control/v1"


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(tmp))
    print("Private device pairing, isolation, selective and offline stops, rotation and replay passed.")
