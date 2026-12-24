//! Guild configuration, as written by its operator.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use hearth_client::api::MAX_OUTPUT_BYTES;
use hearth_core::LedgerPolicy;
use serde::Deserialize;
use thiserror::Error;

/// Problems with a Guild configuration file.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("cannot read {0}: {1}")]
    Read(PathBuf, std::io::Error),
    #[error("cannot parse {0}: {1}")]
    Parse(PathBuf, toml::de::Error),
    #[error("invalid configuration: {0}")]
    Invalid(String),
}

/// Contents of `guild.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuildConfig {
    /// Domain that identifies this Guild in manifests and member IDs.
    pub domain: String,
    /// Address the broker listens on. Put TLS in front before exposing it.
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    /// Holds the database and shard outputs. Relative paths start at the
    /// directory of the configuration file.
    pub data_dir: PathBuf,
    /// Runtimes the operator has reviewed. Jobs naming any other are refused.
    pub approved_runtimes: Vec<String>,
    #[serde(default)]
    pub policy: BrokerPolicy,
}

fn default_listen() -> SocketAddr {
    (Ipv4Addr::LOCALHOST, 7717).into()
}

/// Tunable limits. The defaults suit a small Guild.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BrokerPolicy {
    pub half_life_days: f64,
    pub overdraft_limit_ncu: f64,
    /// Escrow collateral as a fraction of a job's estimated cost.
    pub escrow_multiplier: f64,
    pub min_ncu_per_shard: f64,
    pub max_ncu_per_shard: f64,
    pub max_shards_per_job: u32,
    /// Lease duration between renewals, and the most that renewals can add up to.
    pub lease_secs: u32,
    pub max_lease_secs: u32,
    pub max_leases_per_worker: u32,
    /// First executions that may lapse, be released, turn out to be wrong, or be
    /// dropped because nobody looked at them, before a shard fails. At most half of them, rounded up, can come from one
    /// worker, so this is at least 2.
    pub max_failed_attempts: u32,
    /// How long a shard waits for an auditor or tie-breaker.
    pub audit_window_hours: u32,
    /// Priority a job gains per hour of waiting, in NCU of balance.
    pub aging_ncu_per_hour: f64,
    /// At most [`MAX_OUTPUT_BYTES`].
    pub max_output_bytes: usize,
    /// Largest dataset to download for a job with a verifier.
    pub max_dataset_bytes: u64,
    /// Look at reported publications, instead of leaving them to an operator.
    pub check_publications: bool,
}

impl Default for BrokerPolicy {
    fn default() -> Self {
        Self {
            half_life_days: 30.0,
            overdraft_limit_ncu: -25.0,
            escrow_multiplier: 0.25,
            min_ncu_per_shard: 0.01,
            max_ncu_per_shard: 10.0,
            max_shards_per_job: 10_000,
            lease_secs: 300,
            max_lease_secs: 7_200,
            max_leases_per_worker: 8,
            max_failed_attempts: 5,
            audit_window_hours: 24,
            aging_ncu_per_hour: 1.0,
            max_output_bytes: MAX_OUTPUT_BYTES,
            max_dataset_bytes: 256 * 1024 * 1024,
            check_publications: true,
        }
    }
}

impl BrokerPolicy {
    /// How many failed attempts at a shard count against it if they come from
    /// the same worker, and how many a worker may give up in a job for now.
    pub(crate) fn failures_per_worker(&self) -> u32 {
        self.max_failed_attempts.div_ceil(2)
    }
}

impl GuildConfig {
    /// Load and validate a configuration file.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path)
            .map_err(|err| ConfigError::Read(path.to_path_buf(), err))?;
        let mut config: Self =
            toml::from_str(&text).map_err(|err| ConfigError::Parse(path.to_path_buf(), err))?;
        if let Some(base) = path.parent() {
            config.data_dir = base.join(&config.data_dir);
        }
        config.ledger_policy()?;
        Ok(config)
    }

    /// Validate the policy and return the credit rules it implies.
    pub fn ledger_policy(&self) -> Result<LedgerPolicy, ConfigError> {
        let policy = &self.policy;
        let positive = |name: &str, value: f64| {
            if value.is_finite() && value > 0.0 {
                Ok(())
            } else {
                Err(ConfigError::Invalid(format!("{name} must be positive")))
            }
        };
        positive("escrow_multiplier", policy.escrow_multiplier)?;
        positive("min_ncu_per_shard", policy.min_ncu_per_shard)?;
        positive("max_ncu_per_shard", policy.max_ncu_per_shard)?;
        if !policy.aging_ncu_per_hour.is_finite() || policy.aging_ncu_per_hour < 0.0 {
            return Err(ConfigError::Invalid(
                "aging_ncu_per_hour must not be negative".to_string(),
            ));
        }
        if policy.lease_secs == 0 || policy.max_lease_secs < policy.lease_secs {
            return Err(ConfigError::Invalid(
                "lease_secs must be positive and at most max_lease_secs".to_string(),
            ));
        }
        if policy.max_failed_attempts < 2 {
            return Err(ConfigError::Invalid(
                "max_failed_attempts must be at least 2, or one worker could fail any job"
                    .to_string(),
            ));
        }
        if policy.max_output_bytes > MAX_OUTPUT_BYTES {
            return Err(ConfigError::Invalid(format!(
                "max_output_bytes must be at most {MAX_OUTPUT_BYTES}, which is what workers download"
            )));
        }
        LedgerPolicy::new(policy.half_life_days, policy.overdraft_limit_ncu)
            .map_err(|err| ConfigError::Invalid(err.to_string()))
    }
}
