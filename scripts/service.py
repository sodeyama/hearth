"""Use only new temporary profiles, test keys and one loopback Guild."""
from contextlib import closing, contextmanager
import json
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import time

from terminal import BINARY, Terminal, child, run, unused_port


def exercise(root):
    home = root / "state"
    env = {"HEARTH_HOME": str(home)}
    name = "solo"
    domain = "guild.tokyo-oss-lab.example"
    member = root / "member.key"
    directory = root / "controller"
    directory.mkdir(mode=0o700)
    config = root / "guild.toml"
    port = unused_port()
    broker = f"http://127.0.0.1:{port}"

    def request(*args, plan=None, code=0):
        result = subprocess.run([BINARY, *args, "--profile", name, "--json"],
                                input=json.dumps(plan) if plan else "",
                                capture_output=True, text=True, timeout=15, env=env)
        assert result.returncode == code, (args[:2], result.stderr, result.stdout)
        output = json.loads(result.stdout)
        return output["data"] if code == 0 else output["error"]

    def status(role):
        return request("service", "status", "--role", role)

    @contextmanager
    def active(role):
        command = [BINARY, "service", "run", "--profile", name, "--role", role]
        with child(*command, env=env) as process:
            for _ in range(50):
                assert process.poll() is None
                state = status(role)
                if state["running"] is True:
                    break
                time.sleep(0.1)
            assert state["running"] and state["intake"] == "off"
            assert state["revision"] == state["observed_revision"]
            instance = state["instance"]
            duplicate = subprocess.run(command, env=env, capture_output=True, timeout=15)
            assert duplicate.returncode == 6
            yield instance
            assert process.poll() is None
            result = request("service", "stop", "--role", role, "--instance", instance)
            assert result["stop_requested"] is True
            assert process.wait(timeout=15) == 0
            assert status(role)["phase"] == "stopped"

    public = run(BINARY, "keygen", "--handle", "github:sodeyama", "--guild", domain,
                 "--out", member, env=env)
    runtime = next(item["reference"] for item in
                   json.loads(run(BINARY, "config", "schema", "--json", env=env))["data"]["runtimes"]
                   if item["runner"] == "dry-run")
    plan = request("setup", "plan", "--role", "controller,worker,console",
                   "--set", f"controller.domain={domain}",
                   "--set", f"controller.listen=127.0.0.1:{port}",
                   "--set", f"controller.data_dir={directory}",
                   "--set", "controller.approved_runtimes=" + json.dumps([runtime]),
                   "--set", f"console.broker={broker}", "--set", f"console.identity={member}")
    request("approve", "--plan", "-", plan=plan)
    request("setup", "apply", "--plan", "-", plan=plan)
    request("config", "export", "--local", "--format", "guild-toml", "--out", config)
    run(BINARY.with_name("hearthd"), "member", "add", "--config", config,
        "github:sodeyama", public, env=env)
    def services():
        output = run(BINARY, "tui", "--services", "--profile", name, "--once", env={
            **env, "HEARTH_BROKER": "http://127.0.0.1:1", "HEARTH_IDENTITY": "/invalid"
        })
        assert "04  Local services" in output and "Managed intake OFF" in output
        assert "No connection to the Guild" in output
        assert str(member) not in output and directory.as_posix() not in output
        assert "DEMO" not in output and "Jo " not in output
        return output

    assert "Controller    unknown" in services()
    assert status("controller")["running"] is None
    with active("controller") as first:
        job = run(BINARY, "submit", "examples/dry-run.hearth.toml",
                  "--profile", name, env=env).split()[0]
        run(BINARY, "tui", "--profile", name, "--once", env=env)
        with active("worker") as other:
            assert status("controller")["instance"] == first
            assert "Worker        running" in services()
            with closing(sqlite3.connect(home / "profiles-v1/settings.db")) as lock:
                lock.execute("BEGIN IMMEDIATE")
                time.sleep(4.5)
                lock.rollback()
            for role, expected in [("controller", first), ("worker", other)]:
                actual = status(role)
                assert actual["running"] and actual["instance"] == expected
                assert actual["stop_requested"] is False
        assert status("controller")["running"]
        checks = request("doctor")
        assert checks["services_observed"] is True
        assert request("setup", "status")["services_observed"] is True
        controller = next(row for row in checks["checks"] if row["role"] == "controller")
        assert controller["state"] == "serving" and controller["supervisor"]["instance"] == first
        location = request("config", "get", "controller.listen", "--effective")
        assert location["redacted"] and location["observed"]["redacted"]
        assert str(port) not in json.dumps(location["observed"]["value"])

        def apply(setting, protected=False):
            edit = request("config", "set", setting)
            assert edit["approval_required"] is protected
            if protected:
                request("approve", "--plan", "-", plan=edit)
            return request("config", "apply", "--plan", "-", plan=edit)

        apply("console.refresh_secs=19")
        assert status("controller")["restart_required"] is False
        key = "controller.policy.max_shards_per_job"
        before = request("config", "get", key, "--effective")["value"]
        after = before - 1 if before > 10 else before + 1
        apply(f"{key}={after}", protected=True)
        live = request("config", "get", key, "--effective")
        assert live["observed"]["value"] == before and live["value"] == after
        assert live["restart_required"] is True
        assert "restart required" in services()
        assert request("doctor", "--role", "controller")["checks"][0]["state"] == "restart_required"
        moving = request("config", "set", f"controller.data_dir={root / 'other'}")
        request("approve", "--plan", "-", plan=moving)
        request("config", "apply", "--plan", "-", plan=moving, code=6)
        assert status("controller")["instance"] == first
    assert request("config", "get", key, "--effective")["observed"] is None
    with active("controller") as second:
        current = request("config", "get", key, "--effective")
        assert current["observed"]["value"] == after and current["restart_required"] is False
        assert first != second
        old = request("service", "stop", "--role", "controller", "--instance", first, code=6)
        assert old["code"] == "conflict_replan"
        assert status("controller")["stop_requested"] is False
        jobs = json.loads(run(BINARY, "status", "--profile", name, "--json", env=env))["jobs"]
        assert len(jobs) == 1 and jobs[0]["id"] == job
        with active("worker"):
            assert status("worker")["intake"] == "off"

    with closing(sqlite3.connect(home / "profiles-v1/settings.db")) as conn:
        conn.execute("""CREATE TRIGGER heartbeat_failure BEFORE UPDATE ON supervisors
                     WHEN NEW.role = 'worker' AND NEW.phase = 'running'
                     BEGIN SELECT RAISE(ABORT, 'test'); END""")
        try:
            with child(BINARY, "service", "run", "--profile", name, "--role", "worker",
                       env=env) as process:
                assert process.wait(timeout=12) == 3
            assert status("worker")["phase"] == "failed"
        finally:
            conn.execute("DROP TRIGGER heartbeat_failure")

    def managed(role, decision):
        ticket = request("service", "plan", "--role", role, "--action", decision)
        assert ticket["approval_required"] and ticket["service_action"] == decision
        assert ticket["role"] == role and str(home) not in json.dumps(ticket)
        approved = request("config", "validate", "--plan", "-", plan=ticket)
        assert approved["valid"] and not approved["approved"]
        args = ("service", "apply", "--plan", "-")
        request(*args, plan=ticket, code=7)
        forged = {**ticket, "service_action": "enable"}
        request("approve", "--plan", "-", plan=forged, code=6)
        request("approve", "--plan", "-", plan=ticket)
        result = request(*args, plan=ticket)
        assert result["status"] == "confirmed" and result["intake"] == "off"
        assert result == request("operation", "status", ticket["request_id"])
        assert result == request(*args, plan=ticket)
        if decision == "install":
            with closing(sqlite3.connect(home / "profiles-v1/settings.db")) as db:
                def save(receipt):
                    db.execute("UPDATE requests SET outcome=? WHERE id=?",
                               (json.dumps(receipt), ticket["request_id"]))
                    db.commit()
                try:
                    for state in ("pending", "unconfirmed"):
                        save({**result, "status": state, "raw": "secret-argument"})
                        error = request(*args, plan=ticket, code=4)
                        assert error["request_id"] == ticket["request_id"] and error["status"] == state
                        assert "secret-argument" not in json.dumps(error)
                        assert error["next_action"] == "check_operation_status"
                        with closing(sqlite3.connect(home / f"profiles-v1/{name}.transitions.lock")) as held:
                            held.execute("BEGIN EXCLUSIVE")
                            assert request(*args, plan=ticket, code=4) == error
                            request(*args, plan=forged, code=6)
                finally:
                    save(result)
        return ticket

    for role in ("worker", "controller"):
        managed(role, "install")
        assert status(role)["registration"]["installed"]
        assert status(role)["running"] is False
        request("service", "plan", "--role", role, "--action", "enable", code=6)
        if role == "worker":
            apply("worker.autostart=true", protected=True)
            unsafe = root / "untrusted"
            unsafe.mkdir()
            unsafe.chmod(0o770)
            env["HOME"] = str(unsafe)
            try:
                login = request("service", "plan", "--role", role, "--action", "enable")
                request("approve", "--plan", "-", plan=login)
                refused = request("service", "apply", "--plan", "-", plan=login, code=3)
                assert refused["code"] == "unavailable_or_denied"
                assert not list(unsafe.iterdir())
                assert not status(role)["registration"]["login_registered"]
                request("service", "plan", "--role", role, "--action", "enable")
                request("service", "plan", "--role", role, "--action", "remove")
            finally:
                del env["HOME"]
            apply("worker.autostart=false")
        if role == "controller":
            pending = request("service", "plan", "--role", role, "--action", "start")
            request("approve", "--plan", "-", plan=pending)
            moved = root / "saved"
            directory.rename(moved)
            try:
                directory.symlink_to(moved, target_is_directory=True)
                try:
                    request("service", "apply", "--plan", "-", plan=pending, code=3)
                    assert status(role)["running"] is False
                finally:
                    directory.unlink()
            finally:
                moved.rename(directory)
        try:
            start = managed(role, "start")
            before = status(role)
            assert before["running"] and not before["registration"]["login_registered"]
            if role == "controller":
                assert job in run(BINARY, "status", "--profile", name, "--json", env=env)
            request("service", "plan", "--role", role, "--action", "remove", code=6)
            if role == "controller":
                apply("controller.device_control=true", protected=True)
                check = request("doctor", "--role", role)["checks"][0]
                assert check["service_running"] and check["startup_blocked"]
                assert check["next_action"] == "check_controller_storage_and_key"
                request("service", "plan", "--role", role, "--action", "restart", code=3)
                assert not (directory / "broker.key").exists()
                request("device", "broker-key", "--create")
                assert request("doctor", "--role", role)["checks"][0]["startup_blocked"] is False
                change = request("service", "plan", "--role", role, "--action", "restart")
                assert len(change["controller_key_digest"]) == 64
                request("approve", "--plan", "-", plan=change)
                keyfile = directory / "broker.key"
                saved = directory / "reserved"
                keyfile.rename(saved)
                try:
                    request("service", "apply", "--plan", "-", plan=change, code=3)
                    current = status(role)
                    assert current["instance"] == before["instance"] and current["running"]
                    assert current["stop_requested"] is False and not keyfile.exists()
                finally:
                    saved.rename(keyfile)
            managed(role, "restart")
            replacement = status(role)
            assert replacement["instance"] != before["instance"] and replacement["running"]
            request("service", "apply", "--plan", "-", plan=start)
            assert status(role)["instance"] == replacement["instance"]
            if role == "worker":
                with Terminal("--profile", name, "--services", env=env) as screen:
                    screen.wait("! stop worker supervisor")
                    screen.send(b"!")
                    screen.wait("Stop local worker")
                    screen.send(b"\x1b")
                    screen.wait("! stop worker supervisor")
                    assert status("worker")["stop_requested"] is False
                    assert request("sharing", "status")["emergency_lock"] is None
                    screen.send(b"!")
                    screen.wait("Stop local worker")
                    screen.send(b"Y")
                    screen.wait("Worker        stopped", timeout=12)
                    screen.done()
                assert status("worker")["phase"] == "stopped"
                locked = request("sharing", "status")
                assert locked["emergency_lock"] and "EMERGENCY LOCK" in services()
                request("sharing", "unlock", "--lock", locked["emergency_lock"])
                assert "No emergency lock" in services()
            else:
                saved = directory / "expected-signing-key"
                keyfile = directory / "broker.key"
                keyfile.rename(saved)
                try:
                    request("device", "broker-key", "--create")
                    assert request("doctor", "--role", role)["checks"][0]["startup_blocked"]
                    request("service", "plan", "--role", role, "--action", "restart", code=3)
                    assert status(role)["instance"] == replacement["instance"]
                finally:
                    saved.replace(keyfile)
                managed(role, "stop")
            assert status(role)["phase"] == "stopped"
            attempt = subprocess.run(
                [BINARY, "service", "run", "--role", role, "--profile", name,
                 "--if-revision", str(start["base_revision"]), "--activation", start["request_id"]],
                env=env, capture_output=True, timeout=12,
            )
            assert attempt.returncode in (3, 6)
        finally:
            latest = status(role)
            if latest["running"] and latest["instance"]:
                request("service", "stop", "--role", role, "--instance", latest["instance"])
                for _ in range(120):
                    if status(role)["phase"] == "stopped":
                        break
                    time.sleep(0.1)
                assert status(role)["running"] is False
        managed(role, "remove")
        assert not status(role)["registration"]["installed"]
        assert (directory / "guild.db").is_file() and member.is_file()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        exercise(Path(temp))
    print("Role isolation, queue recovery, supervised restart and replay checks passed.")
