use crate::{
    ClientError, Credentials, PeerClient,
    connection::Result,
    device::{
        Command, Device, MAX_DEVICES, OwnerReply, OwnerRequest, Pairing, Report, ReportReply,
        Response, Scope, Target,
    },
};
use hearth_core::{SecretKey, names::is_lower_hex, validate_public_key};
use reqwest::Url;
use std::time::Duration;

fn invalid() -> ClientError {
    ClientError::InvalidAnswer("invalid private device control message".into())
}

pub fn endpoint(base: &str) -> bool {
    let Ok(url) = Url::parse(base) else {
        return false;
    };
    url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.host_str().is_some()
        && (url.scheme() == "https"
            || url.scheme() == "http"
                && url.host_str().is_some_and(|s| {
                    s.trim_matches(['[', ']'])
                        .parse::<std::net::IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback())
                }))
}

fn transport(
    base: &str,
    guild: &str,
    pin: &str,
    caller: &str,
    key: SecretKey,
) -> Result<PeerClient> {
    if !endpoint(base) || validate_public_key(pin).is_err() || pin == key.public_key() {
        return Err(invalid());
    }
    Ok(PeerClient::new(base, guild, pin, caller, key)?.max_time(Duration::from_secs(8)))
}

mod clock;
mod directory;
pub use clock::ControllerClock;
mod display;
pub use display::{LiveDisplay, Viewer};

pub struct OwnerClient {
    channel: PeerClient,
    account: crate::managed::Account,
    pin: String,
    owner: String,
}

impl OwnerClient {
    pub fn new(base: &str, pin: &str, credentials: Credentials) -> Result<Self> {
        let owner = credentials.identity.canonical_id();
        let account = crate::managed::Account {
            guild: crate::introduction::Guild {
                key: pin.to_string(),
                domain: credentials.identity.guild_domain.clone(),
            },
            key: credentials.identity.public_key.clone(),
            member: owner.clone(),
        };
        let channel = transport(
            base,
            &credentials.identity.guild_domain,
            pin,
            &owner,
            credentials.key,
        )?;
        Ok(Self {
            channel,
            account,
            pin: pin.into(),
            owner,
        })
    }
    pub async fn inspect(
        &self,
        query: crate::managed::view::Inspect,
    ) -> Result<crate::managed::view::Observation> {
        use crate::managed::view::{Inspection, Observation};
        if !self.account.valid()
            || !query.valid()
            || matches!(&query,crate::managed::view::Inspect::Capacity{query:q} if q.owner!=self.account)
        {
            return Err(invalid());
        }
        let request = Inspection {
            version: 1,
            broker_key: self.pin.clone(),
            query,
        };
        let answer: Observation = self.channel.control("managed", &request).await?;
        if !answer.answers(&self.account, &request.query)
            || matches!(
                &request.query,
                crate::managed::view::Inspect::Capacity { .. }
                    | crate::managed::view::Inspect::Capabilities {}
            ) && !answer.recent_capacity(chrono::Utc::now().timestamp_millis())
        {
            return Err(invalid());
        }
        Ok(answer)
    }
    pub async fn send(&self, command: Command) -> Result<Response> {
        Ok(self.observe(command).await?.0)
    }
    pub async fn observe(&self, command: Command) -> Result<(Response, ControllerClock)> {
        if let Command::Confirm { pairing } = &command
            && (!pairing.authentic()
                || pairing.broker_key != self.pin
                || pairing.owner != self.owner)
        {
            return Err(invalid());
        }
        let message = OwnerRequest {
            version: 1,
            broker_key: self.pin.clone(),
            command,
        };
        let started = std::time::Instant::now();
        let response: OwnerReply = self.channel.control("owner", &message).await?;
        if response.version != 1
            || response.observed_at_ms <= 0
            || response.owner != self.owner
            || !matches_reply(&message.command, &response.data)
        {
            return Err(invalid());
        }
        Ok((
            response.data,
            ControllerClock::new(response.observed_at_ms, started),
        ))
    }
}

fn collection(rows: &[Device]) -> bool {
    rows.len() <= MAX_DEVICES
        && rows.iter().all(valid)
        && rows.windows(2).all(|w| w[0].target.id < w[1].target.id)
}

fn valid(row: &Device) -> bool {
    row.target.valid()
        && is_lower_hex(&row.fingerprint, 64)
        && row.registered_at > 0
        && row.closed_through <= row.stop_revision
        && row.revoked_at.is_none_or(|v| v >= row.registered_at)
        && row.last_seen.is_none_or(|v| v >= row.registered_at)
}

