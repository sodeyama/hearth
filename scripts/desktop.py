"""Build and test the Apple silicon desktop client from a source checkout."""

import argparse
import json
import os
from pathlib import Path
import platform
import plistlib
import shutil
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "desktop"
TARGET = ROOT / os.environ.get("CARGO_TARGET_DIR", "target")
DEST = TARGET / "desktop"
LOCAL_NETWORK = {
    "NSBonjourServices": ["_hearth-invite._tcp"],
    "NSLocalNetworkUsageDescription": (
        "Find or show temporary Hearth invitation codes on the local network when you choose. "
        "Other devices may see this Mac’s host name and network address."
    ),
}


def run(*args):
    subprocess.run(args, cwd=ROOT, check=True)


def binaries():
    if path := os.environ.get("HEARTH_BIN_DIR"):
        return Path(path).resolve()
    run("cargo", "build", "--locked", "--bins")
    return TARGET / "debug"


def compile_swift(output, *folders):
    files = [p for folder in folders for p in sorted((SOURCE / folder).glob("*.swift"))]
    with tempfile.TemporaryDirectory(prefix="strings-", dir=DEST) as strings:
        run("xcrun", "--sdk", "macosx", "swiftc", "-parse-as-library", "-swift-version", "6", "-j", "3",
            "-target", "arm64-apple-macos14.0", "-warnings-as-errors", "-emit-localized-strings",
            "-emit-localized-strings-path", strings, *files, "-o", output)
        check_language(Path(strings), output.parents[1] / "Resources/ja.lproj/Localizable.strings")


def check_language(strings, table):
    values = json.loads(subprocess.check_output(["plutil", "-convert", "json", "-o", "-", table]))
    keys = {entry["key"] for path in strings.glob("*.stringsdata")
            for entry in json.loads(path.read_bytes())["tables"].get("Localizable", [])}
    if not {"This Mac", "Experiments", "Network"}.issubset(keys):
        raise SystemExit("Swift did not emit the expected localization table.")
    missing = sorted(key for key in keys if not values.get(key, "").strip())
    if missing:
        raise SystemExit(f"Missing Japanese labels: {missing}")


def resources(contents):
    for table in (SOURCE / "Resources").glob("*.lproj/*.strings"):
        run("plutil", "-lint", table)
        folder = contents / "Resources" / table.parent.name
        folder.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(table, folder / table.name)


def check(tools, options, rust_env):
    with tempfile.TemporaryDirectory(prefix="check-", dir=DEST) as temporary:
        root = Path(temporary)
        contents = root / "DesktopTests.app/Contents"
        binary = contents / "MacOS/DesktopTests"
        binary.parent.mkdir(parents=True)
        info = dict(CFBundleExecutable="DesktopTests", CFBundlePackageType="APPL",
                    CFBundleDevelopmentRegion="ja", CFBundleIdentifier="org.hearth-compute.TrialTests",
                    **LOCAL_NETWORK)
        (contents / "Info.plist").write_bytes(plistlib.dumps(info))
        resources(contents)
        compile_swift(binary, "Core", "Views", "Tests")
        home = root / "test home"
        home.mkdir(mode=0o700)
        if options.screenshots:
            folder = options.screenshots.resolve()
            folder.mkdir(mode=0o700)
            os.environ["HEARTH_TRIAL_VIEWS"] = rust_env["HEARTH_TRIAL_VIEWS"] = str(folder)
        run(binary, tools / "hearth", home)
        if options.screenshots:
            run(binary, tools / "hearth", home, "controls")
            if not (folder / "locked.png").is_file():
                raise SystemExit("Menu stop was not confirmed.")
        if options.integration or options.screenshots:
            env = dict(rust_env, HEARTH_BIN_DIR=str(tools), HEARTH_DESKTOP_CHECKS=str(binary))
            case = "setup::reservations::tests::pilot::capacity::private_capacity_cli_and_terminal_agree_after_a_withdrawal"
            result = subprocess.run(["cargo", "test", "--locked", "-p", "hearth-cli", "--lib", case,
                                     "--", "--exact", "--ignored", "--nocapture"], cwd=ROOT, env=env,
                                    stdout=subprocess.PIPE, text=True, timeout=600)
            print(result.stdout, end="")
            result.check_returncode()
            if "1 passed" not in result.stdout or result.stdout.count("Desktop verified") != 5:
                raise SystemExit("Private directory checks did not complete.")
            trial = root / "private-job"
            enrollment = root / "private-enrollment"
            enrollment.mkdir(mode=0o700)
            subprocess.run([sys.executable, "-B", ROOT / "scripts/desktop_membership.py",
                            enrollment, binary], cwd=ROOT, env=env, check=True, timeout=180)
            trial.mkdir(mode=0o700)
            subprocess.run([sys.executable, "-B", ROOT / "scripts/desktop_trial.py",
                            trial, binary], cwd=ROOT, env=env, check=True, timeout=240)
        if options.screenshots:
            expected = ("menu locked host setup editor estimate roster owner free busy submitted ready settled "
                        "offline invitation nearby denied limits membership approve decline")
            if {p.stem for p in folder.glob("*.png")} != set(expected.split()):
                raise SystemExit("Missing trial screenshots")


