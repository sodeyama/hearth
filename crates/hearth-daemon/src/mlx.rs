//! The runtime for Apple silicon: `mlx-lm` in a sandbox (RFC-0003 §5).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use hearth_core::SigningPayload;
use sha2::{Digest, Sha256};

use crate::sandbox::Sandbox;
use crate::text::{DRIVER, Driver, TextRuntime};

const PYTHON_VERSION: &str = "3.12.11";
const LOCKFILE: &str = include_str!("../runtimes/mlx-lm/requirements.lock");
const BACKEND: &str = include_str!("../runtimes/mlx-lm/backend.py");
/// Written last, so an interrupted installation is not mistaken for a runtime.
const MARKER: &str = "installed";

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod preparation;

/// The `mlx-lm` runtime that this build of `hearthd` defines.
#[derive(Debug, Clone)]
pub struct MlxRuntime {
    dir: PathBuf,
}

impl MlxRuntime {
    #[cfg(target_os = "macos")]
    pub(crate) fn prepare_single(
        &self,
        model: &Path,
    ) -> io::Result<(Sandbox, tokio::process::Command, PathBuf)> {
        if !self.is_installed() {
            return Err(io::Error::other("missing MLX runtime"));
        }
        for (name, content) in [
            ("driver.py", DRIVER),
            ("backend.py", BACKEND),
            ("requirements.lock", LOCKFILE),
        ] {
            let path = self.dir.join(name);
            let metadata = fs::symlink_metadata(&path)?;
            if !metadata.is_file()
                || metadata.len() != content.len() as u64
                || fs::read(&path)? != content.as_bytes()
            {
                return Err(io::Error::other("MLX runtime files have changed"));
            }
        }
        let sandbox = Sandbox::create()?;
        let mut command =
            sandbox.single_process(&self.dir.join("env/bin/python"), &self.dir, model)?;
        command
            .args(["-I", "-B", "-X", "utf8"])
            .env("HF_HUB_OFFLINE", "1");
        Ok((
            sandbox,
            command,
            fs::canonicalize(self.dir.join("driver.py"))?,
        ))
    }
    /// The runtime as installed below a worker's data directory.
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        let name = format!("mlx-lm-{}", &definition_digest()[..16]);
        Self {
            dir: data_dir.join("runtimes").join(name),
        }
    }

    /// Reference for manifests and allowlists. The digest covers everything
    /// that decides what the runtime computes.
    #[must_use]
    pub fn reference() -> String {
        format!("hearth/mlx-lm@sha256:{}", definition_digest())
    }

    #[must_use]
    pub fn is_installed(&self) -> bool {
        self.dir.join(MARKER).is_file()
    }

    /// Build the runtime with `uv`, which must be on the `PATH`. Packages are
    /// checked against the lockfile, and none of their code runs.
    pub fn install(&self) -> io::Result<()> {
        if self.is_installed() {
            return Ok(());
        }
        if self.dir.exists() {
            fs::remove_dir_all(&self.dir)?;
        }
        fs::create_dir_all(&self.dir)?;
        self.provision(None)
    }

    fn provision(&self, installer: Option<&Path>) -> io::Result<()> {
        let dir = fs::canonicalize(&self.dir)?;
        let lockfile = dir.join("requirements.lock");
        fs::write(&lockfile, LOCKFILE)?;
        fs::write(dir.join("driver.py"), DRIVER)?;
        fs::write(dir.join("backend.py"), BACKEND)?;

        let uv = |args: &[&str]| {
            let mut command = Command::new(installer.unwrap_or_else(|| Path::new("uv")));
            if installer.is_some() {
                use std::process::Stdio;
                command
                    .env_clear()
                    .current_dir(&dir)
                    .env("PATH", "/usr/bin:/bin")
                    .env("HOME", &dir)
                    .env("TMPDIR", &dir)
                    .env("UV_NO_CACHE", "1")
                    .env("UV_CONCURRENT_DOWNLOADS", "2")
                    .env("UV_CONCURRENT_INSTALLS", "2")
                    .env("UV_HTTP_TIMEOUT", "45")
                    .env("UV_HTTP_RETRIES", "1")
                    .env("RAYON_NUM_THREADS", "2")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
            }
            command
                .args(args)
                .arg("--no-config")
                .env("UV_PYTHON_INSTALL_DIR", dir.join("python"))
                .env("UV_PYTHON_INSTALL_BIN", "0");
            command
        };
        let run_uv = |cmd: &mut Command| {
            if installer.is_some() {
                return bounded(cmd);
            }
            run(cmd)
        };
        run_uv(&mut uv(&["python", "install", PYTHON_VERSION]))?;
        run_uv(uv(&["venv", "--managed-python", "--python", PYTHON_VERSION]).arg(dir.join("env")))?;
        run_uv(
            uv(&["pip", "install", "--no-deps", "--compile-bytecode"])
                .args(["--require-hashes", "--only-binary", ":all:"])
                .arg("--python")
                .arg(dir.join("env/bin/python"))
                .arg("--requirements")
                .arg(&lockfile),
        )?;
        fs::write(dir.join(MARKER), "")
    }
}

fn definition_digest() -> String {
    let payload = SigningPayload::new("hearth/runtime/mlx-lm/v1")
        .field(PYTHON_VERSION)
        .field(LOCKFILE)
        .field(DRIVER)
        .field(BACKEND);
    hex::encode(Sha256::digest(payload.as_bytes()))
}

fn bounded(command: &mut Command) -> io::Result<()> {
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let mut child = command.spawn()?;
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other("runtime preparation failed"))
            };
        }
        if start.elapsed() >= Duration::from_secs(180) {
            let _ = child.kill();
            child.wait()?;
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(125));
    }
}

fn run(command: &mut Command) -> io::Result<()> {
    let status = command
        .status()
        .map_err(|err| io::Error::new(err.kind(), format!("cannot start uv: {err}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("uv failed with {status}")))
    }
}

impl TextRuntime for MlxRuntime {
    fn start(&self, model: &Path) -> io::Result<Driver> {
        let sandbox = Sandbox::create()?;
        let child = sandbox
            .command(&self.dir.join("env/bin/python"), &self.dir, model)?
            .args(["-I", "-B", "-X", "utf8"])
            .arg(fs::canonicalize(self.dir.join("driver.py"))?)
            .env("HF_HUB_OFFLINE", "1")
            .spawn()?;
        Ok(Driver {
            child,
            model: model.to_path_buf(),
            _confinement: Box::new(sandbox),
        })
    }
}
