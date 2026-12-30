"""Read a complete dry run through the desktop and the command line."""

import json
from pathlib import Path
import subprocess
import sys
import time

from setup import invoke
from terminal import BINARY, child, run, unused_port


def exercise(work, binary):
    daemon = BINARY.with_name("hearthd")
    port = unused_port()
    broker = f"http://127.0.0.1:{port}"
    config = work / "guild.toml"
    example = Path("examples/guild.toml").read_text()
    config.write_text(example.replace(":7717", f":{port}").replace(
        "check_publications = true", "check_publications = false"))
    assert "check_publications = false" in config.read_text()
    worker = Path("examples/worker.toml").read_text().replace(":7717", f":{port}")
    for member in ("alice", "bob", "carol"):
        folder = work / member
        folder.mkdir(mode=0o700)
        public = run(BINARY, "keygen", "--handle", f"github:{member}", "--guild",
                     "guild.tokyo-oss-lab.example", "--out", folder / "worker.key", env={})
        run(daemon, "member", "add", "--config", config, f"github:{member}", public, env={})
        (folder / "worker.toml").write_text(worker)

    profile = ["--profile", "lab"]
    home = work / ".hearth"
    plan = invoke(home, ["setup", "plan", *profile, "--role", "console", "--set",
                         f"console.broker={broker}", "--set", f"console.identity={work}/alice/worker.key"])
    if plan["approval_required"]:
        invoke(home, ["approve", "--plan", "-", *profile], stdin=plan)
    invoke(home, ["setup", "apply", *profile, "--plan", "-"], stdin=plan)
    env = {"HEARTH_IDENTITY": str(work / "alice/worker.key"), "HEARTH_BROKER": broker}
    manifest = work / "job.toml"
    manifest.write_text(Path("examples/dry-run.hearth.toml").read_text().replace(
        "github:sodeyama", "github:alice"))

    def check(stage):
        subprocess.run([binary, BINARY, work, stage], check=True, timeout=25)

    with child(daemon, "broker", "--config", config, env={}) as server:
        for _ in range(60):
            try:
                run(BINARY, "balance", env=env)
                break
            except subprocess.CalledProcessError:
                time.sleep(0.1)
        assert server.poll() is None
        job = run(BINARY, "submit", manifest, env=env).split()[0]
        check("submitted")
        for name in ("bob", "carol"):
            subprocess.run([daemon, "worker", "--drain", "--config", work / name / "worker.toml"],
                           env={}, check=True, capture_output=True, timeout=60)
        for _ in range(30):
            data = json.loads(run(BINARY, "status", job, "--json", env=env))["job"]
            if data["artifact_ready"]:
                break
            time.sleep(1)
        assert data["shards"]["verified"] == data["shards"]["audited"] == 4 and data["artifact_ready"]
        check("ready")
        output = work / "artifact.jsonl"
        run(BINARY, "fetch", job, "--out", output, env=env)
        assert len(output.read_bytes().splitlines()) == 1319
        desktop_file = work / "selected result.jsonl"
        assert desktop_file.read_bytes() == output.read_bytes()
        assert desktop_file.stat().st_mode & 0o077 == 0 and not list(work.glob(".hearth-*"))
        run(BINARY, "publish", job, "--file", output, "--revision", "0" * 40, env=env)
        run(daemon, "publication", "confirm", "--config", config, job, env={})
        check("settled")
        assert desktop_file.read_bytes() == output.read_bytes()
    check("offline")


if __name__ == "__main__":
    exercise(Path(sys.argv[1]), Path(sys.argv[2]))
