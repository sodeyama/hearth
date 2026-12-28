"""Crash only our disposable worker and check its inherited validator lock."""
from contextlib import contextmanager
import fcntl
import os
import signal
import sqlite3
import subprocess

from setup import invoke
from terminal import BINARY, child


def exercise(root, until):
    home = root / "recovery"
    env = {"HEARTH_HOME": str(home)}

    def call(name, *args, **options):
        return invoke(home, [*args, "--profile", name], **options)

    def balances():
        with sqlite3.connect(f"file:{root}/guild/guild.db?mode=ro", uri=True) as db:
            return (
                db.execute("SELECT id,ncu,suspended,open_cases FROM members ORDER BY id").fetchall(),
                db.execute("SELECT COUNT(*),COUNT(receipt) FROM leases").fetchone(),
                db.execute("SELECT COUNT(*) FROM account_entries").fetchone(),
            )

    def run(name):
        return [BINARY, "service", "run", "--profile", name, "--role", "worker"]

    def state(name):
        return call(name, "sharing", "status")

    def running(name, previous=None):
        return until(lambda: state(name), lambda s: s["running"] and s["instance"] != previous)

    def check(name, req, snapshot, status=0):
        return call(name, "sharing", "check", "--request-id", req, "--instance", snapshot["instance"],
                    "--if-revision", str(snapshot["revision"]), "--barrier", str(snapshot["barrier"]),
                    status=status)

    def free():
        with (home / "profiles-v1/first.validator.lock").open("r+b") as fd:
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                return True
            except BlockingIOError:
                return False

    @contextmanager
    def suspended_orphan():
        proc = subprocess.Popen(run("first"), env=env, start_new_session=True, stdin=subprocess.DEVNULL,
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        stopped = False
        try:
            started = running("first")
            check("first", "1" * 32, started)
            active = until(lambda: state("first"), lambda r: r["check"]["phase"] == "running")
            group = proc.pid
            assert group > 1 and os.getpgid(group) == group
            assert os.getpgid(active["check"]["pid"]) == group
            os.killpg(group, signal.SIGSTOP)
            stopped = True
            proc.kill()
            assert proc.wait(timeout=6) == -signal.SIGKILL
            assert not free()
            yield started
        finally:
            if stopped:
                try:
                    os.killpg(group, signal.SIGCONT)
                except ProcessLookupError:
                    pass
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=6)

    for name in ("first", "second"):
        plan = call(name, "setup", "plan", "--role", "worker")
        if plan["approval_required"]:
            call(name, "approve", "--plan", "-", stdin=plan)
        call(name, "setup", "apply", "--plan", "-", stdin=plan)
    before = balances()
    with child(*run("second"), env=env) as other, child("/bin/sleep", "90", env={}) as unrelated:
        peer = running("second")
        locked = "3" * 32
        with suspended_orphan() as previous:
            assert not free()
            with child(*run("first"), env=env):
                current = running("first", previous["instance"])
                assert current["check"]["phase"] == "unconfirmed"
                assert current["intake"] == "off" and not current["emergency_lock"]
                check("first", "2" * 32, current, 6)
                check("second", "2" * 32, peer)
                stop = call("first", "sharing", "stop", "--mode", "now", "--request-id", locked)
                assert stop["stop"]["active_check"] == current["check"]["id"]
                assert stop["stop"]["state"] == "exit_unconfirmed"
                call("first", "sharing", "unlock", "--lock", locked, status=6)
                assert state("second")["instance"] == peer["instance"]
                assert other.poll() is None and unrelated.poll() is None
        until(free, bool)
        with child(*run("first"), env=env):
            started = running("first", current["instance"])
            assert started["emergency_lock"] == locked
            cleared = call("first", "sharing", "unlock", "--lock", locked)
            check("first", "4" * 32, cleared)
            until(lambda: state("first"), lambda s: s["check"]["phase"] == "passed")
            historical = call("first", "sharing", "status", "--request-id", "1" * 32)
            assert historical["check"]["phase"] == "unconfirmed"
            assert not historical["check"]["reaped"]
            assert other.poll() is None and unrelated.poll() is None
            assert state("second")["check"]["phase"] == "passed"
    assert balances() == before
    print("Independent profiles, orphan exclusion and unchanged credits passed.")
