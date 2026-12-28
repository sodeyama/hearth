"""Exercise a worker login entry in a disposable home with a live user manager."""
import plistlib
import shlex
import sys
import tempfile
import time
from pathlib import Path

from setup import HEARTH, invoke
from terminal import child


def entry(home, store):
    label = "io.github.sodeyama.hearth.worker.*"
    if sys.platform == "darwin":
        file, = (home / "Library/LaunchAgents").glob(label + ".plist")
        data = plistlib.loads(file.read_bytes())
        assert data["EnvironmentVariables"] == {"HEARTH_HOME": str(store)}
        assert data["RunAtLoad"] is True and data["Umask"] == 0o077
        args = data["ProgramArguments"]
        files = [file]
    else:
        directory = home / ".config/systemd/user"
        file, = directory.glob(label + ".service")
        link = directory / "default.target.wants" / file.name
        assert link.is_symlink() and link.readlink() == file
        lines = file.read_text().splitlines()
        assert f'Environment="HEARTH_HOME={store}"' in lines and "UMask=0077" in lines
        command, = [line for line in lines if line.startswith("ExecStart=")]
        args = shlex.split(command.split("=", 1)[1])
        files = [file, link]
    assert not file.is_symlink() and file.stat().st_mode & 0o777 == 0o600
    assert args == [str(HEARTH.resolve()), "service", "run", "--role", "worker",
                    "--profile", "trial", "--if-revision", "1", "--login-entry",
                    file.stem.split(".")[-1]]
    return args, files


def exercise(home):
    store = home / "state"
    env = {"HOME": str(home)}

    def call(*args, **options):
        return invoke(store, [*args, "--profile", "trial"], env=env, **options)

    def apply(group, *args):
        plan = call(group, "plan", "--role", "worker", *args)
        if plan["approval_required"]:
            call("approve", "--plan", "-", stdin=plan)
        call(group, "apply", "--plan", "-", stdin=plan)

    def status():
        return call("service", "status", "--role", "worker")

    apply("setup", "--set", "worker.autostart=true")
    apply("service", "--action", "install")
    apply("service", "--action", "enable")
    args, files = entry(home, store)
    assert status()["registration"]["login_registered"]
    assert status()["running"] is None
    env["HEARTH_HOME"] = str(store)
    with child(*args, env=env) as worker:
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            state = status()
            if state["running"] is True:
                break
            assert worker.poll() is None
            time.sleep(0.1)
        assert state["running"] is True and state["intake"] == "off"
        call("service", "stop", "--role", "worker", "--instance", state["instance"])
        assert worker.wait(timeout=15) == 0
    apply("service", "--action", "disable")
    assert not status()["registration"]["login_registered"]
    assert all(not path.exists() and not path.is_symlink() for path in files)
    with child(*args, env=env) as stale:
        assert stale.wait(timeout=15) == 3
    assert status()["running"] is False
    apply("service", "--action", "remove")
    assert not status()["registration"]["installed"]
    print("Isolated login, closed intake, shutdown and stale entry rejection passed.")


if __name__ == "__main__":
    if not __debug__ or sys.platform not in ("linux", "darwin"):
        raise SystemExit("Run with assertions on Linux or macOS.")
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(tmp).resolve())