def build(tools):
    bundle = DEST / "Hearth.app"
    identifier = "org.hearth-compute.DesktopTrial"
    with tempfile.TemporaryDirectory(prefix="build-", dir=DEST) as temporary:
        staged = Path(temporary) / "Hearth.app"
        contents = staged / "Contents"
        (contents / "MacOS").mkdir(parents=True)
        (contents / "Helpers").mkdir()
        info = dict(CFBundleExecutable="Hearth", CFBundleIdentifier=identifier,
                    CFBundleName="Hearth", CFBundleShortVersionString="0.1.0",
                    CFBundleVersion="1", CFBundlePackageType="APPL",
                    CFBundleDevelopmentRegion="en", NSPrincipalClass="NSApplication",
                    LSMinimumSystemVersion="14.0", NSHighResolutionCapable=True, **LOCAL_NETWORK)
        (contents / "Info.plist").write_bytes(plistlib.dumps(info))
        resources(contents)
        compile_swift(contents / "MacOS" / "Hearth", "Core", "Views", "App")
        for name in ("hearth", "hearthd"):
            helper = contents / "Helpers" / name
            shutil.copy2(tools / name, helper)
            run("xcrun", "lipo", helper, "-verify_arch", "arm64")
            run("codesign", "--force", "--sign", "-", "--timestamp=none", helper)
        run("codesign", "--sign", "-", "--timestamp=none", staged)
        run("codesign", "--verify", "--deep", "--strict", staged)
        if bundle.exists():
            previous = plistlib.loads((bundle / "Contents/Info.plist").read_bytes())
            if bundle.is_symlink() or previous.get("CFBundleIdentifier") != identifier:
                raise SystemExit("Unexpected bundle at the build destination.")
            bundle.rename(Path(temporary) / "previous.app")
        staged.rename(bundle)
    print(bundle)


def main():
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        raise SystemExit("Hearth Desktop requires an Apple silicon Mac.")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="only run the local checks")
    parser.add_argument("--integration", action="store_true", help="also test a private loopback Guild")
    parser.add_argument("--screenshots", type=Path, metavar="NEW_DIR",
                        help="also render the Japanese test views in a new private directory")
    options = parser.parse_args()
    DEST.mkdir(exist_ok=True, parents=True)
    tools = binaries()
    os.environ.pop("HEARTH_TRIAL_VIEWS", None)
    rust_env = os.environ.copy()
    xcode = Path("/Applications/Xcode.app/Contents/Developer")
    if not os.environ.get("DEVELOPER_DIR") and xcode.is_dir():
        selected = subprocess.check_output(["xcode-select", "-p"], text=True).strip()
        if selected.endswith("/CommandLineTools"):
            os.environ["DEVELOPER_DIR"] = str(xcode)
    os.environ.pop("SDKROOT", None)
    check(tools, options, rust_env)
    if not options.check:
        build(tools)


if __name__ == "__main__":
    main()
