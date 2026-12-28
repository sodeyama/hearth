"""Install both commands in a disposable prefix and exercise them outside Cargo."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from terminal import unused_port


ROOT = Path(__file__).resolve().parents[1]
PACKAGES = ("hearth-cli", "hearth-daemon")


def create_headless_profiles(read):
    runtime = next(row for row in read("config", "schema")["runtimes"]
                   if row["runner"] == "vllm")
    for role, setting in (
        ("controller", "controller.domain=lab.example"),
        ("worker", "worker.runtimes=" + json.dumps([runtime])),
    ):
        profile = ("--profile", "only-" + role)
        plan = read("setup", "plan", *profile, "--role", role, "--set", setting)
        if plan["approval_required"]:
            read("approve", *profile, "--plan", "-", document=plan)
        applied = read("setup", "apply", *profile, "--plan", "-", document=plan)
        assert applied["intake"] == "off"


def check_headless_profiles(read):
    for role in ("controller", "worker"):
        profile = ("--profile", "only-" + role)
        report = read("doctor", *profile)
        assert report["network_checked"] is False
        check, = report["checks"]
        assert check["role"] == role
        assert read("service", "status", *profile, "--role", role)["running"] is None
        if role == "controller":
            assert check["gpu_required"] is False and check["state"] == "configured"
        else:
            assert check["intake"] == "off"
            runner, = check["runtimes"]
            assert runner["runner"] == "vllm"
            assert runner["platform_eligible"] == (sys.platform == "linux")
            assert runner["installed"] is None and runner["gpu_verified"] is False
            assert ("unsupported_runtime" in check["blocked_by"]) == (sys.platform != "linux")


def exercise(work, profile):
    prefix = work / "prefix"
    binaries = prefix / "bin"
    state = work / "state"
    build = {k: v for k, v in os.environ.items() if not k.startswith("HEARTH_")}
    build.setdefault("CARGO_TARGET_DIR", str(ROOT / "target"))
    runtime = {
        "HEARTH_HOME": str(state), "HOME": str(work), "HEARTH_BIN_DIR": str(binaries),
        "PATH": os.pathsep.join([str(binaries), os.defpath]),
        "HEARTH_SMOKE_PORT": str(unused_port()),
    }

    def cargo(*args):
        subprocess.run(["cargo", *args], cwd=ROOT, env=build, stdin=subprocess.DEVNULL, check=True)

    def install():
        for package in PACKAGES:
            cargo("install", "--locked", "--profile", profile, "--jobs", "3", "--root", prefix,
                  "--path", ROOT / "crates" / package)
        for name in ("hearth", "hearthd"):
            file = binaries / name
            assert file.is_file() and not file.is_symlink()
            assert shutil.which(name, path=runtime["PATH"]) == str(file)

    def command(*args, document=None):
        output = subprocess.run(
            args, cwd=work, env=runtime, text=True, check=True, capture_output=True,
            input=json.dumps(document) if document is not None else None,
            stdin=subprocess.DEVNULL if document is None else None, timeout=20,
        )
        assert not output.stderr
        return output.stdout

    def read(*args, document=None):
        result = json.loads(command("hearth", *args, "--json", document=document))
        assert result["version"] == 1 and result["ok"] is True
        return result["data"]

    install()
    reference = read("-h")
    assert not state.exists()
    for name in ("hearth", "hearthd"):
        assert command(name, "--version").strip() == f"{name} {reference['release']}"
    assert {"hearth setup apply", "hearth device sync", "hearth display read",
            "hearth sharing stop", "hearthd broker"} <= {c["path"] for c in reference["commands"]}
    assert reference["capabilities"]["managed_intake"] is False
    plan = read("setup", "plan", "--profile", "kept", "--role", "worker")
    result = read("setup", "apply", "--profile", "kept", "--plan", "-", document=plan)
    assert result["revision"] == 1 and result["intake"] == "off"
    create_headless_profiles(read)
    check_headless_profiles(read)
    original = read("setup", "status", "--profile", "kept")
    assert original["intake"] == "off"
    for script in ("setup.py", "service.py", "devices.py", "solo.py", "terminal.py"):
        subprocess.run([sys.executable, "-B", ROOT / "scripts" / script], cwd=ROOT, env=runtime,
                       stdin=subprocess.DEVNULL, check=True, timeout=240)
    subprocess.run([ROOT / "scripts/smoke.sh"], cwd=ROOT, env=runtime, check=True,
                   stdin=subprocess.DEVNULL, timeout=150)
    cargo("uninstall", "--root", prefix, *PACKAGES)
    assert all(not (binaries / name).exists() for name in ("hearth", "hearthd"))
    assert (state / "profiles-v1/settings.db").is_file()
    install()
    check_headless_profiles(read)
    restored = read("setup", "status", "--profile", "kept")
    for key in ("revision", "roles", "intake"):
        assert original[key] == restored[key]
    assert read("service", "status", "--profile", "kept", "--role", "worker")["running"] is None
    cargo("uninstall", "--root", prefix, *PACKAGES)
    print("Temporary install, command discovery, smoke, removal and profile recovery passed.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--debug", action="store_true", help="Reuse the development build in CI.")
    args = parser.parse_args()
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    target.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="hearth-install-", dir=target) as tmp:
        exercise(Path(tmp).resolve(), "dev" if args.debug else "release")
