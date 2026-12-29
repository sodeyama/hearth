use super::*;
use head::Head;
use hearth_client::capacity::{Browse, Entry, PAGE_SIZE, Page, Reply, Selection};

pub(super) fn limit(db: &Connection, account: &Account, t: &Stamp) -> Result<()> {
    let id = Audience {
        viewer: account.clone(),
        agreement: None,
    }
    .reference();
    let ok = db.execute(
        "INSERT INTO capacity_polls(viewer,begins_ms,polls) VALUES(?1,?2,1)
        ON CONFLICT(viewer) DO UPDATE SET
          polls=CASE WHEN begins_ms<=?3 THEN 1 ELSE polls+1 END,
          begins_ms=CASE WHEN begins_ms<=?3 THEN ?2 ELSE begins_ms END
        WHERE begins_ms<=?2 AND (begins_ms<=?3 OR polls<120)",
        params![id, t.now, t.now - 60_000],
    )?;
    if ok != 1 {
        return Err(denied());
    }
    Ok(())
}

impl Broker {
    pub fn read_capacity(&self, viewer: &Account, q: &Browse) -> Result<Reply> {
        self.transact(|db| {
            let t = self.directory_time(Utc::now().timestamp_millis())?;
            let reply = self.local_capacity(db, viewer, q, &t)?;
            let end = self.directory_time(Utc::now().timestamp_millis())?;
            if end.session != t.session || !reply.answers(q, end.now) {
                return Err(denied());
            }
            Ok(reply)
        })
    }

    pub(in crate::broker::managed) fn local_capacity(
        &self,
        db: &Connection,
        viewer: &Account,
        q: &Browse,
        t: &Stamp,
    ) -> Result<Reply> {
        if &q.audience.viewer != viewer || q.audience.agreement.is_some() || !q.current(t.now) {
            return Err(denied());
        }
        self.provisioned(db, viewer)?;
        self.issue_capacity(db, q, t, i64::MAX)
    }

    pub(super) fn issue_capacity(
        &self,
        db: &Connection,
        q: &Browse,
        t: &Stamp,
        until: i64,
    ) -> Result<Reply> {
        let signing = self.control_key.as_ref().ok_or_else(denied)?;
        if !q.current(t.now)
            || q.issuer.key != signing.public_key()
            || q.issuer.domain != self.config.domain
            || until <= t.now
        {
            return Err(denied());
        }
        limit(db, &q.audience.viewer, t)?;
        let (from, only) = match &q.selection {
            Selection::Page { after } => (after.as_deref().unwrap_or(""), None),
            Selection::Exact { slot } => ("", Some(slot.as_str())),
        };
        let mut stmt=db.prepare_cached("SELECT h.execution,h.generation FROM capacity_heads h
            JOIN managed_bindings b ON b.execution=h.execution
            JOIN owner_devices d ON d.id=b.device AND d.generation=b.generation AND d.owner=b.owner
            JOIN members m ON m.id=b.owner
            WHERE h.audience=?1 AND h.session=?2 AND h.generation>?3 AND (?4 IS NULL OR h.generation=?4)
             AND h.notice IS NOT NULL AND h.expires_ms>?5 AND h.cutoff_ms>?6 AND m.suspended=0
             AND d.revoked_s IS NULL AND d.stop_revision=h.stop_revision AND d.closed_through=d.stop_revision
             AND d.last_seen_s>?7 AND d.last_seen_s<=?8 ORDER BY h.generation")?;
        let audience = q.audience.reference();
        let mut cursor = stmt.query(params![
            audience,
            t.session,
            from,
            only,
            t.now,
            t.mono,
            t.now / 1000 - hearth_client::device::FRESH,
            t.now / 1000
        ])?;
        let mut rows: Vec<Entry> = Vec::new();
        let mut next = None;
        while let Some(r) = cursor.next()? {
            let execution = r.get::<_, String>(0)?;
            let Some(h) = Head::read(db, &execution, &audience)? else {
                continue;
            };
            if r.get::<_, String>(1)? != h.generation {
                continue;
            }
            let Some(entry) = self.visible(db, &h, &execution, q, t, until)? else {
                continue;
            };
            if rows.len() == PAGE_SIZE {
                next = rows.last().map(|r| r.slot.clone());
                break;
            }
            rows.push(entry);
        }
        let page = Page { rows, next };
        let seal = page
            .seal(q, t.now)
            .ok_or_else(denied)?
            .sign(signing)
            .map_err(|_| denied())?;
        Ok(Reply { page, seal })
    }

    fn visible(
        &self,
        db: &Connection,
        h: &Head,
        execution: &str,
        q: &Browse,
        t: &Stamp,
        until: i64,
    ) -> Result<Option<Entry>> {
        let Some(n) = h.live(t, execution, &q.audience) else {
            return Ok(None);
        };
        let (device, enrolled) = match self.verify_binding(db, &n.host) {
            Ok(value) => value,
            Err(BrokerError::Unauthorized(_) | BrokerError::NotFound(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        let d = n.disclosure.ok_or_else(denied)?;
        if enrolled > n.observed_ms
            || h.stop != device.stop_revision
            || n.host.owner.guild != q.issuer
            || !self.config.approved_runtimes.contains(&d.runtime)
        {
            return Ok(None);
        }
        let device_end = device
            .last_seen
            .and_then(|v| v.checked_add(hearth_client::device::FRESH))
            .and_then(|v| v.checked_mul(1000))
            .ok_or_else(denied)?;
        let expires_ms = n
            .expires_ms
            .min(until)
            .min(device_end)
            .min(t.now.saturating_add(h.cutoff - t.mono));
        if expires_ms <= t.now {
            return Ok(None);
        }
        Ok(Some(Entry {
            owner: n.host.owner,
            slot: h.generation.clone(),
            revision: n.revision,
            sequence: n.sequence,
            observed_ms: n.observed_ms,
            expires_ms,
            disclosure: d,
        }))
    }
}
