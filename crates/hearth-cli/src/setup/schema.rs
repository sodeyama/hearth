mod limits;
use hearth_core::WorkloadPrimitive;
use hearth_daemon::{BrokerPolicy, RunnerKind};
pub use limits::descriptions;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, clap::ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Controller,
    Worker,
    Console,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Controller => "controller",
            Self::Worker => "worker",
            Self::Console => "console",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Text,
    Url,
    Path,
    Boolean,
    Number,
    Integer,
    Strings,
    Runtimes,
    Peers,
    Schedule,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Approval {
    OnChange,
    OnExistingRole,
    OnEnable,
    OnNonLoopback,
    None,
}

impl Approval {
    fn rule(key: &str) -> Self {
        match key {
            "controller.listen" => Self::OnNonLoopback,
            "worker.autostart" | "controller.autostart" => Self::OnEnable,
            "controller.domain"
            | "controller.data_dir"
            | "worker.data_dir"
            | "worker.identity"
            | "worker.broker"
            | "console.identity"
            | "console.broker"
            | "console.inbox" => Self::OnExistingRole,
            "controller.device_control"
            | "console.broker_key"
            | "controller.peers"
            | "controller.approved_runtimes"
            | "worker.recipients"
            | "worker.visibility"
            | "worker.runtimes" => Self::OnChange,
            _ if key.starts_with("controller.policy.") => Self::OnChange,
            _ => Self::None,
        }
    }
}
#[derive(Debug, Serialize)]
pub struct Field {
    pub approval: Approval,
    pub key: &'static str,
    pub role: Role,
    #[serde(rename = "type")]
    pub kind: Kind,
    pub default: Value,
    pub description: &'static str,
    pub authority: &'static str,
    pub activation: &'static str,
    pub private: bool,
    pub setter: &'static str,
    pub delegable: bool,
    pub required_to_run: bool,
    pub storage_only: bool,
}

pub fn fields() -> Vec<Field> {
    use Kind::*;
    let policy = json!(BrokerPolicy::default());
    let primitives = json!(WorkloadPrimitive::all());
    let mut fields = Vec::new();
    let mut add = |key: &'static str, kind: Kind, default: Value, description: &'static str| {
        let role = if key.starts_with("controller.") {
            Role::Controller
        } else if key.starts_with("worker.") {
            Role::Worker
        } else {
            Role::Console
        };
        let setter = key.split_once("[]").map_or(key, |s| s.0);
        let authority = match role {
            Role::Controller => "operator",
            Role::Worker => "device_owner",
            Role::Console => "member",
        };
        let activation = match (key, role) {
            ("controller.autostart" | "worker.autostart", _) => "service_decision",
            (_, Role::Console) => "next_invocation",
            (_, Role::Controller) => "controller_restart",
            (_, Role::Worker) => "worker_consent",
        };
        fields.push(Field {
            approval: Approval::rule(setter),
            key,
            role,
            kind,
            default,
            description,
            authority,
            activation,
            private: matches!(kind, Path | Url | Peers)
                || key.ends_with(".public_key")
                || matches!(key, "worker.label" | "controller.listen")
                || key.ends_with(".recipients")
                || key.ends_with(".visibility"),
            required_to_run: matches!(
                key,
                "controller.domain"
                    | "controller.peers[].domain"
                    | "controller.peers[].public_key"
                    | "worker.vram_gb"
                    | "worker.runtimes"
                    | "worker.runtimes[].reference"
                    | "worker.runtimes[].runner"
                    | "console.identity"
            ),
            storage_only: matches!(
                key,
                "controller.autostart"
                    | "worker.autostart"
                    | "worker.label"
                    | "worker.schedule"
                    | "worker.idle_only"
                    | "worker.ac_only"
                    | "worker.memory_budget_mib"
                    | "worker.thermal_stop"
                    | "worker.load_limit"
                    | "worker.slots"
                    | "worker.daily_minutes"
                    | "worker.recipients"
                    | "worker.visibility"
                    | "worker.reservation"
            ),
            setter,
            delegable: matches!(key, "console.refresh_secs" | "worker.poll_secs"),
        })
    };
    definitions(&mut add, policy, primitives);
    fields
}

