use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

use hearth_core::names::{is_guild_domain, is_handle, is_lower_hex};
use hearth_core::{SecretKey, SigningPayload, validate_public_key, verify_signature};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use thiserror::Error;

use crate::auth::sha256_hex;

#[cfg(test)]
mod tests;

pub const LIMIT: usize = 16 * 1024;
pub const DAY: i64 = 86_400;

#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid introduction document or confirmation")]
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

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Guild {
    pub domain: String,
    pub key: String,
}

impl Guild {
    pub fn valid(&self) -> bool {
        self.domain.len() <= 253
            && is_guild_domain(&self.domain)
            && self.domain.split('.').all(|label| label.len() <= 63)
            && validate_public_key(&self.key).is_ok()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Application {
    pub id: String,
    pub home: Guild,
    pub handle: String,
    pub member_key: String,
    pub audience: Vec<Guild>,
    pub issued: i64,
    pub expires: i64,
}

pub fn interval(issued: i64, expires: i64) -> bool {
    issued > 0
        && expires
            .checked_sub(issued)
            .is_some_and(|s| (1..=DAY).contains(&s))
}

impl Application {
    pub fn valid(&self) -> bool {
        is_lower_hex(&self.id, 32)
            && self.home.valid()
            && is_handle(&self.handle)
            && validate_public_key(&self.member_key).is_ok()
            && self.home.key != self.member_key
            && interval(self.issued, self.expires)
            && self.audience.len() <= 32
            && self
                .audience
                .windows(2)
                .all(|pair| pair[0].domain < pair[1].domain)
            && self.audience.iter().enumerate().all(|(i, g)| {
                g.valid()
                    && self.home.domain != g.domain
                    && self.home.key != g.key
                    && self.member_key != g.key
                    && self.audience[..i].iter().all(|other| other.key != g.key)
            })
    }

    pub fn live(&self, at: i64) -> bool {
        (self.issued..self.expires).contains(&at)
    }
}

impl Record for Application {
    fn payload(&self) -> SigningPayload {
        let mut p = SigningPayload::new("hearth/introduction/application/v1")
            .field(&self.id)
            .field(&self.home.domain)
            .field(&self.home.key)
            .field(&self.handle)
            .field(&self.member_key)
            .field((self.audience.len() as u32).to_be_bytes());
        for partner in &self.audience {
            p = p.field(&partner.domain).field(&partner.key);
        }
        p.field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
}

impl Signed<Application> {
    pub fn valid(&self) -> bool {
        self.body.valid() && self.authentic(&self.body.member_key)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    Approve,
    Decline,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    pub application: String,
    pub choice: Choice,
    pub decided: i64,
}

impl Record for Decision {
    fn payload(&self) -> SigningPayload {
        let action = match self.choice {
            Choice::Approve => "approve",
            Choice::Decline => "decline",
        };
        SigningPayload::new("hearth/introduction/decision/v1")
            .field(&self.application)
            .field(action)
            .field(self.decided.to_be_bytes())
    }
}

impl Signed<Decision> {
    pub fn matches(
        &self,
        original: &Signed<Application>,
        home: &Guild,
        member: &str,
        now: i64,
    ) -> bool {
        let at = self.body.decided;
        &original.body.home == home
            && original.body.member_key == member
            && original.valid()
            && self.body.application == original.body.reference()
            && self.authentic(&home.key)
            && original.body.live(at)
            && at <= now
    }
}
