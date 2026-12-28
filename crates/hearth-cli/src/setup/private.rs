use super::{
    error::{Fault, Result},
    store,
};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
};

pub(super) fn create<T: Serialize>(path: &Path, data: &T) -> Result<()> {
    let mut opt = OpenOptions::new();
    opt.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opt.mode(0o600);
    }
    let mut f = opt.open(path)?;
    f.write_all(store::encode(data)?.as_bytes())?;
    f.sync_all()?;
    #[cfg(unix)]
    File::open(path.parent().ok_or(Fault::Unavailable)?)?.sync_all()?;
    Ok(())
}

pub(super) fn read<T: DeserializeOwned>(path: &Path, limit: u64) -> Result<T> {
    let m = std::fs::symlink_metadata(path)?;
    if !m.is_file() || m.len() > limit {
        return Err(Fault::Unavailable);
    }
    let file = File::open(path)?;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::os::unix::fs::MetadataExt;
        let f = file.metadata()?;
        if m.dev() != f.dev()
            || m.ino() != f.ino()
            || f.uid() != rustix::process::geteuid().as_raw()
            || f.nlink() != 1
            || f.mode() & 0o077 != 0
        {
            return Err(Fault::Unavailable);
        }
    }
    let mut raw = String::new();
    file.take(limit + 1).read_to_string(&mut raw)?;
    if raw.len() as u64 > limit {
        return Err(Fault::Unavailable);
    }
    store::decode(&raw)
}
