//! Runs a program under `sandbox-exec` on macOS (RFC-0003 §5.2).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::process::Command;

const PROFILE: &str = include_str!("../runtimes/sandbox.sb");
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// A sandbox for one run, with a private shader cache.
///
/// Dropping it deletes the cache, so stop the program first.
#[derive(Debug)]
pub struct Sandbox {
    name: String,
    cache: PathBuf,
    retain: bool,
}

impl Sandbox {
    /// Create the sandbox. Fails if this system cannot provide one.
    pub fn create() -> io::Result<Self> {
        if !Path::new(SANDBOX_EXEC).exists() {
            let message = "this system has no sandbox-exec; runtimes never run without a sandbox";
            return Err(io::Error::new(io::ErrorKind::Unsupported, message));
        }
        let output = std::process::Command::new("/usr/bin/getconf")
            .arg("DARWIN_USER_CACHE_DIR")
            .output()?;
        let caches = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim_end());
        let name = format!("hearth-{}", crate::random_id()?);
        // The profile compares real paths, and `/var` is a link.
        let cache = fs::canonicalize(caches)?.join(&name);
        fs::create_dir(&cache)?;
        Ok(Self {
            name,
            cache,
            retain: false,
        })
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn quarantine(mut self) {
        self.retain = true;
    }

    /// Prepare to run `program`, which may read `runtime` and `model`. It gets
    /// an empty environment, and dies when its handle is dropped.
    pub fn command(&self, program: &Path, runtime: &Path, model: &Path) -> io::Result<Command> {
        self.confined(program, runtime, model, PROFILE)
    }

    pub fn single_process(
        &self,
        program: &Path,
        runtime: &Path,
        model: &Path,
    ) -> io::Result<Command> {
        self.confined(
            program,
            runtime,
            model,
            &format!("{PROFILE}\n(deny process-fork)\n"),
        )
    }

    fn confined(
        &self,
        program: &Path,
        runtime: &Path,
        model: &Path,
        profile: &str,
    ) -> io::Result<Command> {
        let mut command = Command::new(SANDBOX_EXEC);
        for (name, path) in [
            ("PROGRAM", &fs::canonicalize(program)?),
            ("RUNTIME", &fs::canonicalize(runtime)?),
            ("MODEL", &fs::canonicalize(model)?),
            ("CACHE", &self.cache),
        ] {
            let mut definition = std::ffi::OsString::from(name);
            definition.push("=");
            definition.push(path);
            command.arg("-D").arg(definition);
        }
        command
            .args(["-p", profile])
            // Not the resolved path: Python finds its packages next to the link.
            .arg(std::path::absolute(program)?)
            .current_dir("/")
            .env_clear()
            // Redirects the per-user cache directory that Metal writes to.
            .env("DIRHELPER_USER_DIR_SUFFIX", &self.name)
            // Ctrl-C is for the worker, which then decides about its shard.
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        Ok(command)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        if self.retain {
            return;
        }
        if let Err(err) = fs::remove_dir_all(&self.cache) {
            tracing::warn!("cannot delete {}: {err}", self.cache.display());
        }
    }
}
