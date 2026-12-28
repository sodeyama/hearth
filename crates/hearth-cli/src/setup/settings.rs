use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use hearth_core::names::{is_guild_domain, is_handle, is_lower_hex};
use hearth_daemon::{GuildConfig, WorkerConfig};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use super::error::{Fault, Result};
use super::input;
use super::schema::{self, Field, Kind, Role};

pub type Values = BTreeMap<String, Value>;
pub type Roles = BTreeSet<Role>;

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub roles: Roles,
    pub settings: Values,
}

pub fn field(key: &str) -> Result<Field> {
    schema::fields()
        .into_iter()
        .find(|f| f.key == key && f.setter == key)
        .ok_or(Fault::Input("key"))
}

fn endpoint(v: &str) -> bool {
    (v.starts_with("http://") || v.starts_with("https://"))
        && !v.chars().any(char::is_whitespace)
        && Url::parse(v).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.host().is_some()
                && u.username().is_empty()
                && u.password().is_none()
                && u.query().is_none()
                && u.fragment().is_none()
                && !v.contains(['@', '\\', '?', '#'])
        })
}

fn unique_strings(v: &Value, check: impl Fn(&str) -> bool) -> bool {
    let mut seen = BTreeSet::new();
    v.as_array().is_some_and(|a| {
        a.len() <= 256
            && a.iter()
                .all(|item| item.as_str().is_some_and(|s| seen.insert(s) && check(s)))
    })
}

fn member(id: &str) -> bool {
    id.split_once('@')
        .is_some_and(|(handle, domain)| is_handle(handle) && is_guild_domain(domain))
}

