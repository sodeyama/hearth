from contextlib import contextmanager
import json
import os
from pathlib import Path
import select
import socket
import subprocess
import sys
import tempfile

from terminal import BINARY, Terminal, broker_fixture, run

SOCKET = Path("/access/progress")


def synchronize():
    print("ready", flush=True)
    assert input() == "continue"


def owner(uid):
    with tempfile.TemporaryDirectory() as temp, broker_fixture(Path(temp)) as setup:
        env, manifest = setup[:2]
        job = run(BINARY, "submit", manifest, env=env).split()[0]
        manifest.write_text(manifest.read_text().replace('name = "dry-run"', 'name = "other"'))
        assert job != run(BINARY, "submit", manifest, env=env).split()[0]
        with Terminal("--job", job, "--agent-socket", SOCKET,
                      "--reader-uid", "65531=Other", "--reader-uid", f"{uid}=Selected", env=env) as ui:
            ui.wait("Reader off")
            assert not SOCKET.exists()
            ui.send(b"v")
            ui.wait("Every process running as UID 65531")
            ui.send(b"j")
            ui.wait(f"Every process running as UID {uid}")
            ui.send(b"\x1b[200~y\x1b[201~\r")
            ui.wait("Y grant access")
            assert not SOCKET.exists()
            ui.send(b"y")
            ui.wait(f"SHARING  {job}")
            denied()
            synchronize()
            run(BINARY, "cancel", job, env=env)
            ui.wait("closed", 12)
            synchronize()
            ui.send(b"x")
            ui.wait("Reader disconnected")
            assert not SOCKET.exists()
            synchronize()
            ui.send(b"vy")
            ui.wait(f"SHARING  {job}")
            synchronize()
            Path(env["HEARTH_IDENTITY"]).rename(Path(temp) / "old.key")
            ui.wait("First run", 10)
            assert not SOCKET.exists()
            ui.done()


def denied():
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
        conn.settimeout(2)
        conn.connect(str(SOCKET))
        assert conn.recv(1) == b""


def reader(uid):
    args = ["--socket", SOCKET, "--owner-uid", uid]

    def request(*opts, expected=True):
        result = subprocess.run(
            [BINARY, "agent", "--json", *opts], input=b'{"op":"hearth_list_jobs"}',
            capture_output=True, timeout=5
        )
        assert (result.returncode == 0) == expected
        reply = json.loads(result.stdout)
        assert reply["ok"] == expected
        return reply

    request(*args[:-1], "0", expected=False)
    initial = request(*args)
    assert len(initial["jobs"]) == 1
    job = initial["jobs"][0]
    assert job["total"] == 4 and not job["cancelled"]
    assert all(x not in str(initial) for x in ("alice", "guild.", "hf://", "dry-run", "ncu"))

    with subprocess.Popen([BINARY, "mcp", *args], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, bufsize=0) as mcp:
        def call(name, **params):
            obj = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                "name": name, "arguments": params,
                "_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28"},
            }}
            mcp.stdin.write(json.dumps(obj).encode() + b"\n")
            assert select.select([mcp.stdout], [], [], 5)[0]
            return json.loads(mcp.stdout.readline())["result"]["structuredContent"]

        assert call("hearth_capabilities")["mode"] == "live"
        assert call("hearth_get_job", job_id=job["job_id"])["job"] == job
        assert not call("hearth_get_job", job_id="0" * 32)["ok"]
        synchronize()
        update = call("hearth_changes", job_id=job["job_id"], cursor=initial["cursor"])
        assert update["changed"] and update["job"]["cancelled"]
        synchronize()
        request(*args, expected=False)
        assert call("hearth_capabilities")["mode"] == "off"
        synchronize()
        assert request(*args)["jobs"][0]["job_id"] != job["job_id"]
        assert call("hearth_capabilities")["mode"] == "off"
        synchronize()
        mcp.stdin.close()
        assert mcp.wait(timeout=4) == 0
        request(*args, expected=False)


@contextmanager
def container(shared, role, account, peer):
    command = [
        "docker", "run", "--rm", "-i", "--pull=never", "--network=none",
        "--cap-drop=ALL", "--security-opt=no-new-privileges", "--read-only",
        "--pids-limit=128", "--cpus=1", "--memory=1g", "--user", f"{account}:{account}",
        "--tmpfs", "/tmp:rw,noexec,nosuid,size=64m", "-w", "/test",
        "-v", f"{shared}:/access" + ("" if role == "owner" else ":ro"),
    ]
    paths = [
        (Path(__file__), "run.py"), (Path(__file__).with_name("terminal.py"), "terminal.py"),
        (BINARY, "target/debug/hearth"),
    ]
    if role == "owner":
        paths.append((BINARY.with_name("hearthd"), "target/debug/hearthd"))
        for filename in ("examples/guild.toml", "examples/dry-run.hearth.toml"):
            paths.append((Path(filename), filename))
    for local, dest in paths:
        command.extend(["-v", f"{local.resolve(strict=True)}:/test/{dest}:ro"])
    command.extend(["rust:1.92-bookworm", "nice", "-n", "12", "python3", "-B",
                    "run.py", role, str(peer)])
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          bufsize=0) as process:
        try:
            yield process
        finally:
            process.stdin.close()
            assert process.wait(timeout=20) == 0


def exercise(shared):
    account = os.geteuid()
    assert account not in (0, 65531, 65532)

    def ready(process):
        assert select.select([process.stdout], [], [], 25)[0]
        assert process.stdout.readline() == b"ready\n"

    with container(shared, "owner", account, 65532) as member:
        ready(member)
        with container(shared, "denied", 65531, account):
            pass
        with container(shared, "reader", 65532, account) as tool:
            for _ in range(3):
                ready(tool)
                member.stdin.write(b"continue\n")
                ready(member)
                tool.stdin.write(b"continue\n")
            ready(tool)
            member.stdin.write(b"continue\n")
            assert member.wait(timeout=20) == 0
            tool.stdin.write(b"continue\n")


if __name__ == "__main__":
    if len(sys.argv) == 1:
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp) / "channel"
            directory.mkdir(mode=0o711)
            directory.chmod(0o711)
            exercise(directory)
        print("Separate accounts, live progress, revocation and lost membership passed.")
    elif sys.argv[1] == "owner":
        owner(sys.argv[2])
    elif sys.argv[1] == "reader":
        reader(sys.argv[2])
    elif sys.argv[1] == "denied":
        denied()