#[rustfmt::skip]
fn definitions(mut add:impl FnMut(&'static str,Kind,Value,&'static str),policy:Value,primitives:Value){
    use Kind::*;
    add("controller.domain", Text, Value::Null, "Lowercase Guild domain. Required to run a controller.");
    add("controller.listen", Text, json!("127.0.0.1:7717"), "Bind IP and port. Protect public listeners with TLS.");
    add("controller.data_dir", Path, json!("guild-data"), "Private broker state directory. Moving a database requires separate migration.");
    add("controller.approved_runtimes", Strings, json!([]), "Pinned runtime references approved by the operator.");
    for (key,kind,note) in [
      ("controller.policy.half_life_days", Number, "Positive half-life of credit, in days."),
      ("controller.policy.overdraft_limit_ncu", Number, "Debt floor in NCU, at most zero."),
      ("controller.policy.escrow_multiplier", Number, "Positive fraction of the estimated cost."),
      ("controller.policy.min_ncu_per_shard", Number, "Positive minimum NCU, at most the maximum."),
      ("controller.policy.max_ncu_per_shard", Number, "Positive maximum NCU per shard."),
      ("controller.policy.max_shards_per_job", Integer, "Shard limit per job."),
      ("controller.policy.lease_secs", Integer, "Positive lease duration in seconds, bounded by max_lease_secs."),
      ("controller.policy.max_lease_secs", Integer, "Lease ceiling in seconds."),
      ("controller.policy.max_leases_per_worker", Integer, "Concurrent leases per worker."),
      ("controller.policy.max_failed_attempts", Integer, "At least two attempts."),
      ("controller.policy.audit_window_hours", Integer, "Time for an independent audit in hours."),
      ("controller.policy.aging_ncu_per_hour", Number, "Nonnegative hourly priority increase in NCU."),
      ("controller.policy.max_output_bytes", Integer, "Maximum output size in bytes, at most 67108864."),
      ("controller.policy.max_dataset_bytes", Integer, "Maximum download size in bytes."),
      ("controller.policy.check_publications", Boolean, "Enable automatic publication checks."),
    ]{
        add(key,kind,policy[key.trim_start_matches("controller.policy.")].clone(),note);
    }
    add("controller.peers", Peers, json!([]), "Replace the entire JSON array of verified peer records.");
    add("controller.peers[].domain", Text, Value::Null, "Unique peer domain, distinct from the home Guild.");
    add("controller.peers[].public_key", Text, Value::Null, "Verified public broker key. Never supply a secret key.");
    add("controller.peers[].broker", Url, Value::Null, "Optional peer URL without credentials, query or fragment.");
    add("controller.peers[].max_open_shards", Integer, json!(16), "Outstanding shard limit per peer.");
    add("controller.peers[].credit_limit_ncu", Number, Value::Null, "Credit in NCU requires a broker URL.");
    add("controller.peers[].primitives", Strings, primitives, "Nonempty list of permitted work types.");
    add("controller.peers[].closing", Boolean, json!(false), "Honor existing commitments without making new ones.");
    add("worker.broker", Url, json!("http://127.0.0.1:7717"), "Verified home broker URL.");
    add("worker.identity", Path, Value::Null, "Legacy Worker TOML export only. Private enrollment uses a separate local device key.");
    add("worker.data_dir", Path, json!("worker-data"), "Isolated model and runtime directory.");
    add("worker.vram_gb", Integer, Value::Null, "Positive memory offer in GiB. This is an admission estimate.");
    add("worker.primitives", Strings, json!([]), "Empty blocks managed intake. Legacy files interpret it as all work types.");
    add("worker.poll_secs", Integer, json!(15), "Positive number of seconds between idle polls.");
    add("worker.runtimes", Runtimes, json!([]), "Replace the entire ordered JSON array of pinned runtime records.");
    add("worker.runtimes[].reference", Text, Value::Null, "Exact reference returned by hearthd runtime list.");
    add("worker.runtimes[].runner", Text, Value::Null, "dry-run, mlx-lm or vllm. Verify support on this host.");
    add("console.broker", Url, json!("http://127.0.0.1:7717"), "Member broker. --broker and HEARTH_BROKER override this default.");
    add("console.identity", Path, Value::Null, "Private identity path. --identity and HEARTH_IDENTITY take precedence.");
    add("console.inbox", Path, Value::Null, "Private proposal inbox. --inbox and HEARTH_INBOX take precedence.");
    add("console.refresh_secs", Integer, json!(5), "Dashboard refresh interval from 1 to 300 seconds.");
    add("console.start_page", Text, json!("auto"), "auto, network, jobs, review, devices or results. Explicit targets take precedence.");
    add("controller.device_control", Boolean, json!(false), "Enable owner-only enrollment routes on next controller start. Requires a reviewed change and an operator-created broker key.");
    add("console.broker_key", Text, Value::Null, "Independently verified public key of the home broker. Required only for private device control.");
    add("controller.autostart", Boolean, json!(false), "Controller service preference. Applying settings cannot start services.");
    add("worker.autostart", Boolean, json!(false), "Supervisor preference only. Restart leaves intake off.");
    add("worker.label", Text, Value::Null, "Private display name up to 64 characters. Never used for authorization.");
    add("worker.schedule", Schedule, json!([]), "Time windows with days (1=Mon to 7=Sun), start and end (HH:MM), utc_offset_minutes. Empty blocks every hour.");
    add("worker.idle_only", Boolean, json!(true), "Require a verified idle state.");
    add("worker.ac_only", Boolean, json!(true), "Require confirmed external power.");
    add("worker.memory_budget_mib", Integer, Value::Null, "Positive admission budget in MiB. No hardware cap.");
    add("worker.thermal_stop", Text, json!("serious"), "Stop threshold: fair or serious.");
    add("worker.load_limit", Integer, Value::Null, "Supported host load threshold, 1 to 100 percent.");
    add("worker.slots", Integer, json!(1), "Maximum concurrent work. The initial supervisor supports one slot.");
    add("worker.daily_minutes", Integer, json!(0), "Daily allowance from 0 to 1440 minutes. Zero blocks intake.");
    add("worker.recipients", Strings, json!([]), "Explicit member IDs. Empty permits nobody.");
    add("worker.visibility", Strings, json!([]), "Named presence audience. Empty advertises nothing.");
    add("worker.reservation", Text, json!("unconfigured"), "unconfigured, dedicated or external. An unverified reservation blocks work.");
}

