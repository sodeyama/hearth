"""Test a live configuration grant across three isolated Linux UIDs."""
from pathlib import Path
from subprocess import PIPE, Popen, run
import json
import os
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / "target/debug/hearth"
OWNER, HELPER, STRANGER = os.geteuid(), 65532, 65531


def exercise(folder):
    assert OWNER not in (0, HELPER, STRANGER)
    for name, mode in [("socket", 0o711), ("state", 0o700)]:
        (folder / name).mkdir()
        (folder / name).chmod(mode)
    socket = "/access/config"
    profile = ["--profile", "desk", "--json"]

    def argv(uid, *args):
        command = [
            "docker", "run", "--rm", "-i", "--pull=never", "--network=none",
            "--cap-drop=ALL", "--security-opt=no-new-privileges", "--read-only",
            "--pids-limit=64", "--cpus=1", "--memory=256m", "--user", f"{uid}:{uid}",
            "--tmpfs", "/tmp:rw,noexec,nosuid,size=32m",
            "-v", f"{BINARY.resolve(strict=True)}:/bin/hearth:ro",
            "-v", f"{folder / 'socket'}:/access" + ("" if uid == OWNER else ":ro"),
        ]
        if uid == OWNER:
            command += ["-v", f"{folder / 'state'}:/state", "-e", "HEARTH_HOME=/state"]
        return command + ["rust:1.92-bookworm", "nice", "-n", "12", "/bin/hearth",
                          *args, *profile]

    def call(uid, *args, body=None, statuses=(0,)):
        result = run(argv(uid, *args), capture_output=True, text=True,
                     input=json.dumps(body) if body is not None else "", timeout=20)
        assert result.returncode in statuses, (args[:2], result.returncode, result.stderr)
        assert not result.stderr and "PRIVATE-EXAMPLE" not in result.stdout
        response = json.loads(result.stdout)
        assert response["version"] == 1 and response["ok"] == (result.returncode == 0)
        return response.get("data", response.get("error"))

    key = "console.refresh_secs"
    initial = call(OWNER, "setup", "plan", "--role", "console,worker",
                   "--set", "console.identity=PRIVATE-EXAMPLE")
    call(OWNER, "setup", "apply", "--plan", "-", body=initial)
    issued = call(OWNER, "access", "grant", "--principal", str(HELPER), "--role", "console",
                  "--allow", key, "--range", "5..30", "--ttl", "2m")
    grant = issued["grant"]["id"]
    route = ["--via", socket, "--owner-uid", str(OWNER), "--grant", grant]
    with Popen(argv(OWNER, "access", "serve", "--socket", socket, "--grant", grant),
               stdin=PIPE, stdout=PIPE, stderr=PIPE) as service:
        try:
            for _ in range(100):
                if (folder / "socket/config").is_socket():
                    break
                assert service.poll() is None
                time.sleep(0.05)
            assert (folder / "socket/config").is_socket()
            call(STRANGER, "config", "get", key, *route, statuses=(3, 4, 5))
            call(HELPER, "config", "get", "console.identity", *route, statuses=(3,))
            call(HELPER, "config", "set", key + "=31", *route, statuses=(3,))
            call(HELPER, "config", "set", key + "=10", "worker.poll_secs=12",
                 *route, statuses=(3,))
            plan = call(HELPER, "config", "set", key + "=10", *route)
            assert plan["roles"] == ["console"]
            reviewed = call(HELPER, "config", "diff", "--plan", "-", *route, body=plan)
            assert [f["key"] for f in reviewed["changes"]] == [key]
            apply = ("config", "apply", "--plan", "-", *route)
            ack = call(HELPER, *apply, body=plan)
            assert ack == call(HELPER, *apply, body=plan)
            assert call(HELPER, "config", "get", key, "--effective", *route)["value"] == 10
            waiting = call(HELPER, "config", "set", key + "=15", *route)
        finally:
            call(OWNER, "access", "revoke", grant)
            out, err = service.communicate(timeout=20)
            assert service.returncode == 0 and not err, err
            assert json.loads(out)["data"]["status"] == "closed"
    assert not (folder / "socket/config").exists()
    call(HELPER, *apply, body=waiting, statuses=(3, 4))
    latest = call(OWNER, "config", "get", key, "--effective")
    assert latest["revision"] == 2 and latest["value"] == 10
    assert call(OWNER, "access", "list")["grants"][0]["status"] == "revoked"


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(tmp))
    print("Owner, authorized helper, denied UID, replay and revocation passed.")
