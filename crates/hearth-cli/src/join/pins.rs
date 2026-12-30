use super::{Failure, Guild, Pin};
use serde::Deserialize;
use std::io::{self, IsTerminal, Read};

const MAXIMUM: u64 = 8192;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Checked {
    guild: String,
    broker_key: String,
    partners: Option<Vec<Guild>>,
}

fn checked(text: &str, planning: bool) -> Option<Checked> {
    let body = hearth_cli::setup::input::json(text).ok()?;
    if !body.is_object() || body.get("partners").is_some() != planning {
        return None;
    }
    if planning && !body["partners"].as_array()?.iter().all(|p| p.is_object()) {
        return None;
    }
    serde_json::from_value(body).ok()
}

impl Pin {
    pub(super) fn home(
        &self,
        domain: String,
        planning: bool,
    ) -> Result<(Guild, Vec<Guild>), Failure> {
        if let Some(key) = &self.broker_key {
            return Ok((
                Guild {
                    domain,
                    key: key.clone(),
                },
                Vec::new(),
            ));
        }
        if !self.pins_stdin || io::stdin().is_terminal() {
            return Err(Failure::Input);
        }
        let mut text = String::new();
        io::stdin()
            .lock()
            .take(MAXIMUM + 1)
            .read_to_string(&mut text)
            .map_err(|_| Failure::Input)?;
        if text.len() as u64 > MAXIMUM {
            return Err(Failure::Input);
        }
        let pins = checked(&text, planning).ok_or(Failure::Input)?;
        if pins.guild != domain {
            return Err(Failure::Input);
        }
        let guild = Guild {
            domain,
            key: pins.broker_key,
        };
        Ok((guild, pins.partners.unwrap_or_default()))
    }
}
