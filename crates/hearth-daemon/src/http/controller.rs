use rusqlite::{Connection, OpenFlags};
use std::{io, path::Path, time::Duration};

pub(crate) fn claim(data: &Path) -> io::Result<Connection> {
    lock(data, "controller.lock", true)
}

pub(crate) fn peers(data: &Path, exclusive: bool) -> io::Result<Connection> {
    lock(data, "introductions.lock", exclusive)
}

fn lock(data: &Path, name: &str, exclusive: bool) -> io::Result<Connection> {
    let file = data.canonicalize()?.join(name);
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let conn = Connection::open_with_flags(file, flags).map_err(io::Error::other)?;
    conn.busy_timeout(Duration::ZERO)
        .map_err(io::Error::other)?;
    let operation = if exclusive {
        "BEGIN EXCLUSIVE"
    } else {
        "BEGIN; SELECT COUNT(*) FROM sqlite_schema"
    };
    conn.execute_batch(operation).map_err(|e| {
        if matches!(
            e.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
        ) {
            io::Error::new(
                io::ErrorKind::AddrInUse,
                if name == "controller.lock" {
                    "a controller is already serving this data directory"
                } else {
                    "manual peer traffic and introduction decisions cannot overlap"
                },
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
