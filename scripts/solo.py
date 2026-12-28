from contextlib import contextmanager
from pathlib import Path
import tempfile
import time

from setup import invoke
from terminal import BINARY, Terminal, child, run, unused_port


def exercise(root):
    base = root / "one"
    env = {"HEARTH_HOME": str(base)}
    domain = "lab.example"
    handle = "github:alice"
    owner = f"{handle}@{domain}"
    profile = ["--profile", "solo"]
    listen = f"127.0.0.1:{unused_port()}"
    url = "http://" + listen
    member = root / "member.key"
    initial = root / "first.toml"
    proof = root / "pairing.json"
    daemon = BINARY.with_name("hearthd")

    def call(*args, **options):
        return invoke(base, [*args, *profile], **options)

    def apply(group, plan):
        call("config", "validate", "--plan", "-", stdin=plan)
        call("config", "diff", "--plan", "-", stdin=plan)
        if plan["approval_required"]:
            call(group, "apply", "--plan", "-", stdin=plan, status=7)
            call("approve", "--plan", "-", stdin=plan)
        assert call(group, "apply", "--plan", "-", stdin=plan)["intake"] == "off"

    def status(role):
        return call("service", "status", "--role", role)

    @contextmanager
    def active(role):
        with child(BINARY, "service", "run", *profile, "--role", role, env=env) as process:
            for _ in range(100):
                assert process.poll() is None
                state = status(role)
                if state["running"] is True:
                    break
                time.sleep(0.1)
            assert state["running"] is True and state["intake"] == "off"
            instance = state["instance"]
            yield instance
            assert status(role)["instance"] == instance
            call("service", "stop", "--role", role, "--instance", instance)
            assert process.wait(timeout=15) == 0

    public = run(BINARY, "keygen", "--handle", handle, "--guild", domain, "--out", member, env=env)
    plan = call("setup", "plan", "--role", "controller,worker,console",
                "--set", "controller.domain=" + domain, "--set", "controller.listen=" + listen,
                "--set", "worker.broker=" + url, "--set", "console.broker=" + url,
                "--set", f"console.identity={member}")
    apply("setup", plan)
    call("config", "export", "--local", "--format", "guild-toml", "--out", initial)
    run(daemon, "member", "add", "--config", initial, handle, public, env=env)
    assert owner in run(daemon, "member", "list", "--config", initial, env=env)
    pin = call("device", "broker-key", "--create")["broker_key"]
    changes = call("config", "set", "controller.device_control=true", "console.broker_key=" + pin)
    assert changes["approval_required"]
    apply("config", changes)
    with active("controller") as server:
        offer = call("device", "enroll", "--owner", owner, "--broker-key", pin, "--out", proof)
        call("device", "confirm", "--request", proof, "--fingerprint", offer["fingerprint"])
        assert call("device", "sync")["state"] == "confirmed"
        device = offer["target"]["id"]
        one = ["--owner", owner, "--device", device, "--generation", "1"]
        call("device", "label", *one, "--name", "Local")
        assert not status("controller")["restart_required"]
        with active("worker") as worker:
            frame = run(BINARY, "tui", *profile, "--devices", "--once", env=env)
            assert "04  Local services" in frame and "04  Private devices" in frame

            def verify_panel(text):
                lines = text.splitlines()
                assert any("LIVE" in s and "managed intake OFF" in s for s in lines)
                assert any("Worker" in s and "running" in s for s in lines)
                header = next(s for s in lines if "Device ID" in s and "Local name" in s)
                row = next(s for s in lines if s.lstrip("> ").startswith(device[:14]))
                assert header.index("Device ID") == row.index(device[:14])
                assert header.index("Local name") == row.index("Local")

            verify_panel(frame)
            with Terminal(*profile, "--devices", env=env) as ui:
                seen = ui.wait("S close intake", timeout=12, full_frame=True)
                verify_panel(seen)
                ui.done()
            assert status("worker")["instance"] == worker
            assert status("controller")["instance"] == server
            req = "9" * 32
            assert call("device", "stop", *one, "--request-id", req)["pending"] == 1
        for _ in range(2):
            call("device", "sync")
        assert call("device", "progress", "--request-id", req)["state"] == "intake_closed"
    with active("controller") as restarted:
        assert server != restarted
        saved, = call("devices")["devices"]
        assert saved["local_name"] == "Local" and saved["closed_through"] == 1
        assert call("device", "history", "--request-id", req)["stops"][0]["state"] == "intake_closed"
        with active("worker") as fresh:
            assert worker != fresh and status("worker")["intake"] == "off"
            assert call("device", "status")["acknowledged"] == 1
    assert all(status(role)["running"] is False for role in ("controller", "worker"))
    print("One controller, console and enrolled worker shared a profile across restarts with intake off.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        exercise(Path(temp).resolve())
