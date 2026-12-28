//! Guild configuration, as written by its operator.

use std::collections::BTreeSet;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use hearth_client::api::MAX_OUTPUT_BYTES;
use hearth_core::names::is_guild_domain;
use hearth_core::{LedgerPolicy, PeerCredit, WorkloadPrimitive, validate_public_key};
use reqwest::Url;
use serde::{Deserialize, Serialize};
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
#[derive(Debug, Clone, Deserialize, Serialize)]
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
    /// Guilds whose brokers may see the jobs that are open to others.
    #[serde(default)]
    pub peers: Vec<PeerConfig>,
}

/// Another Guild that this one knows (RFC-0008 §3).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PeerConfig {
    pub domain: String,
    /// What `hearthd peer key` prints there.
    pub public_key: String,
    /// URL of the other broker. Needed to visit its jobs or account.
    pub broker: Option<String>,
    /// How many leases of our shards they may have, results included that are not decided
    /// yet.
    #[serde(default = "default_max_open_shards")]
    pub max_open_shards: u32,
    /// Opt in to working for this peer. Zero allows only repayment of a debt.
    pub credit_limit_ncu: Option<f64>,
    /// Kinds of work allowed in either direction.
    #[serde(default = "all_primitives")]
    pub primitives: BTreeSet<WorkloadPrimitive>,
    /// Stop making new promises. Honor the ones already made.
    #[serde(default)]
    pub closing: bool,
}

fn all_primitives() -> BTreeSet<WorkloadPrimitive> {
    WorkloadPrimitive::all().into()
}

fn default_max_open_shards() -> u32 {
    16
}

fn is_broker_url(url: &str) -> bool {
    Url::parse(url).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

fn default_listen() -> SocketAddr {
    (Ipv4Addr::LOCALHOST, 7717).into()
}

/// Tunable limits. The defaults suit a small Guild.
#[derive(Debug, Clone, Deserialize, Serialize)]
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
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        self.ledger_policy()?;
        self.check_peers()
    }

    #[must_use]
    pub fn peer(&self, domain: &str) -> Option<&PeerConfig> {
        self.peers.iter().find(|peer| peer.domain == domain)
    }

    /// Each peer needs a domain and a key that nobody else has.
    pub(crate) fn check_peers(&self) -> Result<(), ConfigError> {
        let mut domains = BTreeSet::from([&self.domain]);
        let mut keys = BTreeSet::new();
        for PeerConfig {
            domain,
            public_key,
            broker,
            credit_limit_ncu,
            primitives,
            ..
        } in &self.peers
        {
            let wrong = |problem: &str| ConfigError::Invalid(format!("peer '{domain}': {problem}"));
            if !is_guild_domain(domain) {
                return Err(wrong("not a domain in lowercase"));
            }
            if !domains.insert(domain) {
                return Err(wrong("listed twice, or this Guild itself"));
            }
            validate_public_key(public_key).map_err(|err| wrong(&err.to_string()))?;
            if !keys.insert(public_key) {
                return Err(wrong("another peer has the same key"));
            }
            if let Some(limit) = credit_limit_ncu {
                if broker.is_none() {
                    return Err(wrong("credit_limit_ncu needs a broker URL"));
                }
                PeerCredit::default()
                    .max_quote(*limit)
                    .map_err(|err| wrong(&format!("credit_limit_ncu: {err}")))?;
            }
            if primitives.is_empty() {
                return Err(wrong("primitives must name at least one kind of work"));
            }
            if broker.as_deref().is_some_and(|url| !is_broker_url(url)) {
                return Err(wrong(
                    "broker must be a URL such as https://broker.example, without a query",
                ));
            }
        }
        Ok(())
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
