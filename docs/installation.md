# Install Hearth

Choose one installation method so your shell always finds the intended
version of both commands. `hearth` is the member client. `hearthd` runs a
broker or worker only when you start one.

## Apple silicon with Homebrew

The [formula](../Formula/hearth.rb) lives in the Hearth repository.
Use the explicit URL when adding the tap, then install the fully
qualified formula. [Homebrew tap documentation](https://docs.brew.sh/Taps).

```sh
brew tap sodeyama/hearth https://github.com/sodeyama/hearth.git
brew install sodeyama/hearth/hearth
hearth --version
hearthd --version
```

The formula verifies the archive against a pinned SHA-256. You can
inspect the installed examples without starting a service.

```sh
examples="$(brew --prefix sodeyama/hearth/hearth)/share/hearth/examples"
hearth validate "$examples/dry-run.hearth.toml"
```

For an upgrade, run `brew update` and `brew upgrade sodeyama/hearth/hearth`.
To remove the commands, run `brew uninstall sodeyama/hearth/hearth`.

## Verify an Apple silicon archive

The [v0.1.0 release](https://github.com/sodeyama/hearth/releases/tag/v0.1.0)
contains an arm64 archive and `SHA256SUMS`. The executables have ad hoc
signatures, without Developer ID signing or Apple notarization. If macOS
blocks one, keep its security checks enabled and use the source build.

Run this in a fresh directory. Compare the digest with the value pinned
in the [versioned formula](https://github.com/sodeyama/hearth/blob/v0.1.0/Formula/hearth.rb)
before extracting.

```sh
base=https://github.com/sodeyama/hearth/releases/download/v0.1.0
name=hearth-0.1.0-aarch64-apple-darwin
curl -fLO "$base/$name.tar.gz" &&
  curl -fLO "$base/SHA256SUMS" &&
  shasum -a 256 -c SHA256SUMS
```

After a successful check, try the commands in place.

```sh
tar -xzf "$name.tar.gz"
cd "$name"
./hearth --version
./hearthd --version
./hearth validate examples/dry-run.hearth.toml
```

## Build from source

On macOS or Linux, use Rust 1.88 or newer, Git, a C toolchain and CMake.
On macOS, install the Xcode Command Line Tools. With Rust installed via
rustup, the default [Cargo install directory](https://doc.rust-lang.org/cargo/commands/cargo-install.html)
is `$HOME/.cargo/bin`. Make sure it is on your PATH.

```sh
cargo install --locked --git https://github.com/sodeyama/hearth.git --tag v0.1.0 hearth-cli hearth-daemon
```

Or, from a checkout, install the workspace packages individually. If
you only need the member client, run the first command.

```sh
cargo install --locked --path crates/hearth-cli
cargo install --locked --path crates/hearth-daemon
```

To remove both packages, run `cargo uninstall hearth-cli hearth-daemon`.
Removing commands leaves your identity, databases and worker caches in
their original locations. Back them up before moving or upgrading a Guild.

For a Linux controller or a worker without a display, follow the
[headless setup guide](headless.md). It covers separate installation
prefixes, service registration, recovery and a GPU-free rehearsal.

## Check the installation

From a directory outside the checkout, run the following commands.

```sh
command -v hearth
command -v hearthd
hearth --version
hearthd --version
hearth
```

In an interactive terminal, `hearth` opens the live dashboard. If it
cannot find an identity, it shows setup. Press **q** to exit. If you see
an older version, use `type -a hearth hearthd` to check PATH order.
See [join a Guild](../README.md#run-a-guild) or [try a demo](terminal.md#try-it-without-a-key).
