use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

use hearth_client::Credentials;
use hearth_client::auth::{job_id, sha256_hex};
use hearth_core::{JobManifest, SigningPayload, parse_manifest_toml};
use serde::{Deserialize, Serialize};

use crate::machine::Failure;

pub const TTL: i64 = 15 * 60;
const MAX_MANIFEST: u64 = 64 * 1024;

pub fn reference() -> Result<String, Failure> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| Failure::Offline)?;
    Ok(hex::encode(bytes))
}

pub fn exclusive(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

pub fn limited(path: &Path, max: u64) -> Result<String, Failure> {
    let err = Failure::Unavailable;
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() <= max) {
        return Err(err);
    }
    let mut text = String::new();
    File::open(path)
        .map_err(|_| err)?
        .take(max + 1)
        .read_to_string(&mut text)
        .map_err(|_| err)?;
    if text.len() as u64 > max {
        return Err(err);
    }
    Ok(text)
}

#[cfg(unix)]
pub fn private(dir: &Path, identity: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(key) = fs::metadata(identity) else {
        return false;
    };
    fs::symlink_metadata(dir)
        .is_ok_and(|m| m.is_dir() && m.mode() & 0o077 == 0 && m.uid() == key.uid())
}

#[cfg(not(unix))]
pub fn private(_: &Path, _: &Path) -> bool {
    false
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub draft_id: String,
    pub template: String,
    pub expires_at: i64,
    pub manifest: String,
    pub seal: String,
}

impl Draft {
    pub fn id(&self, who: &hearth_core::Identity) -> String {
        job_id(&who.guild_domain, &who.canonical_id(), &self.manifest)
    }

    pub fn payload(&self, broker: &str, who: &hearth_core::Identity) -> SigningPayload {
        SigningPayload::new("hearth/local-proposal/v1")
            .field(sha256_hex(broker.as_bytes()))
            .field(who.canonical_id())
            .field(&who.public_key)
            .field(&self.draft_id)
            .field(&self.template)
            .field(self.expires_at.to_be_bytes())
            .field(&self.manifest)
    }

    pub fn terms(&self, who: &hearth_core::Identity) -> Result<JobManifest, Failure> {
        let m = parse_manifest_toml(&self.manifest).map_err(|_| Failure::Input)?;
        if m.workload.primitive == hearth_core::WorkloadPrimitive::TrainLocalStep
            || m.scheduling.peers
            || m.metadata.author != who.handle
            || m.metadata.guild != who.guild_domain
            || !m.estimated_ncu().is_finite()
        {
            return Err(Failure::Input);
        }
        Ok(m)
    }

    pub fn prepare(
        file: &Path,
        credentials: &Credentials,
        broker: &str,
        now: i64,
    ) -> Result<(Self, JobManifest), Failure> {
        let mut draft = Self {
            draft_id: reference()?,
            template: reference()?,
            expires_at: now + TTL,
            manifest: limited(file, MAX_MANIFEST)?,
            seal: String::new(),
        };
        let terms = draft.terms(&credentials.identity)?;
        draft.seal = credentials
            .key
            .sign(&draft.payload(broker, &credentials.identity));
        Ok((draft, terms))
    }

    pub fn inbox(dir: &Path, key: &Path) -> Result<(), Failure> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            if !dir.exists() {
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(dir)
                    .map_err(|_| Failure::Input)?;
            }
        }
        if !private(dir, key) {
            return Err(Failure::Unavailable);
        }
        Ok(())
    }
    pub fn save(&self, dir: &Path) -> Result<(), Failure> {
        let path = dir.join(format!("{}.json", self.draft_id));
        let bytes = serde_json::to_vec(self).map_err(|_| Failure::Input)?;
        exclusive(&path, &bytes).map_err(|_| Failure::Input)
    }
}

impl Draft {
    pub fn open(path: &Path, broker: &str, who: &hearth_core::Identity) -> Result<Self, Failure> {
        let invalid = Failure::Unavailable;
        let data = limited(path, MAX_MANIFEST * 6 + 1024)?;
        let item: Self = serde_json::from_str(&data).map_err(|_| invalid)?;
        if !hearth_core::names::is_lower_hex(&item.draft_id, 32)
            || path.file_stem() != Some(std::ffi::OsStr::new(&item.draft_id))
            || item.manifest.len() as u64 > MAX_MANIFEST
        {
            return Err(invalid);
        }
        hearth_core::verify_signature(&who.public_key, &item.payload(broker, who), &item.seal)
            .map_err(|_| invalid)?;
        Ok(item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::SecretKey;

    #[test]
    fn check_template_before_sealing_and_bind_exact_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("job.toml");
        let c = Credentials::new(
            "github:alice",
            "guild.tokyo-oss-lab.example",
            SecretKey::from_seed([5; 32]),
        );
        let broker = "https://home.example";
        let source = include_str!("../../../examples/dry-run.hearth.toml");
        fs::write(&file, source).unwrap();
        assert!(Draft::prepare(&file, &c, broker, 0).is_err());
        let valid = source.replace("github:sodeyama", "github:alice");
        fs::write(&file, format!("{valid}\npeers = true\n")).unwrap();
        assert!(Draft::prepare(&file, &c, broker, 0).is_err());
        fs::write(&file, &valid).unwrap();
        let (mut draft, m) = Draft::prepare(&file, &c, broker, 0).unwrap();
        assert_eq!(m.shard_count(), 4);
        let path = dir.path().join(format!("{}.json", draft.draft_id));
        draft.save(dir.path()).unwrap();
        let check = |url| Draft::open(&path, url, &c.identity);
        assert!(check(broker).is_ok());
        assert!(check("https://different.example").is_err());
        assert!(draft.save(dir.path()).is_err());
        draft.manifest.push('\n');
        fs::write(&path, serde_json::to_vec(&draft).unwrap()).unwrap();
        assert!(check(broker).is_err());
    }
}
