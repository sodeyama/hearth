//! Content-addressed storage for shard outputs.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::PathBuf;

use hearth_client::auth::sha256_hex;
use sha2::{Digest, Sha256};

/// Files named after their SHA-256 in a single directory.
#[derive(Debug, Clone)]
pub struct OutputStore {
    dir: PathBuf,
}

/// A private file until the broker confirms it still needs this output.
pub(crate) struct PendingOutput {
    temporary: PathBuf,
    path: PathBuf,
}

impl PendingOutput {
    pub(crate) fn publish(self) -> io::Result<()> {
        fs::rename(&self.temporary, &self.path)
    }
}

impl Drop for PendingOutput {
    fn drop(&mut self) {
        // After a successful rename the temporary name is already gone.
        let _ = fs::remove_file(&self.temporary);
    }
}

impl OutputStore {
    /// Open the store, creating its directory if needed.
    pub fn open(dir: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(dir.join(".pending"))?;
        Ok(Self { dir })
    }

    /// Store `bytes` durably and return their digest.
    pub fn put(&self, bytes: &[u8]) -> io::Result<String> {
        let digest = sha256_hex(bytes);
        if let Some(upload) = self.prepare(&digest, bytes, None)? {
            upload.publish()?;
        }
        Ok(digest)
    }

    /// Write the bytes outside the database lock. The caller supplies their SHA-256.
    pub(crate) fn prepare(
        &self,
        digest: &str,
        bytes: &[u8],
        lease: Option<&str>,
    ) -> io::Result<Option<PendingOutput>> {
        let path = self.path(digest);
        if path.try_exists()? {
            return Ok(None);
        }
        // Write under a unique name first, so that a crash or a concurrent
        // upload never leaves a partial file under a valid digest.
        let name = crate::random_id()?;
        let temporary = match lease {
            Some(id) if valid_id(id) => self.dir.join(".pending").join(format!("{id}.{name}")),
            Some(_) => return Err(io::Error::other("invalid local lease id")),
            None => self.dir.join(format!("{name}.partial")),
        };
        let mut file = File::create_new(&temporary)?;
        let upload = PendingOutput { temporary, path };
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(Some(upload))
    }

    /// Only the broker stages files here. A crash can leave one behind.
    pub(crate) fn pending(&self) -> io::Result<Vec<(String, PathBuf)>> {
        let mut files = vec![];
        for entry in fs::read_dir(self.dir.join(".pending"))? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some((id, name)) = name.to_str().and_then(|s| s.split_once('.'))
                && valid_id(id)
                && valid_id(name)
            {
                files.push((id.to_owned(), entry.path()));
            }
        }
        Ok(files)
    }

    /// Delete an output, if it is there.
    pub fn remove(&self, digest: &str) -> io::Result<()> {
        match fs::remove_file(self.path(digest)) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    /// Where an output is stored. `digest` must come from [`OutputStore::put`].
    #[must_use]
    pub fn path(&self, digest: &str) -> PathBuf {
        self.dir.join(digest)
    }

    /// Digest of several outputs concatenated in order.
    pub fn digest_of_concatenation(&self, digests: &[String]) -> io::Result<String> {
        let mut hasher = Sha256::new();
        let mut buffer = vec![0; 64 * 1024];
        for digest in digests {
            let mut file = File::open(self.path(digest))?;
            loop {
                let read = file.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                hasher.update(&buffer[..read]);
            }
        }
        Ok(hex::encode(hasher.finalize()))
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

#[test]
fn the_broker_can_find_each_unfinished_upload_of_a_lease() {
    let dir = tempfile::tempdir().unwrap();
    let store = OutputStore::open(dir.path().to_owned()).unwrap();
    let id = crate::random_id().unwrap();
    let digest = sha256_hex(b"same");
    let begin = || store.prepare(&digest, b"same", Some(&id)).unwrap().unwrap();
    let one = begin();
    let two = begin();
    let pending = store.pending().unwrap();
    assert_eq!(pending.len(), 2);
    assert!(pending.iter().all(|(lease, _)| lease == &id));
    one.publish().unwrap();
    assert_eq!(store.pending().unwrap(), [(id, two.temporary.clone())]);
    drop(two);
    assert!(store.pending().unwrap().is_empty());
    assert_eq!(fs::read(store.path(&digest)).unwrap(), b"same");
}
