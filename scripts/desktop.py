"""Build and test the Apple silicon desktop client from a source checkout."""

import argparse
import os
from pathlib import Path
import platform
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "desktop"
TARGET = ROOT / os.environ.get("CARGO_TARGET_DIR", "target")
DEST = TARGET / "desktop"


def run(*args):
    subprocess.run(args, cwd=ROOT, check=True)


def binaries():
    if path := os.environ.get("HEARTH_BIN_DIR"):
        return Path(path).resolve()
    run("cargo", "build", "--locked", "--bins")
    return TARGET / "debug"


def compile_swift(output, *folders):
    files = [p for folder in folders for p in sorted((SOURCE / folder).glob("*.swift"))]
    run("xcrun", "swiftc", "-parse-as-library", "-swift-version", "6", "-j", "3",
        "-target", "arm64-apple-macos14.0", "-warnings-as-errors", *files, "-o", output)


def check(tools):
    with tempfile.TemporaryDirectory(prefix="check-", dir=DEST) as temporary:
        root = Path(temporary)
        binary = root / "DesktopTests"
        compile_swift(binary, "Core", "Tests")
        home = root / "test home"
        home.mkdir(mode=0o700)
        run(binary, tools / "hearth", home)


def main():
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        raise SystemExit("Hearth Desktop requires an Apple silicon Mac.")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", required=True)
    parser.parse_args()
    DEST.mkdir(exist_ok=True, parents=True)
    check(binaries())


if __name__ == "__main__":
    main()
