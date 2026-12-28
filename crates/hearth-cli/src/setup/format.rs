use std::path::Path;

use hearth_daemon::{GuildConfig, WorkerConfig};
use serde::Deserialize;
use serde_json::{Value, json};

use super::error::{Fault, Result};
use super::input;
use super::schema::Role;
use super::settings::{Profile, Values, normalize};

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum Format {
    Json,
    GuildToml,
    WorkerToml,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u32,
    roles: Vec<Role>,
    settings: Values,
    #[serde(default)]
    redacted: Vec<String>,
}

pub fn snapshot(p: &Profile, local: bool) -> Result<Value> {
    let mut settings = Values::new();
    let mut redacted = Vec::new();
    for (key, v) in &p.settings {
        if !local && super::settings::field(key)?.private {
            redacted.push(key);
        } else {
            settings.insert(key.clone(), v.clone());
        }
    }
    Ok(json!({"version":1,"roles":p.roles,"settings":settings,"redacted":redacted}))
}

fn unpack(role: Role, doc: Value, base: Option<&Path>) -> Result<Values> {
    let mut values = Values::new();
    let mut insert = |key: String, v: &Value| -> Result<()> {
        let v = normalize(&key, v.clone(), base)?;
        values.insert(key, v);
        Ok(())
    };
    for (key, v) in doc.as_object().ok_or(Fault::Input("settings"))? {
        if key == "policy" {
            for (k, val) in v.as_object().ok_or(Fault::Input("policy"))? {
                insert(format!("controller.policy.{k}"), val)?;
            }
        } else {
            insert(format!("{}.{key}", role.name()), v)?;
        }
    }
    Ok(values)
}

pub fn parse(format: Format, text: &str, base: Option<&Path>) -> Result<Profile> {
    if text.len() > input::LIMIT {
        return Err(Fault::Input("input_size"));
    }
    let invalid = Fault::Input("input");
    let profile = match format {
        Format::GuildToml => {
            let cfg = toml::from_str::<GuildConfig>(text).map_err(|_| invalid)?;
            cfg.validate().map_err(|_| invalid)?;
            Profile {
                roles: [Role::Controller].into(),
                settings: unpack(Role::Controller, json!(cfg), base)?,
            }
        }
        Format::WorkerToml => {
            let cfg = toml::from_str::<WorkerConfig>(text).map_err(|_| invalid)?;
            Profile {
                roles: [Role::Worker].into(),
                settings: unpack(Role::Worker, json!(cfg), base)?,
            }
        }
        Format::Json => {
            let mut doc = input::json(text)?;
            if doc.get("ok").is_some() {
                if doc["version"] != 1
                    || doc["ok"] != true
                    || doc.as_object().is_none_or(|m| m.len() != 3)
                {
                    return Err(invalid);
                }
                doc = doc["data"].take();
            }
            let s: Snapshot = serde_json::from_value(doc).map_err(|_| invalid)?;
            if s.version != 1 {
                return Err(Fault::Input("version"));
            }
            if !s.redacted.is_empty() {
                return Err(Fault::Input("redacted"));
            }
            let mut p = Profile {
                roles: s.roles.iter().copied().collect(),
                settings: s.settings,
            };
            if p.roles.len() != s.roles.len() {
                return Err(Fault::Input("role"));
            }
            for (key, v) in &mut p.settings {
                *v = normalize(key, v.take(), base)?;
            }
            p
        }
    };
    profile.validate()?;
    Ok(profile)
}

pub fn toml_text(profile: &Profile, format: Format) -> Result<String> {
    profile.validate()?;
    let invalid = Fault::Input("incomplete_profile");
    match format {
        Format::GuildToml => {
            if !profile.roles.contains(&Role::Controller)
                || profile.get("controller.autostart") == true
                || profile.get("controller.device_control") == true
            {
                return Err(invalid);
            }
            toml::to_string_pretty(&profile.guild()?).map_err(|_| invalid)
        }
        Format::WorkerToml => {
            if !profile.roles.contains(&Role::Worker) {
                return Err(invalid);
            }
            let worker = profile.worker()?;
            if worker.primitives.is_empty() || worker.runtimes.is_empty() {
                return Err(Fault::Input("worker.primitives"));
            }
            let doc = json!(worker);
            if profile
                .settings
                .keys()
                .filter_map(|k| k.strip_prefix("worker."))
                .any(|k| doc.get(k).is_none() && k != "label")
            {
                return Err(Fault::Input("managed_restrictions"));
            }
            toml::to_string_pretty(&worker).map_err(|_| invalid)
        }
        Format::Json => Err(Fault::Input("format")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    const GUILD: &str = include_str!("../../../../examples/guild.toml");
    const WORKER: &str = include_str!("../../../../examples/worker.toml");
    #[test]
    fn imports_are_reversible_and_load_in_the_original_daemon() {
        let tmp = tempdir().unwrap();
        let base = Some(tmp.path());
        let no_base = parse(Format::WorkerToml, WORKER, None).unwrap_err();
        assert_eq!(no_base, Fault::Input("base_dir"));
        let mut p = parse(Format::WorkerToml, WORKER, base).unwrap();
        assert_eq!(p.worker().unwrap().identity, tmp.path().join("worker.key"));
        assert!(toml_text(&p, Format::WorkerToml).is_err());
        p.settings
            .insert("worker.primitives".to_owned(), json!(["eval.shard"]));
        let file = tmp.path().join("saved.toml");
        std::fs::write(&file, toml_text(&p, Format::WorkerToml).unwrap()).unwrap();
        assert_eq!(
            json!(WorkerConfig::load(&file).unwrap()),
            json!(p.worker().unwrap())
        );
        p.settings.insert("worker.idle_only".into(), true.into());
        assert!(toml_text(&p, Format::WorkerToml).is_err());
        let p = parse(Format::GuildToml, GUILD, base).unwrap();
        std::fs::write(&file, toml_text(&p, Format::GuildToml).unwrap()).unwrap();
        assert_eq!(
            json!(GuildConfig::load(&file).unwrap()),
            json!(p.guild().unwrap())
        );
        for private in [false, true] {
            let text = snapshot(&p, private).unwrap().to_string();
            assert_eq!(text.contains(tmp.path().to_str().unwrap()), private);
            let read = parse(Format::Json, &text, None);
            if private {
                assert_eq!(read.unwrap(), p)
            } else {
                assert_eq!(read.unwrap_err(), Fault::Input("redacted"))
            }
        }
    }
    #[test]
    fn no_silent_drop_of_defaults_or_unknown_legacy_settings() {
        let base = Some(Path::new("/home"));
        assert!(parse(Format::GuildToml, &format!("{GUILD}\nunknown=true"), base).is_err());
        assert!(
            parse(
                Format::WorkerToml,
                &WORKER.replace("dry-run", "other"),
                base
            )
            .is_err()
        );
        for text in [
            r#"{"version":2,"roles":["worker"],"settings":{}}"#,
            r#"{"version":1,"roles":["worker","worker"],"settings":{}}"#,
            r#"{"version":1,"roles":["worker"],"settings":{"worker.unknown":false}}"#,
            r#"{"version":1,"roles":["worker"],"settings":{},"consent":true}"#,
        ] {
            assert!(parse(Format::Json, text, base).is_err());
        }
    }
}
