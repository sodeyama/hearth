use super::super::error::{Fault, Result};
use std::os::unix::fs::MetadataExt;
use std::{
    io::{self, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const INPUT: &[u8] = include_bytes!("../../../../../examples/dry-run.hearth.toml");
const FEED_AFTER: Duration = Duration::from_secs(4);
const TIMEOUT: Duration = Duration::from_secs(12);

#[derive(PartialEq)]
pub(super) struct Binary {
    path: PathBuf,
    file: (u64, u64),
    modified: (i64, i64),
}

impl Binary {
    pub(super) fn current() -> Result<Self> {
        let path = std::env::current_exe()?.canonicalize()?;
        let m = path.symlink_metadata()?;
        let trusted = m.uid() == 0 || m.uid() == rustix::process::geteuid().as_raw();
        if !m.is_file() || m.mode() & 0o022 != 0 || !trusted {
            return Err(Fault::Unavailable);
        }
        Ok(Self {
            path,
            file: (m.dev(), m.ino()),
            modified: (m.mtime(), m.mtime_nsec()),
        })
    }
    pub(super) fn start(&self, id: &str) -> Result<Validator> {
        if *self != Self::current()? {
            return Err(Fault::Conflict);
        }
        let child = Command::new(&self.path)
            .args(["validate", "/dev/stdin", "--json"])
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Validator {
            id: id.to_owned(),
            child,
            started: Instant::now(),
        })
    }
}

pub(super) struct Validator {
    pub id: String,
    child: Child,
    started: Instant,
}

impl Validator {
    pub(super) fn pid(&self) -> u32 {
        self.child.id()
    }

    pub(super) fn poll(&mut self, halt: bool) -> io::Result<Option<&'static str>> {
        if let Some(status) = self.child.try_wait()? {
            return Ok(Some(if status.success() && self.child.stdin.is_none() {
                "passed"
            } else {
                "failed"
            }));
        }
        let age = self.started.elapsed();
        if halt || age >= TIMEOUT {
            self.interrupt()?;
            return Ok(Some(if halt { "interrupted" } else { "timed_out" }));
        }
        if age >= FEED_AFTER
            && let Some(mut pipe) = self.child.stdin.take()
        {
            pipe.write_all(INPUT)?;
        }
        Ok(None)
    }

    fn interrupt(&mut self) -> io::Result<()> {
        if self.child.try_wait()?.is_none() {
            if let Err(e) = self.child.kill()
                && self.child.try_wait()?.is_none()
            {
                return Err(e);
            }
            self.child.wait()?;
        }
        Ok(())
    }
}

impl Drop for Validator {
    fn drop(&mut self) {
        let _ = self.interrupt();
    }
}
