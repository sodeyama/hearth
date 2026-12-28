"""Check device control across two trusted checkouts using a private SSH tunnel.

Build both commands with cargo build --locked --bins in both checkouts.
Use python3 -B scripts/paired.py HOST /absolute/path/to/remote/checkout.
The SSH host must already be trusted and permit loopback reverse forwarding.
Only run against your own test host. This exercises a single owner's two
devices, not an invitation, external work or permission to offer a GPU.
"""
import argparse
from contextlib import contextmanager
import json
from pathlib import Path
import re
import select
import shlex
import subprocess
import sys
import tempfile

from setup import invoke


def worker(root, port, pin):
    def call(*args, **options):
        return invoke(root / "worker", [*args, "--profile", "lab"], **options)

    plan = call("setup", "plan", "--role", "worker", "--set",
                f"worker.broker=http://127.0.0.1:{port}")
    if plan["approval_required"]:
        call("approve", "--plan", "-", stdin=plan)
    assert call("setup", "apply", "--plan", "-", stdin=plan)["intake"] == "off"
    proof = root / "proof.json"
    pending = call("device", "enroll", "--owner", "github:alice@lab.example",
                   "--broker-key", pin, "--out", proof)
    assert pending["state"] == "pending" and pending["intake"] == "off"
    contents = proof.read_text()
    assert "secret" not in contents
    print(json.dumps({"proof": contents, "pending": pending}), flush=True)
    while select.select([sys.stdin], [], [], 60)[0]:
        request = sys.stdin.readline()
        if not request:
            return
        if request != "sync\n":
            raise ValueError("Only device sync is supported")
        report = call("device", "sync")
        assert report["intake"] == "off" and report["owner"] == "github:alice@lab.example"
        print(json.dumps(report), flush=True)
    raise TimeoutError("No command from test controller")


@contextmanager
def peer(host, checkout, root, port, pin):
    endpoint = f"127.0.0.1:{port}"
    command = ["ssh", "-T", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes",
               "-o", "ConnectTimeout=10", "-o", "ExitOnForwardFailure=yes",
               "-R", f"{endpoint}:{endpoint}", host,
               f"cd {shlex.quote(checkout)} && exec python3 -B scripts/paired.py --worker "
               f"{port} {shlex.quote(pin)}"]
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        def receive():
            if not select.select([proc.stdout], [], [], 35)[0]:
                raise TimeoutError("Worker did not respond")
            line = proc.stdout.readline(65537)
            if not line.endswith(b"\n") or len(line) > 65536:
                raise ValueError("Missing or oversized worker response")
            return json.loads(line)

        def sync():
            proc.stdin.write(b"sync\n")
            proc.stdin.flush()
            return receive()

        try:
            data = receive()
            proof = root / "remote.json"
            proof.write_text(data["proof"])
            yield (proof, data["pending"]), sync
        finally:
            proc.stdin.close()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise
        assert proc.returncode == 0


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("host")
    parser.add_argument("checkout")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp).resolve()
        if args.worker:
            port = int(args.host)
            if not 1024 <= port <= 65535:
                parser.error("Expected an unprivileged port")
            worker(base, port, args.checkout)
        else:
            from devices import exercise
            if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*", args.host):
                parser.error("Use a trusted SSH host alias")
            if not Path(args.checkout).is_absolute():
                parser.error("Supply the absolute checkout path")
            exercise(base, remote=lambda port, pin: peer(args.host, args.checkout, base, port, pin))
            print("Two devices, selective stop, reconnection, replay and all-device stop passed.")
