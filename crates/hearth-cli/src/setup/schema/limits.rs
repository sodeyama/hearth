use super::{Field, Kind, runners};
use hearth_core::WorkloadPrimitive;
use serde_json::{Value, json};

impl Field {
    pub fn precedence(&self) -> &'static [&'static str] {
        match self.key {
            "console.broker" => &["--broker", "HEARTH_BROKER", "profile", "default"],
            "console.identity" => &["--identity", "HEARTH_IDENTITY", "profile", "default"],
            "console.inbox" => &["--inbox", "HEARTH_INBOX", "profile", "default"],
            "console.start_page" => &["explicit_target", "profile", "default"],
            _ => &["profile", "default"],
        }
    }
    pub fn gate(&self) -> &'static str {
        match self.key {
            "controller.autostart" | "worker.autostart" => "separate_service_approval",
            "controller.device_control" | "console.broker_key" => "private_control_v1",
            "worker.identity" => "legacy_export",
            _ if self.storage_only => "preference_only",
            _ if self.role == super::Role::Worker => "managed_intake_disabled",
            _ => "profile",
        }
    }

    pub(crate) fn bounds(&self) -> (u64, u64) {
        let top = u64::from(u32::MAX);
        match self.key {
            "console.refresh_secs" => (1, 300),
            "worker.daily_minutes" => (0, 1440),
            "worker.load_limit" => (1, 100),
            "controller.policy.max_failed_attempts" => (2, top),
            "controller.policy.max_output_bytes" => {
                (0, hearth_client::api::MAX_OUTPUT_BYTES as u64)
            }
            "controller.policy.max_dataset_bytes" => (0, u64::MAX),
            "controller.policy.lease_secs"
            | "controller.policy.max_lease_secs"
            | "worker.poll_secs"
            | "worker.vram_gb"
            | "worker.slots"
            | "worker.memory_budget_mib" => (1, top),
            _ => (0, top),
        }
    }
    pub(crate) fn choices(&self) -> &'static [&'static str] {
        match self.key {
            "worker.reservation" => &["unconfigured", "dedicated", "external"],
            "worker.thermal_stop" => &["fair", "serious"],
            "console.start_page" => &["auto", "network", "jobs", "review", "devices", "results"],
            _ => &[],
        }
    }
    pub fn unit(&self) -> Option<&'static str> {
        let suffix = self.key.rsplit('.').next()?;
        Some(match suffix {
            "lease_secs" | "max_lease_secs" | "poll_secs" | "refresh_secs" => "seconds",
            "vram_gb" => "GiB",
            "memory_budget_mib" => "MiB",
            "daily_minutes" => "minutes",
            "load_limit" => "percent",
            "audit_window_hours" => "hours",
            "half_life_days" => "days",
            "max_output_bytes" | "max_dataset_bytes" => "bytes",
            "credit_limit_ncu"
            | "overdraft_limit_ncu"
            | "min_ncu_per_shard"
            | "max_ncu_per_shard" => "NCU",
            "aging_ncu_per_hour" => "NCU/hour",
            "escrow_multiplier" => "ratio",
            _ if self.kind == Kind::Integer => "count",
            _ => return None,
        })
    }
    pub fn constraints(&self) -> Value {
        match self.kind {
            Kind::Integer => {
                let (min, max) = self.bounds();
                let mut result = json!({"minimum":min,"maximum":max});
                if self.key == "controller.policy.lease_secs" {
                    result["at_most"] = json!("controller.policy.max_lease_secs");
                }
                result
            }
            Kind::Number => match self.key {
                "controller.policy.overdraft_limit_ncu" => json!({"maximum":0}),
                "controller.policy.aging_ncu_per_hour" => json!({"minimum":0}),
                "controller.peers[].credit_limit_ncu" => {
                    json!({"minimum":0,"requires":"controller.peers[].broker"})
                }
                "controller.policy.min_ncu_per_shard" => {
                    json!({"exclusive_minimum":0,"at_most":"controller.policy.max_ncu_per_shard"})
                }
                _ => json!({"exclusive_minimum":0}),
            },
            Kind::Boolean => json!({}),
            Kind::Url => {
                json!({"schemes":["http","https"],"credentials":false,"query":false,"fragment":false,"max_bytes":4096})
            }
            Kind::Path => {
                json!({"relative_to":"input_base","normalized":"absolute","max_bytes":4096})
            }
            Kind::Schedule => {
                json!({"max_items":32,"required":["days","start","end","utc_offset_minutes"],
                "days":{"unique_items":true,"minimum":1,"maximum":7,"min_items":1,"max_items":7},
                "time":"HH:MM","distinct_endpoints":true,"utc_offset_minutes":{"minimum":-720,"maximum":840}})
            }
            Kind::Runtimes => json!({"max_items":128,"unique_by":["reference"],"pairs":runners()}),
            Kind::Peers => {
                json!({"max_items":128,"unique_by":["domain","public_key"],"exclude_home_domain":true})
            }
            Kind::Strings => match self.key {
                "controller.peers[].primitives" => {
                    json!({"min_items":1,"allowed_items":WorkloadPrimitive::all()})
                }
                "worker.primitives" => {
                    json!({"max_items":256,"unique_items":true,"allowed_items":WorkloadPrimitive::all()})
                }
                "controller.approved_runtimes" => {
                    json!({"max_items":256,"unique_items":true,"item_format":"name@sha256:lower_hex_64"})
                }
                _ => json!({"max_items":256,"unique_items":true,"item_format":"member_id"}),
            },
            Kind::Text if !self.choices().is_empty() => json!({"enum":self.choices()}),
            Kind::Text => match self.key {
                "worker.label" => json!({"max_chars":64,"nonblank":true,"control_chars":false}),
                "controller.domain" => json!({"format":"guild_domain","max_bytes":253}),
                "controller.peers[].domain" => json!({"format":"guild_domain"}),
                "controller.listen" => {
                    json!({"format":"ip_port","minimum_port":1,"maximum_port":65535})
                }
                "console.broker_key" | "controller.peers[].public_key" => {
                    json!({"format":"public_key"})
                }
                "worker.runtimes[].runner" => {
                    json!({"enum":runners().as_array().unwrap().iter().map(|v| &v["runner"]).collect::<Vec<_>>()})
                }
                "worker.runtimes[].reference" => json!({"paired_with":"worker.runtimes[].runner"}),
                _ => json!({}),
            },
        }
    }
}

