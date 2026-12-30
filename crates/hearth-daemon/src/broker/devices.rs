use super::{Broker, BrokerError, Result, SignedRequest, conflict, invalid, require_member};
use crate::{broker_key, store::devices};
use chrono::{DateTime, Utc};
use hearth_client::device::{
    Command, Device, MAX_DEVICES, OwnerReply, OwnerRequest, Pairing, Response, Scope, Target,
};
use hearth_core::names::is_lower_hex;
use rusqlite::Connection;

fn denied() -> BrokerError {
    BrokerError::Unauthorized("device operation unavailable".into())
}

impl Broker {
    pub fn check_private_home(config: &crate::GuildConfig, pin: &str) -> Result<()> {
        let file = config.data_dir.join("guild.db");
        match file.symlink_metadata() {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Err(denied()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        }
        let path = config.data_dir.canonicalize()?.join("guild.db");
        let db = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if !devices::compatible(&db, &config.domain, pin)?
            || (version >= 26 && devices::controller_taken(&db, pin)?)
        {
            return Err(denied());
        }
        Ok(())
    }

    pub fn with_managed_credentials(self, control: bool, expected: Option<&str>) -> Result<Self> {
        if self.key.as_ref().is_some_and(|key| {
            Some(hearth_client::auth::sha256_hex(key.public_key().as_bytes()).as_str()) != expected
        }) {
            return Err(denied());
        }
        if control {
            return self.enable_device_control(Some(expected.ok_or_else(denied)?));
        }
        if expected.is_some() != self.key.is_some() {
            return Err(denied());
        }
        Ok(self)
    }

    pub fn with_device_control(self) -> Result<Self> {
        self.enable_device_control(None)
    }

    fn enable_device_control(mut self, expected: Option<&str>) -> Result<Self> {
        let key = broker_key(&self.config.data_dir)
            .map_err(|_| invalid("device control requires a broker signing key"))?;
        let public = key.public_key();
        if expected
            .is_some_and(|digest| hearth_client::auth::sha256_hex(public.as_bytes()) != digest)
        {
            return Err(denied());
        }
        if self.key.as_ref().is_some_and(|k| k.public_key() != public)
            || self
                .config
                .peers
                .iter()
                .any(|peer| peer.public_key == public)
            || !self.transact(|db| Ok(devices::bind(db, &self.config.domain, &public)?))?
        {
            return Err(denied());
        }
        self.control_key = Some(key);
        Ok(self)
    }

    pub fn owner_control(
        &self,
        owner: &str,
        request: &SignedRequest,
        body: &OwnerRequest,
        now: DateTime<Utc>,
    ) -> Result<OwnerReply> {
        self.owner_control_clock(owner, request, body, None, || now)
    }

    pub(crate) fn owner_control_clock(
        &self,
        owner: &str,
        request: &SignedRequest,
        body: &OwnerRequest,
        evidence: Option<devices::Evidence<'_>>,
        clock: impl FnOnce() -> DateTime<Utc>,
    ) -> Result<OwnerReply> {
        let key = self.control_key.as_ref().ok_or_else(denied)?.public_key();
        if body.version != 1 || body.broker_key != key {
            return Err(denied());
        }
        let execute = |db: &Connection, copy: bool, now: DateTime<Utc>| {
            let member = require_member(db, owner)?;
            let data = match &body.command {
                Command::List => Response::Inventory {
                    devices: devices::inventory(db, owner)?,
                },
                Command::Confirm { pairing: doc } => {
                    if doc.owner != owner
                        || doc.broker_key != key
                        || doc.guild != self.config.domain
                        || self
                            .config
                            .peers
                            .iter()
                            .any(|p| p.public_key == doc.device_key)
                        || !doc.authentic()
                    {
                        return Err(denied());
                    }
                    confirm(db, doc, now.timestamp(), copy || member.account.suspended)?
                }
                Command::Revoke { target } => {
                    let row = device(db, owner, target)?;
                    if row.revoked_at.is_none() {
                        if copy {
                            return Err(denied());
                        }
                        devices::revoke(db, owner, target, now.timestamp())?;
                    }
                    Response::Registration {
                        device: device(db, owner, target)?,
                    }
                }
                Command::Stop { request_id, scope } => {
                    let first = !copy && devices::stop(db, owner, request_id)?.is_none();
                    let reply = stop(db, owner, request_id, Some(scope), now.timestamp(), copy)?;
                    if first {
                        self.capture_stop(db, owner, &reply, now.timestamp_millis());
                    }
                    if first && let Some(evidence) = &evidence {
                        if evidence.signer != member.identity.public_key {
                            return Err(denied());
                        }
                        devices::save_proof(
                            db,
                            owner,
                            request_id,
                            request.signed_at.timestamp_millis(),
                            evidence,
                        )?;
                    }
                    reply
                }
                Command::Progress { request_id } => {
                    stop(db, owner, request_id, None, now.timestamp(), true)?
                }
            };
            Ok(OwnerReply {
                version: 1,
                observed_at_ms: now.timestamp_millis(),
                owner: owner.into(),
                data,
            })
        };
        self.once_clock(request, clock, execute)
    }
}

fn device(db: &Connection, owner: &str, t: &Target) -> Result<Device> {
    if !t.valid() {
        return Err(denied());
    }
    devices::specific(db, owner, t)?.ok_or_else(denied)
}

fn confirm(db: &Connection, p: &Pairing, now: i64, read_only: bool) -> Result<Response> {
    let owner = &p.owner;
    if let Some(row) = devices::specific(db, owner, &p.target)? {
        if row.fingerprint != p.fingerprint() {
            return Err(denied());
        }
        return Ok(Response::Registration { device: row });
    }
    if read_only || !p.current(now) || devices::taken(db, &p.device_key)? {
        return Err(denied());
    }
    let rows = devices::inventory(db, owner)?;
    let previous = rows.iter().find(|row| row.target.id == p.target.id);
    let valid = match previous {
        Some(d) => {
            d.revoked_at.is_some()
                && d.target.generation.checked_add(1) == Some(p.target.generation)
        }
        None => p.target.generation == 1 && rows.len() < MAX_DEVICES,
    };
    if !valid {
        return Err(denied());
    }
    let proof = serde_json::to_string(p).map_err(|_| invalid("invalid pairing"))?;
    if !devices::insert(db, p, &proof, now)? {
        return Err(denied());
    }
    Ok(Response::Registration {
        device: device(db, owner, &p.target)?,
    })
}

fn stop(
    db: &Connection,
    owner: &str,
    id: &str,
    scope: Option<&Scope>,
    now: i64,
    copy: bool,
) -> Result<Response> {
    if !is_lower_hex(id, 32) {
        return Err(invalid("invalid stop request ID"));
    }
    let encode =
        |scope: &Scope| serde_json::to_string(scope).map_err(|_| invalid("invalid device scope"));
    let (revision, original) = if let Some((prior, rev)) = devices::stop(db, owner, id)? {
        if let Some(requested) = scope
            && encode(requested)? != prior
        {
            return Err(conflict("different stop target"));
        }
        (rev, serde_json::from_str(&prior).map_err(|_| denied())?)
    } else {
        if copy {
            return Err(denied());
        }
        let scope = scope.ok_or_else(denied)?;
        let mut devices = match scope {
            Scope::All => devices::inventory(db, owner)?,
            Scope::One { target } => vec![device(db, owner, target)?],
        };
        devices.retain(|d| d.revoked_at.is_none());
        if devices.is_empty() {
            return Err(denied());
        }
        let next = devices::revision(db, owner)?
            .checked_add(1)
            .ok_or_else(denied)?;
        devices::save_stop(db, owner, id, &encode(scope)?, next, now, &devices)?;
        (next, scope.clone())
    };
    Ok(Response::Stop {
        request_id: id.into(),
        scope: original,
        revision,
        targets: devices::targets(db, owner, id)?,
    })
}
