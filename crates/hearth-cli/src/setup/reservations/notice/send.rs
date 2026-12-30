use super::*;

struct Queued {
    barrier: String,
    raw: String,
}

impl Queued {
    fn checked(&self, book: &Book, host: &Host, gate: &impl Enforcer) -> Result<Notice> {
        book.same_authority(gate)?;
        if self.raw.len() > 65536 {
            return Err(Fault::InvalidResponse);
        }
        let item: Notice = decode(&self.raw)?;
        if encode(&item)? != self.raw {
            return Err(Fault::Conflict);
        }
        item.verify(book, host, &self.barrier)?;
        Ok(item)
    }
}

impl Book {
    pub(in super::super) fn same_authority(&self, gate: &impl Enforcer) -> Result<()> {
        if gate.host_directory().canonicalize()? != self.root
            || gate.exclusive_pool() != Some(self.pool)
        {
            return Err(Fault::Unavailable);
        }
        Ok(())
    }

    fn next_stop(&self, host: &Host, gate: &impl Enforcer) -> Result<Option<Queued>> {
        let tx = rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        self.same_authority(gate)?;
        let key = encode(host)?;
        let candidate = tx
            .query_row(
                "SELECT barrier,record FROM stop_outbox
            WHERE execution=?1 AND host=?2 AND sent=0 ORDER BY turns,rowid LIMIT 1",
                params![host.device.execution, key],
                |row| {
                    Ok(Queued {
                        barrier: row.get(0)?,
                        raw: row.get(1)?,
                    })
                },
            )
            .optional()?;
        if let Some(item) = &candidate
            && tx.execute(
                "UPDATE stop_outbox SET turns=
                (SELECT MAX(turns)+1 FROM stop_outbox WHERE execution=?2 AND sent=0)
                WHERE barrier=?1 AND execution=?2 AND host=?3 AND sent=0",
                params![item.barrier, host.device.execution, key],
            )? != 1
        {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(candidate)
    }

    pub fn forward_stop(
        &self,
        gate: &impl Enforcer,
        home: &Broker,
        host: &Host,
    ) -> Result<Option<bool>> {
        let Some(queued) = self.next_stop(host, gate)? else {
            return Ok(None);
        };
        let item = queued.checked(self, host, gate)?;
        let frozen = &item.stop;
        if !home
            .matches_managed_stop(&frozen.barrier, frozen.floor, frozen.stopped)
            .map_err(|_| Fault::Unavailable)?
        {
            return Err(Fault::InvalidResponse);
        }
        let accepted = home
            .record_managed_stop(host, &frozen.barrier.request, &item.proof)
            .map_err(|_| Fault::Unavailable)?;
        let tx = rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        queued.checked(self, host, gate)?;
        let args = params![
            queued.barrier,
            host.device.execution,
            encode(host)?,
            queued.raw
        ];
        tx.execute(
            "UPDATE stop_outbox SET sent=1 WHERE barrier=?1 AND execution=?2 AND host=?3
            AND record=?4 AND sent=0",
            args,
        )?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM stop_outbox WHERE barrier=?1
            AND execution=?2 AND host=?3 AND record=?4 AND sent=1)",
            args,
            |row| row.get::<_, bool>(0),
        )? {
            return Err(Fault::Conflict);
        }
        tx.commit()?;
        Ok(Some(accepted))
    }
}
