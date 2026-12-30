use crate::{draft, machine::Failure};
use hearth_core::{
    PeerCredit, WorkloadPrimitive,
    ledger::window::{QuoteBlock, QuoteWindow},
    names::{is_guild_domain, is_handle},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{self, IsTerminal, Read},
    path::Path,
};

const MAX_INPUT: u64 = 8192;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Owner {
    recipient: String,
    primitive: WorkloadPrimitive,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Operator {
    peer: String,
    primitive: WorkloadPrimitive,
    max_open: u32,
    exposure_ncu: Option<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hold {
    price_ncu: f64,
    max_open: u32,
    exposure_ncu: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Account {
    delivered_ncu: f64,
    written_off_ncu: f64,
    owed_ncu: f64,
    held: Vec<Hold>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scenario {
    version: u32,
    provider: String,
    requester: String,
    primitive: WorkloadPrimitive,
    price_ncu: f64,
    attempts: u32,
    owner: Option<Owner>,
    operator: Option<Operator>,
    account: Account,
}

fn domain(s: &str) -> bool {
    s.len() <= 253 && is_guild_domain(s) && s.split('.').all(|label| label.len() <= 63)
}

fn member(s: &str) -> Option<&str> {
    let (handle, guild) = s.split_once('@')?;
    (is_handle(handle) && domain(guild)).then_some(guild)
}

fn valid(n: f64) -> bool {
    n.is_finite() && !n.is_sign_negative()
}

impl Scenario {
    fn window(&self) -> Option<QuoteWindow> {
        let account = &self.account;
        if self.version != 1
            || !domain(&self.provider)
            || member(&self.requester)? == self.provider
            || !(1..=32).contains(&self.attempts)
            || !valid(self.price_ncu)
            || self.price_ncu == 0.0
            || self
                .owner
                .as_ref()
                .is_some_and(|o| member(&o.recipient).is_none())
            || self.operator.as_ref().is_some_and(|o| {
                !domain(&o.peer) || o.max_open == 0 || o.exposure_ncu.is_some_and(|n| !valid(n))
            })
            || ![
                account.delivered_ncu,
                account.owed_ncu,
                account.written_off_ncu,
            ]
            .into_iter()
            .all(valid)
        {
            return None;
        }
        let credit = PeerCredit {
            delivered_ncu: account.delivered_ncu,
            written_off_ncu: account.written_off_ncu,
            owed_ncu: account.owed_ncu,
            held_ncu: 0.0,
        };
        let mut window = QuoteWindow::new(
            credit,
            None,
            0,
            self.operator.as_ref().map_or(1, |o| o.max_open),
            self.operator
                .as_ref()
                .and_then(|o| o.exposure_ncu)
                .unwrap_or(0.0),
        )
        .ok()?;
        for hold in &account.held {
            if !valid(hold.exposure_ncu) {
                return None;
            }
            window
                .count_existing(hold.price_ncu, hold.max_open, hold.exposure_ncu)
                .ok()?;
        }
        Some(window)
    }

    fn review(&self) -> Option<(u32, &'static str)> {
        let mut window = self.window()?;
        if self.primitive != WorkloadPrimitive::RlRollout {
            return Some((0, "unsupported"));
        }
        let Some(owner) = &self.owner else {
            return Some((0, "missing_owner"));
        };
        if owner.recipient != self.requester || owner.primitive != self.primitive {
            return Some((0, "owner_scope"));
        }
        let Some(operator) = &self.operator else {
            return Some((0, "missing_operator"));
        };
        if operator.peer != member(&self.requester)? || operator.primitive != self.primitive {
            return Some((0, "operator_scope"));
        }
        let Some(limit) = operator.exposure_ncu else {
            return Some((0, "credit_unset"));
        };
        for before in 0..self.attempts {
            match window.refusal(self.price_ncu).ok()? {
                Some(QuoteBlock::Concurrent) => return Some((before, "concurrent_limit")),
                Some(QuoteBlock::Exposure) => return Some((before, "exposure_limit")),
                None => window
                    .count_existing(self.price_ncu, operator.max_open, limit)
                    .ok()?,
            }
        }
        Some((self.attempts, "all_fit"))
    }
}

pub(super) fn inspect(path: &Path) -> Result<Value, Failure> {
    let text = if path == Path::new("-") {
        if io::stdin().is_terminal() {
            return Err(Failure::Input);
        }
        let mut text = String::new();
        io::stdin()
            .lock()
            .take(MAX_INPUT + 1)
            .read_to_string(&mut text)
            .map_err(|_| Failure::Input)?;
        if text.len() as u64 > MAX_INPUT {
            return Err(Failure::Input);
        }
        text
    } else {
        draft::limited(path, MAX_INPUT)?
    };
    let object = hearth_cli::setup::input::json(&text).map_err(|_| Failure::Input)?;
    if !object.is_object()
        || !object["account"].is_object()
        || ["owner", "operator"]
            .iter()
            .any(|&k| !(object[k].is_object() || object[k].is_null()))
        || object["account"]["held"]
            .as_array()
            .is_none_or(|rows| rows.iter().any(|h| !h.is_object()))
    {
        return Err(Failure::Input);
    }
    let scenario: Scenario = serde_json::from_value(object).map_err(|_| Failure::Input)?;
    let (fit, reason) = scenario.review().ok_or(Failure::Input)?;
    Ok(json!({
        "ok": true,
        "data": {
            "source": "scenario", "attempts":scenario.attempts, "fit":fit, "reason":reason,
            "work_access":false, "applied":false, "reserved":false, "live":false
        }
    }))
}
