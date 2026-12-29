use super::*;
#[cfg(test)]
mod tests;
use hearth_client::introduction::{
    Application, Choice, Decision, Guild as Home, Record, Signed, decode,
};
use rusqlite::{OptionalExtension, params};

pub(super) fn observe(db: &Connection, at: i64) -> Result<bool> {
    Ok(at > 0
        && db.execute(
            "INSERT INTO introduction_clock(slot,observed) VALUES(1,?1)
        ON CONFLICT(slot) DO UPDATE SET observed=excluded.observed
        WHERE observed<=excluded.observed",
            [at],
        )? == 1)
}

pub(super) fn after_observation<T>(
    db: &Connection,
    write: impl FnOnce() -> Result<T>,
) -> Result<Result<T>> {
    db.execute_batch("SAVEPOINT introduction_write")?;
    let result = write();
    if result.is_err() {
        db.execute_batch("ROLLBACK TO introduction_write")?;
    }
    db.execute_batch("RELEASE introduction_write")?;
    Ok(result)
}

fn bytes(record: &impl serde::Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(record).map_err(|_| invalid("invalid admission evidence"))
}

impl Broker {
    pub fn audience(&self) -> Vec<Home> {
        Self::audience_for(&self.config)
    }

    pub(crate) fn audience_for(config: &GuildConfig) -> Vec<Home> {
        let mut partners = config
            .peers
            .iter()
            .map(|p| Home {
                domain: p.domain.clone(),
                key: p.public_key.clone(),
            })
            .collect::<Vec<_>>();
        partners.sort_by(|a, b| a.domain.cmp(&b.domain));
        partners
    }

    pub(super) fn operator(&self) -> Result<SecretKey> {
        let key = broker_key(&self.config.data_dir)
            .map_err(|_| invalid("a broker signing key is required"))?;
        let public = key.public_key();
        if self.config.peers.iter().any(|p| p.public_key == public)
            || [&self.key, &self.control_key]
                .into_iter()
                .flatten()
                .any(|k| k.public_key() != public)
        {
            return Err(conflict("broker key changed or reserved"));
        }
        Ok(key)
    }

    pub(super) fn check_operator(&self, db: &Connection, home: &Home) -> Result<()> {
        self.check_authority(db)?;
        if !home.valid()
            || self.operator()?.public_key() != home.key
            || !store::devices::compatible(db, &home.domain, &home.key)?
            || store::devices::controller_taken(db, &home.key)?
        {
            return Err(conflict("different home or reserved key"));
        }
        Ok(())
    }

    pub fn admission_home(&self) -> Result<Home> {
        let _offline = self.offline()?;
        let home = Home {
            domain: self.config.domain.clone(),
            key: self.operator()?.public_key(),
        };
        self.transact(|db| self.check_operator(db, &home))?;
        Ok(home)
    }

    pub fn review_application(&self, request: &Signed<Application>) -> Result<bool> {
        self.review_at(request, || Utc::now().timestamp())
    }

    fn review_at(
        &self,
        request: &Signed<Application>,
        clock: impl FnOnce() -> i64,
    ) -> Result<bool> {
        let _offline = self.offline()?;
        let home = Home {
            domain: self.config.domain.clone(),
            key: self.operator()?.public_key(),
        };
        if !request.valid() || home != request.body.home {
            return Err(invalid(
                "cannot verify this application against the configured Guild",
            ));
        }
        self.transact(|db| {
            self.check_operator(db, &home)?;
            let now = clock();
            if !observe(db, now)? {
                return Err(conflict("clock moved backwards"));
            }
            Ok(request.body.live(now))
        })
    }

    pub fn decide_application(
        &self,
        request: &Signed<Application>,
        expected: &str,
        choice: Choice,
    ) -> Result<Signed<Decision>> {
        self.decide_at(request, expected, choice, Utc::now)
    }

    fn decide_at(
        &self,
        request: &Signed<Application>,
        expected: &str,
        choice: Choice,
        clock: impl FnOnce() -> DateTime<Utc>,
    ) -> Result<Signed<Decision>> {
        let _offline = self.offline()?;
        let key = self.operator()?;
        let app = &request.body;
        let home = Home {
            domain: self.config.domain.clone(),
            key: key.public_key(),
        };
        self.transact(|db| {
            if !request.valid() || app.home != home || app.reference() != expected {
                return Err(invalid(
                    "check the signed application, destination and reference",
                ));
            }
            let now = clock();
            let at = now.timestamp();
            self.check_operator(db, &home)?;
            let current = observe(db, at)?;
            let old: Option<(Vec<u8>, Vec<u8>)> = db
                .query_row(
                    "SELECT application,decision FROM member_decisions WHERE id=?1",
                    [&app.id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((original, stored)) = old {
                let observed = db.query_row(
                    "SELECT observed FROM introduction_clock WHERE slot=1",
                    [],
                    |r| r.get(0),
                )?;
                let reply: Signed<Decision> =
                    decode(&stored).map_err(|_| invalid("invalid stored decision"))?;
                if original != bytes(request)?
                    || reply.body.choice != choice
                    || !reply.matches(request, &home, &app.member_key, observed)
                {
                    return Ok(Err(conflict(
                        "application ID already decided or evidence invalid",
                    )));
                }
                return Ok(Ok(reply));
            }
            if !current || !app.live(at) {
                return Ok(Err(conflict(
                    "application expired, not yet valid or clock uncertain",
                )));
            }
            after_observation(db, || {
                self.first_audience(db)?;
                if !store::devices::bind(db, &home.domain, &home.key)? {
                    return Err(conflict("different home or reserved key"));
                }
                if choice == Choice::Approve {
                    if app.audience != self.audience() {
                        return Err(conflict("partner list changed, request a new application"));
                    }
                    let identity = Identity::new(&app.handle, &home.domain, &app.member_key);
                    if store::devices::taken(db, &identity.public_key)? {
                        return Err(conflict("member key already in use"));
                    }
                    self.register_member(db, identity, now)?;
                }
                let reply = Decision {
                    application: expected.to_owned(),
                    choice,
                    decided: at,
                }
                .sign(&key)
                .map_err(|_| invalid("cannot sign admission"))?;
                db.execute(
                    "INSERT INTO member_decisions(id,application,decision) VALUES(?1,?2,?3)",
                    params![app.id, bytes(request)?, bytes(&reply)?],
                )?;
                Ok(reply)
            })
        })?
    }
}
