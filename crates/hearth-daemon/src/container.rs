//! Runs a program in a container without a network (RFC-0007 §3).

use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Stdio;
use std::thread;

use tokio::process::Command;
pub mod custody;

const DOCKER: &str = "docker";
/// Ends a container that outlived `hearthd`. No lease is this long.
const MAX_SECONDS: &str = "86400";
/// The user `nobody`, in place of root.
const NOBODY: u32 = 65_534;

/// What a program in a [`Container`] gets.
#[derive(Debug, Clone, Copy)]
pub struct ContainerOptions<'a> {
    /// Image with a digest. It must be on this machine already.
    pub image: &'a str,
    /// Directories of this machine, and where the program can read them.
    pub mounts: &'a [(&'a Path, &'a str)],
    pub environment: &'a [(&'a str, &'a str)],
    /// Limit for its processes and temporary files. The GPU's memory is extra,
    /// unless it is the same memory.
    pub memory_gb: u32,
    /// Whether it can use the first GPU.
    pub gpu: bool,
}

/// A container for one run. Dropping it stops whatever runs inside.
#[derive(Debug)]
pub struct Container {
    name: String,
}

impl Container {
    pub fn create() -> io::Result<Self> {
        let name = format!("hearth-{}", crate::random_id()?);
        Ok(Self { name })
    }

    /// Prepare to run a program, which the caller adds with its arguments. The
    /// image must have GNU `timeout`.
    pub fn command(&self, options: &ContainerOptions<'_>) -> io::Result<Command> {
        let mut command = Command::new(DOCKER);
        command
            .args(["run", "--rm", "--interactive", "--pull", "never"])
            .args(["--name", &self.name]);
        Self::confined(command, options, MAX_SECONDS)
    }

    fn confined(
        command: Command,
        options: &ContainerOptions<'_>,
        seconds: &str,
    ) -> io::Result<Command> {
        Self::confined_on(command, options, seconds, None)
    }

    fn confined_on(
        mut command: Command,
        options: &ContainerOptions<'_>,
        seconds: &str,
        gpu: Option<custody::NvidiaGpu>,
    ) -> io::Result<Command> {
        command
            .args(["--network", "none", "--ipc", "private"])
            .args(["--cap-drop", "ALL"])
            .args(["--security-opt", "no-new-privileges"])
            .args(["--pids-limit", "1024"])
            // Without a limit for swap, the one for memory only slows it down.
            .arg(format!("--memory={}g", options.memory_gb))
            .arg(format!("--memory-swap={}g", options.memory_gb))
            .arg("--read-only")
            // Not `noexec`: CUDA kernels are compiled to a file and loaded.
            .args(["--tmpfs", "/tmp:rw,exec,nosuid,nodev,size=4g"])
            // Docker would keep everything that the program prints.
            .args(["--log-driver", "none"]);
        if let Some(gpu) = gpu {
            if !options.gpu {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            command.arg("--gpus").arg(format!("device={}", gpu.uuid()));
        } else if options.gpu {
            command.args(["--gpus", "device=0"]);
        }
        for (name, value) in options.environment {
            command.arg("--env").arg(format!("{name}={value}"));
        }
        let mut user = (NOBODY, NOBODY);
        for (source, target) in options.mounts {
            let source = std::fs::canonicalize(source)?;
            let owner = source.metadata()?;
            // Whoever owns the files can read them. Root owns too much else.
            if owner.uid() != 0 {
                user = (owner.uid(), owner.gid());
            }
            let source = source.to_str().filter(|path| !path.contains([',', '"']));
            let source = source.ok_or_else(|| {
                let message = "Docker cannot mount a path with a comma or a quote";
                io::Error::new(io::ErrorKind::InvalidInput, message)
            })?;
            command
                .arg("--mount")
                .arg(format!("type=bind,src={source},dst={target},readonly"));
        }
        command
            .arg(format!("--user={}:{}", user.0, user.1))
            // No signal from within stops the container's first process, and
            // everything else ends with it.
            .args(["--entrypoint", "timeout", options.image])
            .args(["--signal=KILL", seconds])
            // Ctrl-C is for the worker, which then decides about its shard.
            .process_group(0)
            // Otherwise it could start the container after its removal.
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Ok(command)
    }
}

#[cfg(test)]
mod tests;

impl Drop for Container {
    /// Killing the `docker` command leaves the container running. Drop the
    /// command first, or it may start the container afterwards.
    fn drop(&mut self) {
        let removal = std::process::Command::new(DOCKER)
            .args(["rm", "--force", &self.name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match removal {
            // Takes a moment, and the caller may be asynchronous.
            Ok(mut child) => drop(thread::spawn(move || child.wait())),
            Err(err) => tracing::warn!("cannot stop container {}: {err}", self.name),
        }
    }
}
