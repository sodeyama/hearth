use super::*;
use hearth_client::{
    capacity::Notice,
    document::{Signed, decode},
};

pub(super) struct Head {
    pub generation: String,
    pub revision: u32,
    pub sequence: u32,
    pub session: String,
    pub stop: u32,
    pub observed: i64,
    pub expires: i64,
    pub cutoff: i64,
    pub reference: String,
    raw: Option<Vec<u8>>,
}

impl Head {
    pub(super) fn read(db: &Connection, execution: &str, audience: &str) -> Result<Option<Self>> {
        Ok(db
            .query_row(
                "SELECT generation,revision,sequence,session,stop_revision,observed_ms,expires_ms,
            cutoff_ms,reference,notice FROM capacity_heads WHERE execution=?1 AND audience=?2",
                params![execution, audience],
                |r| {
                    Ok(Self {
                        generation: r.get(0)?,
                        revision: r.get(1)?,
                        sequence: r.get(2)?,
                        session: r.get(3)?,
                        stop: r.get(4)?,
                        observed: r.get(5)?,
                        expires: r.get(6)?,
                        cutoff: r.get(7)?,
                        reference: r.get(8)?,
                        raw: r.get(9)?,
                    })
                },
            )
            .optional()?)
    }

    pub(super) fn live(&self, t: &Stamp, execution: &str, audience: &Audience) -> Option<Notice> {
        if self.session != t.session
            || self.cutoff <= t.mono
            || self.expires <= t.now
            || self.observed > t.now
        {
            return None;
        }
        self.stored(execution, audience)
    }

    fn stored(&self, execution: &str, audience: &Audience) -> Option<Notice> {
        let stored: Signed<Notice> = decode(self.raw.as_deref()?).ok()?;
        if !stored.current(self.observed) {
            return None;
        }
        let n = stored.body;
        (n.host.device.execution == execution
            && &n.audience == audience
            && n.generation == self.generation
            && n.revision == self.revision
            && n.sequence == self.sequence
            && n.observed_ms == self.observed
            && self.observed < self.expires
            && self.expires <= n.expires_ms
            && self.reference == n.reference()
            && n.disclosure.is_some())
        .then_some(n)
    }

    fn next(&self, n: &Notice, t: &Stamp, stop: u32) -> Result<()> {
        if self.sequence >= n.sequence
            || (n.disclosure.is_some() && self.observed > n.observed_ms)
            || self.revision > n.revision
        {
            return Err(denied());
        }
        if n.disclosure.is_none() {
            let original = self
                .stored(&n.host.device.execution, &n.audience)
                .ok_or_else(denied)?;
            if original.host != n.host || self.revision.checked_add(1) != Some(n.revision) {
                return Err(denied());
            }
            return Ok(());
        }
        let old = self
            .live(t, &n.host.device.execution, &n.audience)
            .ok_or_else(denied)?;
        if old.host != n.host
            || self.stop != stop
            || n.revision != self.revision
            || !n
                .disclosure
                .as_ref()
                .is_some_and(|d| old.disclosure.is_some_and(|v| d.same_permission(&v)))
        {
            return Err(denied());
        }
        Ok(())
    }
}

impl Broker {
    pub fn update_capacity(&self, doc: &Signed<Notice>) -> Result<bool> {
        self.transact(|db| {
            let t = self.directory_time(Utc::now().timestamp_millis())?;
            self.local_update(db, doc, &t)
        })
    }

    pub(in crate::broker::managed) fn local_update(
        &self,
        db: &Connection,
        doc: &Signed<Notice>,
        t: &Stamp,
    ) -> Result<bool> {
        if doc.body.audience.agreement.is_some() && doc.body.disclosure.is_some() {
            return Err(denied());
        }
        self.update(db, doc, t)
    }

    pub(super) fn update(&self, db: &Connection, doc: &Signed<Notice>, t: &Stamp) -> Result<bool> {
        let n = &doc.body;
        if !doc.current(t.now) {
            return Err(denied());
        }
        self.provisioned(db, &n.host.owner)?;
        let execution = &n.host.device.execution;
        let to = n.audience.reference();
        let old = Head::read(db, execution, &to)?;
        let reference = n.reference();
        if old.as_ref().is_some_and(|v| v.reference == reference) {
            return Ok(false);
        }
        let previous = old.as_ref().filter(|h| h.generation == n.generation);
        let mut expires = n.expires_ms;
        let bytes;
        let stop;
        if let Some(d) = &n.disclosure {
            let (device, enrolled) = self.verify_binding(db, &n.host)?;
            if enrolled > n.observed_ms
                || !device.fresh(t.now / 1000)
                || device.stop_revision != device.closed_through
                || !self.config.approved_runtimes.contains(&d.runtime)
            {
                return Err(denied());
            }
            expires = expires.min(device_end_ms(&device)?);
            if expires <= t.now {
                return Err(denied());
            }
            bytes = Some(serde_json::to_vec(doc).map_err(|_| denied())?);
            stop = device.stop_revision;
        } else {
            bytes = None;
            stop = match previous {
                Some(head) => head.stop,
                None => self.verify_binding(db, &n.host)?.0.stop_revision,
            };
        }

        if let Some(head) = previous {
            head.next(n, t, stop)?;
        } else {
            let high = old.as_ref().map_or(0, |h| h.revision);
            let cancel = n.disclosure.is_none();
            let expected = if cancel {
                high.checked_add(2)
            } else {
                high.checked_add(1)
            };
            let sequence_ok = if cancel {
                n.sequence > 1
            } else {
                n.sequence == 1
            };
            if !sequence_ok || expected!=Some(n.revision) || !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM capacity_challenges WHERE execution=?1 AND audience=?2
                AND session=?3 AND generation=?4 AND issued_ms<=?5 AND issued_ms>?6 AND cutoff_ms>?7 AND (?9 OR stop_revision=?8))",
                params![execution,to,t.session,n.generation,n.observed_ms,t.now-LIFETIME_MS,t.mono,stop,cancel],
                |r|r.get::<_,bool>(0))? {return Err(denied());}
            if old.is_none()
                && db.query_row(
                    "SELECT COUNT(*) FROM capacity_heads WHERE execution=?1",
                    [execution],
                    |r| r.get::<_, u32>(0),
                )? >= 256
            {
                return Err(denied());
            }
        }
        if previous.is_none() || n.disclosure.is_none() {
            db.execute(
                "DELETE FROM capacity_challenges WHERE execution=?1 AND audience=?2",
                params![execution, to],
            )?;
        }
        let cutoff = t.mono.checked_add(expires - t.now).ok_or_else(denied)?;
        db.execute("INSERT INTO capacity_heads(execution,audience,session,generation,revision,sequence,
            stop_revision,observed_ms,expires_ms,cutoff_ms,reference,notice)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)
            ON CONFLICT(execution,audience) DO UPDATE SET session=excluded.session,generation=excluded.generation,
            revision=excluded.revision,sequence=excluded.sequence,stop_revision=excluded.stop_revision,
            observed_ms=excluded.observed_ms,expires_ms=excluded.expires_ms,cutoff_ms=excluded.cutoff_ms,
            reference=excluded.reference,notice=excluded.notice",params![execution,to,t.session,n.generation,
            n.revision,n.sequence,stop,n.observed_ms,expires,cutoff,reference,bytes])?;
        Ok(true)
    }
}
