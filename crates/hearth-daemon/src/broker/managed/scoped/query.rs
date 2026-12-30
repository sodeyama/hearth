use super::*;
use hearth_client::scoped::{Inspect, Lookup, Page, Status};

fn visible(db: &Connection, caller: &Account, lookup: &Lookup) -> Result<Vec<String>> {
    let (stmt, arg) = match lookup {
        Lookup::List { after } => (
            "SELECT job FROM scoped_jobs
            WHERE owner=?1 AND member_key=?2 AND broker_key=?3 AND job>?4 ORDER BY job LIMIT 65",
            after,
        ),
        Lookup::Show { job } => (
            "SELECT job FROM scoped_jobs
            WHERE owner=?1 AND member_key=?2 AND broker_key=?3 AND job=?4",
            job,
        ),
    };
    let mut q = db.prepare_cached(stmt)?;
    Ok(q.query_map(
        params![caller.member, caller.key, caller.guild.key, arg],
        |r| r.get(0),
    )?
    .collect::<rusqlite::Result<_>>()?)
}

impl Broker {
    pub fn scoped_read(&self, caller: &Account, query: &Signed<Inspect>) -> Result<Page> {
        self.scoped_read_at(caller, query, || Utc::now().timestamp_millis())
    }

    pub(in crate::broker::managed) fn scoped_read_at(
        &self,
        caller: &Account,
        query: &Signed<Inspect>,
        clock: impl Fn() -> i64,
    ) -> Result<Page> {
        self.transact(|db| {
            let start = clock();
            if !query.asked(caller, start) {
                return Err(denied());
            }
            self.provisioned(db, caller)?;
            let target = &query.body.target;
            let keys = visible(db, caller, target)?;
            let next = (keys.len() > 64).then(|| keys[63].clone());
            let mut rows = Vec::new();
            let mut file = None;
            for id in keys.into_iter().take(64) {
                let s = saved(db, &id)?.ok_or_else(denied)?;
                if s.file.requester() != caller || s.at > start {
                    return Err(denied());
                }
                rows.push(Status {
                    job: id,
                    review: s.file.stage.body.review.clone(),
                    recorded_ms: s.at,
                    closed: s.closed.is_some(),
                });
                if matches!(target, Lookup::Show { .. }) {
                    file = Some(s.file);
                }
            }
            let finish = clock();
            if finish < start || !query.asked(caller, finish) {
                return Err(denied());
            }
            Ok(Page { rows, next, file })
        })
    }
}