fn pin(s: &str) -> bool {
    s.split_once("@sha256:").is_some_and(|(name, hash)| {
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._/".contains(&b))
            && is_lower_hex(hash, 64)
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Window {
    days: Vec<u8>,
    start: String,
    end: String,
    utc_offset_minutes: i16,
}

fn window_ok(w: &Window) -> bool {
    let time = |t: &str| {
        t.len() == 5
            && t.as_bytes()[2] == b':'
            && t.bytes()
                .enumerate()
                .all(|(i, b)| i == 2 || b.is_ascii_digit())
            && chrono::NaiveTime::parse_from_str(t, "%H:%M").is_ok()
    };
    !w.days.is_empty()
        && w.days.len() <= 7
        && w.days.iter().all(|v| (1..=7).contains(v))
        && w.days.iter().collect::<BTreeSet<_>>().len() == w.days.len()
        && time(&w.start)
        && time(&w.end)
        && w.start != w.end
        && (-720..=840).contains(&w.utc_offset_minutes)
}

fn printable(v: &str) -> bool {
    !v.trim().is_empty() && v.len() <= 4096 && !v.chars().any(char::is_control)
}

pub fn check(f: &Field, v: &Value) -> Result<()> {
    let is_positive = || {
        v.as_u64()
            .is_some_and(|i| (1..=u32::MAX as u64).contains(&i))
    };
    let text = v.as_str().unwrap_or_default();
    let ok = match f.key {
        "worker.label" => printable(text) && text.chars().count() <= 64,
        "controller.listen" => text
            .parse::<std::net::SocketAddr>()
            .is_ok_and(|s| s.port() != 0),
        "console.broker_key" => hearth_core::validate_public_key(text).is_ok(),
        "controller.domain" => is_guild_domain(text) && text.len() <= 253,
        "controller.approved_runtimes" => unique_strings(v, pin),
        "worker.recipients" | "worker.visibility" => unique_strings(v, member),
        "worker.daily_minutes" => v.as_u64().is_some_and(|n| n <= 1440),
        "worker.load_limit" => v.as_u64().is_some_and(|n| (1..=100).contains(&n)),
        "worker.poll_secs" | "worker.vram_gb" | "worker.slots" | "worker.memory_budget_mib" => {
            is_positive()
        }
        "worker.reservation" => matches!(text, "unconfigured" | "dedicated" | "external"),
        "worker.thermal_stop" => matches!(text, "fair" | "serious"),
        "console.start_page" => matches!(
            text,
            "auto" | "network" | "jobs" | "review" | "devices" | "results"
        ),
        "console.refresh_secs" => v.as_u64().is_some_and(|n| (1..=300).contains(&n)),
        _ => match f.kind {
            Kind::Url => printable(text) && endpoint(text),
            Kind::Path => printable(text) && Path::new(text).is_absolute(),
            Kind::Text => printable(text),
            Kind::Boolean => v.is_boolean(),
            Kind::Integer => v.is_u64(),
            Kind::Number => v.as_f64().is_some_and(f64::is_finite),
            Kind::Strings => unique_strings(v, printable),
            Kind::Schedule => serde_json::from_value::<Vec<Window>>(v.clone())
                .is_ok_and(|w| w.len() <= 32 && w.iter().all(window_ok)),
            Kind::Peers | Kind::Runtimes => v
                .as_array()
                .is_some_and(|a| a.len() <= 128 && a.iter().all(|it| it.is_object())),
        },
    };
    ok.then_some(()).ok_or(Fault::Input(f.key))
}

pub fn normalize(key: &str, mut v: Value, base: Option<&Path>) -> Result<Value> {
    let f = field(key)?;
    if f.kind == Kind::Path {
        let p = Path::new(v.as_str().ok_or(Fault::Input(f.key))?);
        if p.as_os_str().is_empty() {
            return Err(Fault::Input(f.key));
        }
        if p.is_relative() {
            let full = base.ok_or(Fault::Input("base_dir"))?.join(p);
            v = Value::String(full.to_str().ok_or(Fault::Input(f.key))?.to_owned());
        }
    }
    check(&f, &v)?;
    Ok(v)
}

pub fn assignments(args: &[String], base: &Path) -> Result<Values> {
    let mut changes = Values::new();
    for item in args {
        let (key, raw) = item.split_once('=').ok_or(Fault::Input("assignment"))?;
        let f = field(key)?;
        let value = match f.kind {
            Kind::Url | Kind::Text | Kind::Path => Value::String(raw.to_owned()),
            _ => input::json(raw).map_err(|_| Fault::Input(f.key))?,
        };
        if changes
            .insert(key.to_owned(), normalize(key, value, Some(base))?)
            .is_some()
        {
            return Err(Fault::Input("duplicate_key"));
        }
    }
    Ok(changes)
}

impl Profile {
    pub fn resolved(&self, base: &Path) -> Result<Self> {
        let mut copy = self.clone();
        for role in [Role::Controller, Role::Worker] {
            if self.roles.contains(&role) {
                let key = format!("{}.data_dir", role.name());
                copy.settings
                    .insert(key.clone(), normalize(&key, self.get(&key), Some(base))?);
            }
        }
        copy.validate()?;
        Ok(copy)
    }

    pub fn get(&self, key: &str) -> Value {
        self.settings
            .get(key)
            .cloned()
            .unwrap_or_else(|| field(key).map_or(Value::Null, |f| f.default))
    }

    pub fn effective(&self) -> Values {
        schema::fields()
            .into_iter()
            .filter(|f| self.roles.contains(&f.role) && f.key == f.setter)
            .map(|f| {
                (
                    f.key.to_owned(),
                    self.settings.get(f.key).cloned().unwrap_or(f.default),
                )
            })
            .collect()
    }

    pub fn guild(&self) -> Result<GuildConfig> {
        let mut doc = json!({"policy":{}});
        for (k, v) in self.effective() {
            if let Some(name) = k.strip_prefix("controller.policy.") {
                doc["policy"][name] = v;
            } else if let Some(name) = k.strip_prefix("controller.")
                && !matches!(name, "autostart" | "device_control")
            {
                doc[name] = v;
            }
        }
        let obj: GuildConfig =
            serde_json::from_value(doc).map_err(|_| Fault::Input("controller"))?;
        obj.validate().map_err(|_| Fault::Input("controller"))?;
        for peer in &obj.peers {
            if peer
                .broker
                .as_deref()
                .is_some_and(|s| !printable(s) || !endpoint(s))
            {
                return Err(Fault::Input("controller.peers"));
            }
        }
        if obj.policy.min_ncu_per_shard > obj.policy.max_ncu_per_shard {
            return Err(Fault::Input("controller.policy.min_ncu_per_shard"));
        }
        Ok(obj)
    }

    pub fn worker(&self) -> Result<WorkerConfig> {
        let doc = json!({"broker":self.get("worker.broker"),"identity":self.get("worker.identity"),
            "data_dir":self.get("worker.data_dir"),"vram_gb":self.get("worker.vram_gb"),
            "primitives":self.get("worker.primitives"),"poll_secs":self.get("worker.poll_secs"),
            "runtimes":self.get("worker.runtimes")});
        let worker: WorkerConfig =
            serde_json::from_value(doc).map_err(|_| Fault::Input("worker"))?;
        let mut seen = BTreeSet::new();
        for rt in &worker.runtimes {
            if rt.reference != rt.runner.reference() || !seen.insert(&rt.reference) {
                return Err(Fault::Input("worker.runtimes"));
            }
        }
        Ok(worker)
    }

    pub fn validate(&self) -> Result<()> {
        if self.roles.is_empty() {
            return Err(Fault::Input("role"));
        }
        for (k, v) in &self.settings {
            let f = field(k)?;
            if !self.roles.contains(&f.role) {
                return Err(Fault::Input("role"));
            }
            check(&f, v)?;
        }
        if self.roles.contains(&Role::Controller) {
            let mut copy = self.clone();
            copy.settings
                .entry("controller.domain".into())
                .or_insert(json!("incomplete.invalid"));
            copy.guild()?;
        }
        if self.roles.contains(&Role::Worker) {
            let mut copy = self.clone();
            copy.settings
                .entry("worker.identity".into())
                .or_insert(json!("unbound"));
            copy.settings
                .entry("worker.vram_gb".into())
                .or_insert(json!(1));
            copy.worker()?;
            if self.roles.contains(&Role::Controller)
                && self.get("controller.data_dir") == self.get("worker.data_dir")
            {
                return Err(Fault::Input("worker.data_dir"));
            }
            if self.settings.contains_key("worker.identity")
                && self.get("worker.identity") == self.get("console.identity")
            {
                return Err(Fault::Input("worker.identity"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_reject_unknown_roles_types_and_unrepresentable_values() {
        let base = Path::new("/home");
        for v in [
            "worker.typo=1",
            "worker.enabled=true",
            "console.broker_key=bad",
            "console.refresh_secs=301",
            "worker.vram_gb=2.1",
            "worker.poll_secs=0",
            "worker.slots=4294967296",
            "worker.daily_minutes=-1",
            "controller.listen=0.0.0.0:0",
            "console.broker=http://user:password@server/",
            "console.broker=https://host/?token=example",
            "worker.recipients=[\"alice\"]",
            "worker.recipients=[\"github:a@g.example\",\"github:a@g.example\"]",
            "worker.schedule=[{\"days\":[0],\"start\":\"00:15\",\"end\":\"02:00\",\"utc_offset_minutes\":0}]",
        ] {
            assert!(assignments(&[v.into()], base).is_err(), "{v}");
        }
        let a = "worker.memory_budget_mib=512".to_owned();
        assert!(assignments(&[a.clone(), a.clone()], base).is_err());
        let mut p = Profile {
            roles: [Role::Controller].into(),
            settings: assignments(&[a], base).unwrap(),
        };
        assert!(p.validate().is_err());
        p.roles.insert(Role::Worker);
        p.validate().unwrap();
        p.settings
            .insert("controller.policy.lease_secs".into(), json!(8000));
        assert!(p.validate().is_err());
        p.settings
            .insert("controller.policy.max_lease_secs".into(), json!(8100));
        p.validate().unwrap();
    }
    #[test]
    fn preferences_cannot_share_member_keys_or_one_state_root() {
        let mut p = Profile {
            roles: [Role::Controller, Role::Worker, Role::Console].into(),
            settings: Values::new(),
        };
        let base = Path::new("/tmp/x");
        p.settings = assignments(
            &[
                "console.identity=member".into(),
                "worker.identity=member".into(),
            ],
            base,
        )
        .unwrap();
        assert!(p.validate().is_err());
        p.settings.remove("worker.identity");
        p.settings
            .insert("worker.data_dir".into(), json!("/tmp/x/guild-data"));
        assert!(p.resolved(base).is_err());
        p.settings.remove("worker.data_dir");
        let ok = p.resolved(base).unwrap();
        assert_eq!(ok.get("worker.data_dir"), "/tmp/x/worker-data");
    }
}
