use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

use hearth_core::{SecretKey, SigningPayload, verify_signature};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use thiserror::Error;

use crate::auth::sha256_hex;

pub const LIMIT: usize = 16 * 1024;

#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid signed document or confirmation")]
    Invalid,
    #[error("cannot read or create the requested file")]
    Io(#[from] io::Error),
}

pub fn decode<T: DeserializeOwned + Serialize>(bytes: &[u8]) -> Result<T, Error> {
    if bytes.len() > LIMIT {
        return Err(Error::Invalid);
    }
    let record: T = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
    if !value.is_object() || serde_json::to_value(&record).ok().as_ref() != Some(&value) {
        return Err(Error::Invalid);
    }
    Ok(record)
}

pub fn read<T: DeserializeOwned + Serialize>(path: &Path) -> Result<T, Error> {
    if !path.symlink_metadata()?.is_file() {
        return Err(Error::Invalid);
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    decode(&bytes)
}

pub fn create(path: &Path, record: &impl Serialize) -> Result<(), Error> {
    let bytes = serde_json::to_vec(record).map_err(|_| Error::Invalid)?;
    if bytes.len() > LIMIT {
        return Err(Error::Invalid);
    }
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.write(true).create_new(true).open(path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signed<T> {
    pub version: u32,
    pub body: T,
    pub signature: String,
}

pub trait Record: Sized + Serialize {
    fn payload(&self) -> SigningPayload;

    fn reference(&self) -> String {
        sha256_hex(self.payload().as_bytes())
    }

    fn sign(self, key: &SecretKey) -> Result<Signed<Self>, Error> {
        let signature = key.sign(&self.payload());
        let signed = Signed {
            version: 1,
            body: self,
            signature,
        };
        signed.bounded().then_some(signed).ok_or(Error::Invalid)
    }
}

impl<T: Record> Signed<T> {
    fn bounded(&self) -> bool {
        serde_json::to_vec(self).is_ok_and(|data| data.len() <= LIMIT)
    }

    pub fn authentic(&self, key: &str) -> bool {
        self.version == 1
            && self.bounded()
            && verify_signature(key, &self.body.payload(), &self.signature).is_ok()
    }
}
