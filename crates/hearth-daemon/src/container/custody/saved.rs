use super::*;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct SavedExit {
    dir: PathBuf,
    record: Terminal,
}

fn private(dir: &Path) -> io::Result<fs::Metadata> {
    let meta = dir.symlink_metadata()?;
    if !dir.is_absolute() || !meta.is_dir() || meta.mode() & 0o077 != 0 {
        return Err(unknown());
    }
    Ok(meta)
}

impl SavedExit {
    pub fn record(&self) -> &Terminal {
        &self.record
    }

    fn path(&self) -> PathBuf {
        self.dir.join(format!("exit-{}.json", self.record.unit()))
    }

    pub fn verify(&self, unit: &Unit) -> io::Result<()> {
        if !self.record.matches(unit) {
            return Err(unknown());
        }
        let dir = private(&self.dir)?;
        let path = self.path();
        let before = path.symlink_metadata()?;
        if !before.is_file()
            || before.uid() != dir.uid()
            || before.mode() & 0o077 != 0
            || before.nlink() != 1
            || before.len() > 8192
        {
            return Err(unknown());
        }
        let file = File::open(&path)?;
        let after = file.metadata()?;
        if (before.dev(), before.ino()) != (after.dev(), after.ino()) {
            return Err(unknown());
        }
        let mut contents = Vec::new();
        (&file).take(8193).read_to_end(&mut contents)?;
        if contents != serde_json::to_vec(&self.record)? {
            return Err(unknown());
        }
        file.sync_all()?;
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
}

impl Unit {
    pub fn retain(&self, dir: &Path, record: Terminal) -> io::Result<SavedExit> {
        private(dir)?;
        if !record.matches(self) {
            return Err(unknown());
        }
        let saved = SavedExit {
            dir: dir.canonicalize()?,
            record,
        };
        let bytes = serde_json::to_vec(&saved.record)?;
        match File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(saved.path())
        {
            Ok(mut file) => {
                file.write_all(&bytes)?;
                file.sync_all()?;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        saved.verify(self)?;
        Ok(saved)
    }
}
