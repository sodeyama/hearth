use rusqlite::{Connection, OpenFlags};
use std::{io, path::Path, time::Duration};

pub(super) fn claim(data: &Path) -> io::Result<Connection> {
    let file = data.canonicalize()?.join("controller.lock");
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let conn = Connection::open_with_flags(file, flags).map_err(io::Error::other)?;
    conn.busy_timeout(Duration::ZERO)
        .map_err(io::Error::other)?;
    conn.execute_batch("BEGIN EXCLUSIVE").map_err(|e| {
        if matches!(
            e.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
        ) {
            io::Error::new(
                io::ErrorKind::AddrInUse,
                "a controller is already serving this data directory",
            )
        } else {
            io::Error::other(e)
        }
    })?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn one_lifetime_per_data_root_independent_of_the_port() {
        let dir = tempdir().unwrap();
        let independent = tempdir().unwrap();
        let first = claim(dir.path()).unwrap();
        assert_eq!(
            claim(dir.path()).unwrap_err().kind(),
            io::ErrorKind::AddrInUse
        );
        let second = claim(independent.path()).unwrap();
        #[cfg(unix)]
        {
            let other = independent.path().join("alias");
            std::os::unix::fs::symlink(dir.path(), &other).unwrap();
            assert_eq!(claim(&other).unwrap_err().kind(), io::ErrorKind::AddrInUse);
        }
        drop(first);
        let _restarted = claim(dir.path()).unwrap();
        assert!(claim(independent.path()).is_err());
        drop(second);
    }
}
