"""Exercise two owned, isolated fixed writers over an existing trusted SSH link.

Run on Apple silicon. Supply the two hearth-cli library test executables
from the same checkout revision, and the two existing worker data roots.
Dedicate both test environments to this run. No normal intake is enabled.
Use only throwaway owner data and locally verified, preinstalled weights.
"""

import argparse
import asyncio
import json
import os
from pathlib import Path, PurePosixPath
import re
import shlex
import time


PREFIX = b"HEARTH-PAIR "
LIMIT = 2 << 20
TEST = "setup::reservations::tests::pilot::gate::mlx::pair::"
OPTIONS = ["--exact", "--ignored", "--test-threads=1", "--nocapture"]


def absolute(value):
    path = PurePosixPath(value)
    if not path.is_absolute() or ".." in path.parts or not re.fullmatch(
        r"/[a-zA-Z0-9_.+/-]+", value
    ):
        raise argparse.ArgumentTypeError("Expected an absolute POSIX path")
    return value


def executable(value):
    path = PurePosixPath(absolute(value))
    if not re.fullmatch(r"hearth_cli-[0-9a-f]{16}", path.name):
        raise argparse.ArgumentTypeError("Expected a hearth-cli library test executable")
    return value


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", help="Trusted SSH alias of the NVIDIA host")
    parser.add_argument("--local-test", type=executable, required=True)
    parser.add_argument("--remote-test", type=executable, required=True)
    parser.add_argument("--local-data", type=absolute, required=True)
    parser.add_argument("--remote-data", type=absolute, required=True)
    parser.add_argument("--socket", type=absolute, default="/var/run/docker.sock")
    parser.add_argument("--case", choices=("normal", "late", "invalid", "missing"),
                        default="normal", help="Run the full task or check one rejected return")
    parser.add_argument("--until", type=int, required=True,
                        help="End of the dedicated window (Unix seconds)")
    args = parser.parse_args()
    if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*", args.host):
        parser.error("Use a trusted SSH host alias")
    if not Path(args.local_test).is_file() or not Path(args.local_data).is_dir():
        parser.error("Local test executable or worker data missing")
    if args.until <= time.time() + 300:
        parser.error("Reserve more than five minutes for this check")
    return args


def command(args):
    launch = [
        "nice", "-n", "12", "env", "HEARTH_TEST_PAIR=private-stdio",
        "HEARTH_PAIR_CASE=" + args.case, "HEARTH_WORKER_DATA=" + args.remote_data,
        "HEARTH_TEST_DOCKER_SOCKET=" + args.socket,
        args.remote_test, TEST + "writer::paired_fixed_writer", *OPTIONS,
    ]
    return [
        "ssh", "-T", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes",
        "-o", "ForwardAgent=no", "-o", "ClearAllForwardings=yes",
        "-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=15",
        "-o", "ServerAliveCountMax=2", args.host, "umask 077 && exec " + shlex.join(launch),
    ]


async def pipe(source, sink, frames):
    passed = False
    count = 0
    try:
        while True:
            line = await asyncio.wait_for(source.stdout.readline(), 85)
            if not line:
                break
            if line.startswith(PREFIX):
                body = line[len(PREFIX):]
                if not body.endswith(b"\n") or len(body) > LIMIT + 1:
                    raise ValueError("Malformed or oversized test message")
                json.loads(body)
                sink.stdin.write(body)
                await asyncio.wait_for(sink.stdin.drain(), 5)
                count += 1
            elif line.startswith(b"test result: ok. 1 passed; 0 failed;"):
                passed = True
    finally:
        sink.stdin.close()
    if not passed or count != frames:
        raise RuntimeError("Expected one complete paired test at each end")
    return count


async def launch(command_line, env):
    return await asyncio.create_subprocess_exec(
        *command_line, env=env, stdin=asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE, limit=LIMIT + 128
    )


async def close(proc):
    proc.stdin.close()
    try:
        await asyncio.wait_for(proc.wait(), 15)
    except asyncio.TimeoutError:
        if proc.returncode is None:
            proc.kill()
        await proc.wait()


async def run(args):
    env = {k: os.environ[k] for k in ("HOME", "PATH", "LANG", "TMPDIR", "USER")
           if k in os.environ}
    ssh_env = env.copy()
    if "SSH_AUTH_SOCK" in os.environ:
        ssh_env["SSH_AUTH_SOCK"] = os.environ["SSH_AUTH_SOCK"]
    remote = await launch(command(args), ssh_env)
    try:
        home = await launch(
            ["nice", "-n", "12", args.local_test,
             TEST + "controller::paired_owner_controller", *OPTIONS],
            dict(env, HEARTH_TEST_PAIR="private-stdio", HEARTH_PAIR_CASE=args.case,
                 HEARTH_WORKER_DATA=args.local_data)
        )
        try:
            frames = 16 if args.case == "normal" else 8
            await asyncio.wait_for(asyncio.gather(
                pipe(home, remote, frames), pipe(remote, home, frames), home.wait(), remote.wait()
            ), 230)
            if home.returncode or remote.returncode:
                raise RuntimeError("One or both paired tests failed")
        finally:
            await close(home)
    finally:
        await close(remote)
    if args.case == "normal":
        print("Four unique receipts waiting for audit, one surrender, no outstanding holds.")
    else:
        print(f"{args.case} case returned without a receipt or an outstanding hold.")


if __name__ == "__main__":
    os.umask(0o077)
    asyncio.run(run(arguments()))
