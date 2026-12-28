"""Build the Apple silicon release archive and its SHA-256 file."""

import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import tarfile


ROOT = Path(__file__).resolve().parents[1]
TARGET = "aarch64-apple-darwin"
COMMANDS = ("hearth", "hearthd")
EXAMPLES = ("guild.toml", "worker.toml", "worker-mlx.toml", "dry-run.hearth.toml",
            "gsm-hard-small.hearth.toml", "gsm-hard-rlvr.hearth.toml")


def output(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True).strip()


def dependency_notices(packages):
    parts = ["Notices for the locked Rust dependencies on Apple silicon.\n"]
    for package in sorted(packages, key=lambda p: (p["name"], p["version"])):
        if not package["source"]:
            continue
        root = Path(package["manifest_path"]).parent
        names = ("LICENSE", "LICENCE", "UNLICENSE", "NOTICE", "COPYRIGHT", "COPYING")
        files = sorted(path for path in root.rglob("*")
                       if path.name.upper().startswith(names) and path.is_file())
        label = f"{package['name']} {package['version']}"
        if not files:
            raise SystemExit(f"Review license files for {label}")
        parts.append(f"\n{'=' * 72}\n{label}  ({package['license']})\n")
        for path in files:
            if path.is_symlink() or not path.resolve().is_relative_to(root.resolve()):
                raise SystemExit(f"Unexpected license path for {label}")
            parts.append(f"\n--- {path.relative_to(root)} ---\n{path.read_text('utf-8')}\n")
    return "".join(parts).encode()


def build(target_dir, version):
    env = os.environ.copy()
    env["CARGO_PROFILE_RELEASE_STRIP"] = "symbols"
    remap = [(Path.home(), "/home/build"), (ROOT, "/src"), (target_dir, "/build")]
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(
        f"--remap-path-prefix={src}={dest}" for src, dest in remap
    )
    env["CFLAGS"] = env["CXXFLAGS"] = " ".join(
        f"-ffile-prefix-map={src}={dest}" for src, dest in remap
    )
    subprocess.run(["cargo", "build", "--locked", "--release", "--target", TARGET,
                    "--bin", "hearth", "--bin", "hearthd", "--jobs", "3"],
                   cwd=ROOT, env=env, check=True)
    binaries = {}
    for name in COMMANDS:
        path = target_dir / TARGET / "release" / name
        if output("lipo", "-archs", path) != "arm64":
            raise SystemExit(f"Unexpected architecture for {name}")
        subprocess.run(["codesign", "--verify", "--strict", path], check=True)
        for line in output("otool", "-L", path).splitlines()[1:]:
            if not line.strip().startswith(("/usr/lib/", "/System/Library/")):
                raise SystemExit(f"Non-system library in {name}: {line}")
        if output(path, "--version") != f"{name} {version}":
            raise SystemExit(f"Unexpected version for {name}")
        binaries[name] = path.read_bytes()
    return binaries


def archive(directory, stem, files):
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / f"{stem}.tar.gz"
    with path.open("xb") as raw, gzip.GzipFile(filename="", fileobj=raw, mode="wb", mtime=0) as gz:
        with tarfile.open(fileobj=gz, mode="w", format=tarfile.USTAR_FORMAT) as tar:
            for name, data in sorted(files.items()):
                member = tarfile.TarInfo(f"{stem}/{name}")
                member.mode = 0o755 if name in COMMANDS else 0o644
                member.size = len(data)
                tar.addfile(member, io.BytesIO(data))
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    with directory.joinpath("SHA256SUMS").open("x") as sums:
        sums.write(f"{digest}  {path.name}\n")
    print(f"{path}\n{digest}")


def main():
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        raise SystemExit("Run this on an Apple silicon Mac.")
    meta = json.loads(output("cargo", "metadata", "--format-version", "1", "--locked",
                             "--filter-platform", TARGET))
    target_dir = Path(meta["target_directory"])
    versions = {p["version"] for p in meta["packages"] if p["id"] in meta["workspace_members"]}
    if len(versions) != 1 or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version := versions.pop()):
        raise SystemExit("Expected one stable version for all workspace members.")
    files = build(target_dir, version)
    files["LICENSE"] = (ROOT / "LICENSE").read_bytes()
    files["THIRD-PARTY.txt"] = dependency_notices(meta["packages"])
    rust_docs = Path(output("rustc", "--print", "sysroot")) / "share/doc/rust"
    files["COPYRIGHT-library.html"] = (rust_docs / "COPYRIGHT-library.html").read_bytes()
    for name in EXAMPLES:
        files[f"examples/{name}"] = (ROOT / "examples" / name).read_bytes()
    for name, data in files.items():
        if any(root in data for root in (b"/Users/", b"/private/tmp/", b"/var/folders/")):
            raise SystemExit(f"Review build paths in {name}")
    archive(target_dir / "dist", f"hearth-{version}-{TARGET}", files)


if __name__ == "__main__":
    main()
