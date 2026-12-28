use std::fs;
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::time::Duration;

use rustix::process::geteuid;
use tokio::net::UnixStream;
use tokio::runtime::Runtime;

use super::summary::Summary;
use crate::machine::Failure;

fn runtime() -> io::Result<Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

async fn snapshot(path: &Path, uid: u32) -> io::Result<Vec<u8>> {
    let socket = UnixStream::connect(path).await?;
    if socket.peer_cred()?.uid() != uid {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut reply = Vec::new();
    let mut buf = [0u8; 1024];
    while reply.len() <= 4096 {
        socket.readable().await?;
        match socket.try_read(&mut buf) {
            Ok(0) => return Ok(reply),
            Ok(n) => reply.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::InvalidData.into())
}

pub(super) fn get(path: &Path, uid: u32) -> Result<Summary, Failure> {
    let no = Failure::Unavailable;
    let reader = geteuid().as_raw();
    if reader == 0
        || uid == 0
        || uid == reader
        || !path.is_absolute()
        || !fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket() && m.uid() == uid)
    {
        return Err(no);
    }
    let response = runtime()
        .map_err(|_| no)?
        .block_on(async { tokio::time::timeout(Duration::from_secs(2), snapshot(path, uid)).await })
        .map_err(|_| no)?
        .map_err(|_| no)?;
    let mut current = Summary::decode(&response)?;
    let now = chrono::Utc::now().timestamp();
    if current.job.is_none() || current.decision.is_some() || !fresh(current.observed_at, now) {
        return Err(no);
    }
    current.live = true;
    Ok(current)
}

pub(crate) fn fresh(at: i64, now: i64) -> bool {
    (0..=10).contains(&now.saturating_sub(at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_a_stale_or_future_snapshot() {
        assert!(!fresh(0, 11));
        assert!(fresh(1, 11));
        assert!(fresh(11, 11));
        assert!(!fresh(12, 11));
        assert!(!fresh(i64::MIN, i64::MAX));
    }

    #[test]
    fn no_same_account_or_root_reader() {
        let tmp = tempfile::tempdir().unwrap();
        let socket = tmp.path().join("test");
        let _guard = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        for id in [0, geteuid().as_raw()] {
            assert!(get(&socket, id).is_err());
        }
    }
}
