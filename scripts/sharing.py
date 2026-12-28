"""Real local child handles and two independent worker profiles during an outage."""
import os
import sqlite3

from terminal import Terminal


def exercise(root, call, active, until):
    def status(host="a", request=None):
        args = ["--request-id", request] if request else []
        return call(host, "sharing", "status", *args)

    def submit(host, req, state, expected=0):
        return call(host, "sharing", "check", "--request-id", req, "--instance", state["instance"],
                    "--if-revision", str(state["revision"]), "--barrier", str(state["barrier"]),
                    status=expected)

    def phase(host, name):
        return until(lambda: status(host), lambda row: row["check"] and row["check"]["phase"] == name)

    def stop(host, mode, req):
        return call(host, "sharing", "stop", "--mode", mode, "--request-id", req)

    def exited(pid):
        assert pid > 1
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return
        raise AssertionError("supervised validator is still present")

    emergency = "7" * 32
    call("desk", "sharing", "stop", "--mode", "now", status=3)
    with active("a", "worker"), active("b", "worker"):
        first, second = status(), status("b")
        assert first["intake"] == second["intake"] == "off"
        assert first["emergency_lock"] is second["emergency_lock"] is None
        assert first["barrier"] == 2 and second["barrier"] == 1
        for host, row in (("a", first), ("b", second)):
            assert submit(host, "3" * 32, row)["check"]["phase"] == "queued"
        a, b = (phase(host, "running")["check"]["pid"] for host in ("a", "b"))
        assert a > 1 and b > 1 and a != b
        submit("a", "4" * 32, first, 6)
        waiting = stop("b", "finish", "5" * 32)
        assert waiting["stop"]["state"] == "pending_exit" and not waiting["emergency_lock"]
        now = stop("a", "now", emergency)
        assert now["emergency_lock"] == emergency
        assert now["stop"]["state"] == "pending_exit"
        interrupted = phase("a", "interrupted")
        assert interrupted["check"]["reaped"] and interrupted["stop"]["state"] == "exit_confirmed"
        exited(a)
        assert status("b")["running"]
        assert status("a", emergency)["stop"]["check_reaped"]
        assert stop("a", "now", emergency)["barrier"] == interrupted["barrier"]
        submit("a", "4" * 32, interrupted, 6)
        assert submit("a", "3" * 32, first)["check"]["phase"] == "interrupted"
        assert stop("a", "intake", "6" * 32)["emergency_lock"] == emergency
        call("a", "sharing", "unlock", "--lock", "1" * 32, status=6)
        env = {"HEARTH_HOME": str(root / "b")}
        with Terminal("--profile", "lab", "--services", env=env) as term:
            term.wait("Managed intake OFF")
            term.done()
        finished = phase("b", "passed")
        assert finished["stop"]["state"] == "exit_confirmed" and finished["check"]["reaped"]
        assert finished["running"] and not finished["emergency_lock"]
        exited(b)
        submit("b", "4" * 32, second, 6)
        submit("b", "4" * 32, finished)
        before = phase("b", "running")
        closed = stop("b", "intake", "8" * 32)
        assert closed["stop"]["state"] == "intake_closed" and not closed["emergency_lock"]
        submit("b", "9" * 32, before, 6)
        assert phase("b", "passed")["check"]["reaped"]
        submit("b", "9" * 32, status("b"))
        last = phase("b", "running")["check"]["pid"]
    exited(last)
    assert status("b")["check"]["phase"] == "interrupted"
    with active("a", "worker"):
        later = status()
        assert later["emergency_lock"] == emergency and later["intake"] == "off"
        assert later["instance"] != first["instance"]
        assert "emergency_locked" in call("a", "doctor")["checks"][0]["blocked_by"]
        submit("a", "4" * 32, later, 6)
    with sqlite3.connect(f"file:{root}/guild/guild.db?mode=ro", uri=True) as db:
        assert db.execute("SELECT COUNT(*) FROM leases").fetchone() == (0,)
    print("Offline intake, finish, interruption, reaping, isolation and restart passed.")
    return emergency