pub fn runners() -> Value {
    json!(
        [RunnerKind::DryRun, RunnerKind::MlxLm, RunnerKind::Vllm]
            .map(|runner| json!({"runner":runner,"reference":runner.reference()}))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeSet;
    #[test]
    fn every_daemon_field_has_a_matching_setting() {
        let fields = fields();
        let keys = fields.iter().map(|f| f.key).collect::<BTreeSet<_>>();
        assert_eq!(keys.len(), fields.len());
        for field in &fields {
            assert!(keys.contains(field.setter))
        }
        let c: hearth_daemon::GuildConfig =
            toml::from_str(include_str!("../../../../examples/guild.toml")).unwrap();
        let w: hearth_daemon::WorkerConfig =
            toml::from_str(include_str!("../../../../examples/worker.toml")).unwrap();
        let peer: hearth_daemon::PeerConfig =
            toml::from_str("domain = 'peer.example'\npublic_key = 'unused'").unwrap();
        let mut config = json!(c);
        config["peers"] = json!([peer]);
        fn check(fields: &BTreeSet<&str>, prefix: &str, value: &Value) {
            match value {
                Value::Object(obj) => {
                    for (key, val) in obj {
                        check(fields, &format!("{prefix}.{key}"), val);
                    }
                }
                Value::Array(list) if list.first().is_some_and(Value::is_object) => {
                    check(fields, &format!("{prefix}[]"), &list[0])
                }
                _ => assert!(fields.contains(prefix), "missing entry for {prefix}"),
            }
        }
        check(&keys, "controller", &config);
        check(&keys, "worker", &json!(w));
        assert_eq!(runners().as_array().unwrap().len(), 3);
    }
}
