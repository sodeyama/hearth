use super::*;
use serde::{Serialize, de::DeserializeOwned};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn pipe(input: &io::Stdin) -> bool {
    use std::os::{
        fd::AsFd,
        unix::fs::{FileTypeExt, MetadataExt},
    };
    input
        .as_fd()
        .try_clone_to_owned()
        .and_then(|fd| std::fs::File::from(fd).metadata())
        .is_ok_and(|m| {
            m.file_type().is_fifo()
                && m.uid() == rustix::process::geteuid().as_raw()
                && (m.nlink() == 0 || m.mode() & 0o077 == 0)
        })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn pipe(_: &io::Stdin) -> bool {
    false
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn read<T: Serialize + DeserializeOwned>(path: &Path) -> Result<T, Failure> {
    use rustix::fs::{Mode, OFlags, open};
    use std::{fs::File, os::unix::fs::MetadataExt};
    let file = File::from(
        open(
            path,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|_| Failure::Input)?,
    );
    let m = file.metadata().map_err(|_| Failure::Input)?;
    if !m.is_file()
        || m.uid() != rustix::process::geteuid().as_raw()
        || m.mode() & 0o077 != 0
        || m.nlink() != 1
    {
        return Err(Failure::Input);
    }
    let mut bytes = Vec::new();
    file.take(document::LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Input)?;
    document::decode(&bytes).map_err(|_| Failure::Input)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn read<T: Serialize + DeserializeOwned>(_: &Path) -> Result<T, Failure> {
    Err(Failure::Unavailable)
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };
    #[test]
    fn private_pins_and_registration_files_must_be_owner_only_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("pin");
        let valid = json!({"id":"fixture"});
        document::create(&p, &valid).unwrap();
        assert_eq!(read::<Value>(&p).ok(), Some(valid.clone()));
        let alias = dir.path().join("alias");
        symlink(&p, &alias).unwrap();
        assert!(read::<Value>(&alias).is_err());
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read::<Value>(&p).is_err());
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read::<Value>(&p).ok(), Some(valid));
        fs::hard_link(&p, dir.path().join("second")).unwrap();
        assert!(read::<Value>(&p).is_err());
        assert!(read::<Value>(dir.path()).is_err());
    }
}
