# Release the Apple silicon commands

The [package builder](../scripts/package-macos.py) produces one archive for
both commands. The [Homebrew formula](../Formula/hearth.rb) pins that exact
archive. Building or testing a package does not publish it.

## Prepare the candidate

1. Update the workspace version and lockfile together. Check the version
   printed by each command. Run the [contributor checks](../CONTRIBUTING.md).
2. Use an Apple silicon Mac, the Rust version from [CI](../.github/workflows/ci.yml),
   the rustup `rust-docs` component for the standard library notices, and
   Python 3.10 or newer. Build from the reviewed sources in a clean checkout.
3. Use a fresh target directory. Keep the two files in `dist` together.
   The build checks the architecture, code signature, linked libraries and
   version of each binary. Review the included examples and license files.

```sh
export CARGO_TARGET_DIR="$(mktemp -d)"
nice -n 12 python3 scripts/package-macos.py
cd "$CARGO_TARGET_DIR/dist"
shasum -a 256 -c SHA256SUMS
tar -tzf hearth-*-aarch64-apple-darwin.tar.gz
tar -xzf hearth-*-aarch64-apple-darwin.tar.gz
```

## Test the archive

From the repository root, point the tests at the **extracted** binaries.
The smoke test uses a temporary local Guild and placeholder output.

```sh
export HEARTH_BIN_DIR="$(find "$CARGO_TARGET_DIR/dist" -type d -name 'hearth-*-aarch64-apple-darwin')"
"$HEARTH_BIN_DIR/hearth" --version
"$HEARTH_BIN_DIR/hearthd" --version
scripts/smoke.sh
python3 scripts/terminal.py
```

Update the formula URL, version and SHA-256 from the candidate. Check that
its tests use only the packaged commands and examples. Update the version
in the installation guide. If the build inputs change during review, rebuild,
retest and update the digest before merging. Compiler and SDK differences
can change the bytes even at the same source revision.

## Publish

After approval and successful CI, confirm that the merge contains the
reviewed tree. Target the merge commit with the matching version tag.
Attach the tested archive and `SHA256SUMS` to a draft GitHub release.
Check the files and the scope of the release notes, including the signing
status. Publish, download both files again, and compare the checksum
with the value in the tagged formula. Test [installation](installation.md)
from outside the checkout. Keep private test reports out of release assets.
