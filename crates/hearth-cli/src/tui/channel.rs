use std::fs::{self, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream as StdStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::process::geteuid;
use tokio::net::UnixStream;
use tokio::runtime::Runtime;

fn destination(file: &Path, reader: u32) -> io::Result<PathBuf> {
    let owner = geteuid().as_raw();
    let denied = io::ErrorKind::PermissionDenied;
    if owner == 0 || reader == 0 || reader == u32::MAX || reader == owner || !file.is_absolute() {
        return Err(denied.into());
    }
    let parent = file.parent().ok_or(denied)?;
    let name = file.file_name().ok_or(denied)?;
    let dir = parent.canonicalize()?;
    for path in dir.ancestors() {
        let info = fs::symlink_metadata(path)?;
        let protected = info.mode() & 0o022 == 0;
        let sticky_root = info.uid() == 0 && info.mode() & 0o1000 != 0;
        if !info.is_dir()
            || (path == dir && (info.uid() != owner || !protected))
            || (info.uid() != owner && info.uid() != 0)
            || !(protected || sticky_root)
        {
            return Err(denied.into());
        }
    }
    Ok(dir.join(name))
}

pub struct Channel {
    listener: UnixListener,
    file: PathBuf,
    dev: u64,
    ino: u64,
    uid: u32,
    runtime: Runtime,
    started: Instant,
}

impl Channel {
    pub fn bind(file: &Path, uid: u32) -> io::Result<Self> {
        let file = destination(file, uid)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let listener = UnixListener::bind(&file)?;
        let info = fs::symlink_metadata(&file)?;
        let endpoint = Self {
            listener,
            file,
            dev: info.dev(),
            ino: info.ino(),
            uid,
            runtime,
            started: Instant::now(),
        };
        if info.uid() != geteuid().as_raw() || !info.file_type().is_socket() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        endpoint.listener.set_nonblocking(true)?;
        fs::set_permissions(&endpoint.file, Permissions::from_mode(0o666))?;
        Ok(endpoint)
    }

    pub fn expired(&self) -> bool {
        self.started.elapsed() >= Duration::from_secs(crate::draft::TTL as u64)
    }

    pub fn poll(&self, render: impl FnOnce() -> Option<Vec<u8>>) {
        if self.expired() {
            return;
        }
        if let Ok((mut connection, _)) = self.listener.accept()
            && self.allowed(&connection).unwrap_or(false)
            && let Some(bytes) = render()
            && bytes.len() <= 4096
        {
            let _ = connection.write_all(&bytes);
        }
    }

    pub(crate) fn accept_authorized(&self) -> io::Result<Option<StdStream>> {
        let (peer, _) = self.listener.accept()?;
        if !self.allowed(&peer)? {
            return Ok(None);
        }
        peer.set_nonblocking(false)?;
        Ok(Some(peer))
    }

    fn allowed(&self, peer: &StdStream) -> io::Result<bool> {
        let _guard = self.runtime.enter();
        peer.set_nonblocking(true)?;
        let stream = UnixStream::from_std(peer.try_clone()?)?;
        Ok(stream.peer_cred()?.uid() == self.uid)
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.file)
            .is_ok_and(|m| m.file_type().is_socket() && m.dev() == self.dev && m.ino() == self.ino)
        {
            let _ = fs::remove_file(&self.file);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    #[test]
    fn refuse_shared_directories_and_same_user_and_leave_replacements() {
        let tmp = tempfile::tempdir().unwrap();
        let socket = tmp.path().join("progress");
        let uid = geteuid().as_raw();
        for reader in [uid, 0, u32::MAX] {
            assert!(Channel::bind(&socket, reader).is_err());
            assert!(!socket.exists());
        }
        let other = if uid == 12345 { 12346 } else { 12345 };
        if uid == 0 {
            assert!(Channel::bind(&socket, other).is_err());
            return;
        }
        fs::set_permissions(tmp.path(), Permissions::from_mode(0o777)).unwrap();
        assert!(Channel::bind(&socket, other).is_err());
        fs::set_permissions(tmp.path(), Permissions::from_mode(0o711)).unwrap();
        let channel = Channel::bind(&socket, other).unwrap();
        assert!(Channel::bind(&socket, other).is_err());
        let mut reader = StdStream::connect(&socket).unwrap();
        reader
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        channel.poll(|| panic!("same account was allowed"));
        let mut b = [0; 1];
        assert_eq!(reader.read(&mut b).unwrap(), 0);
        fs::remove_file(&socket).unwrap();
        let next = Channel::bind(&socket, other).unwrap();
        drop(channel);
        assert!(socket.exists());
        drop(next);
        assert!(!socket.exists());
    }
}