pub fn descriptions(fields: &[Field]) -> Vec<Value> {
    fields
        .iter()
        .map(|f| {
            let mut record = json!(f);
                    record["platforms"]=json!(["macos","linux"]);
        record["gate"]=json!(f.gate());
        record["precedence"]=json!(f.precedence());
        record["assignment"]=json!(if f.setter!=f.key{"replace_array"}else if matches!(f.kind,Kind::Url|Kind::Text|Kind::Path){"raw"}else{"json"});
        record["scope"]=json!(if f.setter==f.key{"profile"}else{"array_entry"});
        record["reset"]=json!({"command":"hearth config unset","key":f.setter});
        record["verify"]=json!({"command":"hearth config get","key":f.setter,"flags":["--effective"]});
        record["transfer"]=json!({"import":"hearth config import","export":"hearth config export","format":"json",
             "local_required":f.private||f.setter=="controller.peers"});
        if f.delegable{
            record["delegation"]=json!({"command":"hearth access grant","range":"inclusive_subset","principal":"isolated_uid"});
        }
record["unit"]=json!(f.unit());
            record["constraints"] = f.constraints();
            record["nullable"] = json!(matches!(
                f.key,
                "controller.peers[].broker" | "controller.peers[].credit_limit_ncu"
            ));
            record
        })
        .collect()
}