fn matches_reply(verb: &Command, data: &Response) -> bool {
    match (verb, data) {
        (Command::List, Response::Inventory { devices }) => collection(devices),
        (Command::Confirm { pairing }, Response::Registration { device }) => {
            valid(device)
                && device.target == pairing.target
                && device.fingerprint == pairing.fingerprint()
        }
        (Command::Revoke { target }, Response::Registration { device }) => {
            valid(device) && device.target == *target && device.revoked_at.is_some()
        }
        (
            Command::Stop { request_id, .. } | Command::Progress { request_id },
            Response::Stop {
                request_id: returned,
                scope,
                revision,
                targets,
            },
        ) => {
            is_lower_hex(returned, 32)
                && request_id == returned
                && *revision > 0
                && !targets.is_empty()
                && collection(targets)
                && targets.iter().all(|d| d.stop_revision >= *revision)
                && !matches!(verb,Command::Stop{scope:expected,..} if expected!=scope)
                && match scope {
                    Scope::One { target } => targets.len() == 1 && targets[0].target == *target,
                    Scope::All => true,
                }
        }
        _ => false,
    }
}

pub struct Reporter {
    channel: PeerClient,
    target: Target,
    broker_key: String,
    fingerprint: String,
}

impl Reporter {
    pub fn new(base: &str, doc: &Pairing, key: SecretKey) -> Result<Self> {
        if !doc.authentic() || doc.device_key != key.public_key() {
            return Err(invalid());
        }
        Ok(Self {
            channel: transport(base, &doc.guild, &doc.broker_key, &doc.target.caller(), key)?,
            target: doc.target.clone(),
            broker_key: doc.broker_key.clone(),
            fingerprint: doc.fingerprint(),
        })
    }
    pub async fn report(&self, sequence: u32, closed_through: u32) -> Result<ReportReply> {
        self.report_with(sequence, closed_through, None).await
    }
    pub async fn report_with(
        &self,
        sequence: u32,
        closed_through: u32,
        challenge: Option<&str>,
    ) -> Result<ReportReply> {
        self.send_report(sequence, closed_through, challenge, false)
            .await
    }

    pub async fn recover(&self, sequence: u32, confirmed: u32) -> Result<ReportReply> {
        self.send_report(sequence, confirmed, None, true).await
    }

    async fn send_report(
        &self,
        sequence: u32,
        closed_through: u32,
        challenge: Option<&str>,
        recover: bool,
    ) -> Result<ReportReply> {
        if sequence == 0 {
            return Err(invalid());
        }
        let report = Report {
            recover,
            version: 1,
            broker_key: self.broker_key.clone(),
            target: self.target.clone(),
            sequence,
            closed_through,
            challenge: challenge.map(str::to_owned),
        };
        let reply: ReportReply = self.channel.control("report", &report).await?;
        if reply.version != 1
            || reply.sequence != sequence
            || reply.target != self.target
            || reply.fingerprint != self.fingerprint
            || reply.stop_revision < closed_through
            || match &reply.challenge {
                Some(token) => {
                    reply.revoked
                        || reply.stop_revision == 0
                        || !token
                            .strip_prefix("ed25519:")
                            .is_some_and(|s| is_lower_hex(s, 128))
                }
                None => !reply.revoked && reply.stop_revision > 0,
            }
        {
            return Err(invalid());
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credentials_in_an_endpoint_and_insecure_remote_links_are_refused() {
        for url in [
            "https://lab.example",
            "https://lab.example:443/",
            "http://127.0.0.1:7010",
            "http://[::1]",
        ] {
            assert!(endpoint(url), "{url}")
        }
        for url in [
            "http://localhost",
            "http://192.0.2.1",
            "http://lab.example",
            "file:///home",
            "https://a:b@host.example",
            "https://lab.example/a",
            "https://home.example?key=1",
            "https://home.example#x",
        ] {
            assert!(!endpoint(url), "{url}")
        }
    }
    #[test]
    fn duplicate_or_cross_target_replies_are_invalid_even_with_a_signature() {
        let target = Target {
            id: "a".repeat(32),
            generation: 2,
        };
        let mut device = Device {
            target: target.clone(),
            fingerprint: "f".repeat(64),
            registered_at: 7,
            revoked_at: Some(10),
            last_seen: Some(8),
            stop_revision: 1,
            closed_through: 0,
        };
        assert!(collection(std::slice::from_ref(&device)));
        assert!(!collection(&[device.clone(), device.clone()]));
        let op = Command::Revoke { target };
        assert!(matches_reply(
            &op,
            &Response::Registration {
                device: device.clone()
            }
        ));
        device.target.generation = 1;
        assert!(!matches_reply(&op, &Response::Registration { device }));
    }
}
