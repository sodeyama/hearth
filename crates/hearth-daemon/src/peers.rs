//! Other Guilds, as far as this one knows them (RFC-0008).

use std::io;
use std::path::Path;

use hearth_client::{CredentialsError, create_broker_key, load_broker_key};
use hearth_core::SecretKey;

/// The key with which this broker signs requests to others, created on first use.
///
/// Peers know the Guild by it, so it is never replaced.
pub fn broker_key(data_dir: &Path) -> Result<SecretKey, CredentialsError> {
    let path = data_dir.join("broker.key");
    match load_broker_key(&path) {
        Err(CredentialsError::Io(_, err)) if err.kind() == io::ErrorKind::NotFound => {}
        loaded => return loaded,
    }
    let io_error = |err| CredentialsError::Io(path.clone(), err);
    std::fs::create_dir_all(data_dir).map_err(io_error)?;
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).map_err(|err| io_error(io::Error::other(err.to_string())))?;
    let key = SecretKey::from_seed(seed);
    create_broker_key(&path, &key)?;
    Ok(key)
}
