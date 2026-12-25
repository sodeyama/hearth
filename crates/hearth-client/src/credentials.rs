//! Files with secrets: the identity of a member, and the key of a broker.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use hearth_core::{Identity, SecretKey, SignatureError};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Why a file with a secret could not be used.
#[derive(Debug, Error)]
pub enum CredentialsError {
    #[error("cannot access key file {0}: {1}")]
    Io(PathBuf, io::Error),
    #[error("{0} is readable by other users; run `chmod 600` on it")]
    Exposed(PathBuf),
    // The parser's own message would quote the line, and with it the secret.
    #[error("{0} is not a valid key file")]
    Malformed(PathBuf),
    #[error("{0}: {1}")]
    Key(PathBuf, SignatureError),
}

/// A member identity together with its signing key.
#[derive(Debug, Clone)]
pub struct Credentials {
    pub identity: Identity,
    pub key: SecretKey,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IdentityFile {
    handle: String,
    guild: String,
    secret_key: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BrokerKeyFile {
    secret_key: String,
}

impl Credentials {
    /// Combine a handle and Guild with a signing key.
    #[must_use]
    pub fn new(handle: &str, guild: &str, key: SecretKey) -> Self {
        Self {
            identity: Identity::new(handle, guild, key.public_key()),
            key,
        }
    }

    /// Read an identity file, refusing one that other users can read.
    pub fn load(path: &Path) -> Result<Self, CredentialsError> {
        let file: IdentityFile = read_private(path)?;
        let key = parse_key(path, &file.secret_key)?;
        Ok(Self::new(&file.handle, &file.guild, key))
    }

    /// Write a new identity file that only its owner can read. Never
    /// overwrites, because a lost key cannot be recovered.
    pub fn create(&self, path: &Path) -> Result<(), CredentialsError> {
        let file = IdentityFile {
            handle: self.identity.handle.clone(),
            guild: self.identity.guild_domain.clone(),
            secret_key: self.key.to_secret_hex(),
        };
        create_private(path, &file)
    }
}

/// Read the key of a broker, refusing a file that other users can read.
pub fn load_broker_key(path: &Path) -> Result<SecretKey, CredentialsError> {
    let file: BrokerKeyFile = read_private(path)?;
    parse_key(path, &file.secret_key)
}

/// Write the key of a broker like [`Credentials::create`] does.
pub fn create_broker_key(path: &Path, key: &SecretKey) -> Result<(), CredentialsError> {
    let secret_key = key.to_secret_hex();
    create_private(path, &BrokerKeyFile { secret_key })
}

fn read_private<T: DeserializeOwned>(path: &Path) -> Result<T, CredentialsError> {
    let io_error = |err| CredentialsError::Io(path.to_path_buf(), err);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path).map_err(io_error)?.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(CredentialsError::Exposed(path.to_path_buf()));
        }
    }
    let text = fs::read_to_string(path).map_err(io_error)?;
    toml::from_str(&text).map_err(|_| CredentialsError::Malformed(path.to_path_buf()))
}

fn parse_key(path: &Path, secret: &str) -> Result<SecretKey, CredentialsError> {
    SecretKey::from_secret_hex(secret).map_err(|err| CredentialsError::Key(path.to_path_buf(), err))
}

fn create_private(path: &Path, content: &impl Serialize) -> Result<(), CredentialsError> {
    let text = toml::to_string(content).expect("strings always serialize");
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })
        .map_err(|err| CredentialsError::Io(path.to_path_buf(), err))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alice() -> Credentials {
        let key = SecretKey::from_seed([7; 32]);
        Credentials::new("github:alice", "guild.test.example", key)
    }

    #[test]
    fn an_identity_survives_a_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("alice.key");
        alice().create(&path).unwrap();
        let loaded = Credentials::load(&path).unwrap();
        assert_eq!(loaded.identity, alice().identity);
        assert_eq!(loaded.key.to_secret_hex(), alice().key.to_secret_hex());
    }

    #[test]
    fn an_existing_key_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("alice.key");
        fs::write(&path, "precious").unwrap();
        assert!(matches!(
            alice().create(&path),
            Err(CredentialsError::Io(..))
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), "precious");
    }

    #[cfg(unix)]
    #[test]
    fn only_the_owner_may_read_a_key() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("alice.key");
        alice().create(&path).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(matches!(
            Credentials::load(&path),
            Err(CredentialsError::Exposed(_))
        ));
    }

    #[test]
    fn a_broker_key_is_kept_like_an_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broker.key");
        let key = alice().key;
        create_broker_key(&path, &key).unwrap();
        assert!(create_broker_key(&path, &SecretKey::from_seed([8; 32])).is_err());
        let loaded = load_broker_key(&path).unwrap();
        assert_eq!(loaded.to_secret_hex(), key.to_secret_hex());
        // Nobody can use the one in place of the other.
        assert!(Credentials::load(&path).is_err());
    }

    #[test]
    fn errors_do_not_repeat_the_secret() {
        let secret = alice().key.to_secret_hex();
        let header = "handle = \"github:alice\"\nguild = \"guild.test.example\"\n";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("alice.key");
        for line in [
            format!("secret_key = {secret}"),
            format!("secret_key = \"{secret}00\""),
        ] {
            alice().create(&path).unwrap();
            fs::write(&path, format!("{header}{line}\n")).unwrap();
            let err = Credentials::load(&path).unwrap_err();
            assert!(!format!("{err} {err:?}").contains(&secret), "{err:?}");
            fs::remove_file(&path).unwrap();
        }
    }
}
