use super::super::error::{Fault, Result};
use std::os::unix::fs::MetadataExt;
use std::{
    io::{self, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub(super) fn claim(root: &std::path::Path, name: &str) -> Result<std::fs::File> {
    use rustix::fs::{FlockOperation, OFlags, flock};
    use std::os::unix::fs::OpenOptionsExt;
    if !super::super::store::name_ok(name) {
        return Err(Fault::Input("profile"));
    }
    let path = root.join(format!("{name}.validator.lock"));
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .mode(0o600)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.mode() & 0o077 != 0
        || meta.uid() != rustix::process::geteuid().as_raw()
    {
        return Err(Fault::Unavailable);
    }
    flock(&file, FlockOperation::NonBlockingLockExclusive).map_err(|err| {
        if std::io::Error::from(err).kind() == std::io::ErrorKind::WouldBlock {
            Fault::Conflict
        } else {
            Fault::Unavailable
        }
    })?;
    Ok(file)
}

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
    pub(super) fn start(&self, id: &str, root: &std::path::Path, name: &str) -> Result<Validator> {
        if *self != Self::current()? {
            return Err(Fault::Conflict);
        }
        let file = claim(root, name)?;
        file.set_len(0)?;
        let child = Command::new(&self.path)
            .args(["validate", "/dev/stdin", "--json"])
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::from(file))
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
