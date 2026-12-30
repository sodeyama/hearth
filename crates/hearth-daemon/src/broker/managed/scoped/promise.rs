use super::*;
use super::{artifact::assemble, provider::document};
use chrono::DateTime;
use hearth_client::scoped::{Artifact, Fetch, Report};
use hearth_core::{Account as Balance, EscrowTerms, OpennessEscrow};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
pub(super) struct Hold {
    pub observer: Account,
    pub receipt: Signed<Artifact>,
    pub balance: Balance,
    pub escrow: OpennessEscrow,
}

pub(super) fn time(ms: i64) -> Result<DateTime<Utc>> {
    DateTime::from_timestamp_millis(ms).ok_or_else(denied)
}

fn independent(b: &Broker, db: &Connection, row: &Saved, observer: &Account) -> Result<()> {
    b.provisioned(db, observer)?;
    let d = row.job.draft();
    let author = &d.review.requester;
    let involved = std::iter::once(author)
        .chain(d.assignment.writers.iter())
        .any(|m| {
            m.key == observer.key
                || m.member
                    .split_once('@')
                    .zip(observer.member.split_once('@'))
                    .is_none_or(|((a, _), (b, _))| a.eq_ignore_ascii_case(b))
        });
    if involved
        || observer.guild != author.guild
        || d.operators.iter().any(|g| g.key == observer.key)
        || require_member(db, &observer.member)?.open_cases != 0
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM scoped_questions q
            JOIN scoped_samples s ON q.rehearsal=s.rehearsal
            JOIN scoped_choices c ON s.choice=c.reference WHERE c.job=?1 AND q.voter=?2)",
            params![row.job.id(), observer.member],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err(denied());
    }
    Ok(())
}

fn terms(
    b: &Broker,
    db: &Connection,
    row: &Saved,
    receipt: &Signed<Artifact>,
    observer: &Account,
    at: i64,
    now: i64,
) -> Result<Hold> {
    independent(b, db, row, observer)?;
    let d = row.job.draft();
    let who = &d.review.requester;
    let stored = db
        .query_row(
            "SELECT authorization,receipt,retrieved_ms FROM scoped_downloads
        WHERE job=?1 AND reference=?2 ORDER BY request LIMIT 1",
            params![row.job.id(), receipt.body.reference()],
            |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(denied)?;
    let request: Signed<Fetch> = decode(&stored.0).map_err(|_| denied())?;
    if !request.requested(who, &row.job, stored.2)
        || stored.1 != document(receipt)?
        || stored.2 != receipt.body.retrieved
        || at > receipt.body.deadline
    {
        return Err(denied());
    }
    let (bytes, end) = assemble(db, row, now)?;
    if end != receipt.body.completed || !receipt.confirms_download(&row.job, &bytes, at) {
        return Err(denied());
    }
    let mut balance = Balance::open(time(row.at)?);
    let mut escrow = b.ledger.lock_escrow(
        &mut balance,
        0.0,
        EscrowTerms {
            requester_id: &who.member,
            job_id: row.job.id(),
            collateral_ncu: d.quote.estimated_ncu * b.config.policy.escrow_multiplier,
            publish_target_uri: &d.artifact.publish_target,
            license: &d.metadata.license,
            publication_window_hours: d.artifact.publication_deadline_hours,
        },
        time(row.at)?,
    )?;
    escrow.start_publication_window(time(end)?);
    if escrow.deadline != Some(time(receipt.body.deadline)?) {
        return Err(denied());
    }
    Ok(Hold {
        observer: observer.clone(),
        receipt: receipt.clone(),
        balance,
        escrow,
    })
}

pub(super) fn existing(
    b: &Broker,
    db: &Connection,
    row: &Saved,
    now: i64,
) -> Result<Option<(Hold, i64)>> {
    let prior = db
        .query_row(
            "SELECT terms,pinned_ms FROM scoped_escrows WHERE job=?1",
            [row.job.id()],
            |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?;
    let Some((data, at)) = prior else {
        return Ok(None);
    };
    let hold: Hold = decode(&data).map_err(|_| denied())?;
    if at > now || terms(b, db, row, &hold.receipt, &hold.observer, at, now)? != hold {
        return Err(denied());
    }
    Ok(Some((hold, at)))
}

impl Broker {
    pub fn prepare_trial_publication(
        &self,
        job: &str,
        receipt: &Signed<Artifact>,
        observer: &Account,
    ) -> Result<bool> {
        self.timed_pair(
            self,
            || Utc::now().timestamp_millis(),
            |pair, now| {
                let db = pair.home;
                let row = saved(db, job)?.ok_or_else(denied)?;
                self.check_operator(db, &row.file.requester().guild)?;
                if let Some((hold, _)) = existing(self, db, &row, now)? {
                    if &hold.receipt != receipt || &hold.observer != observer {
                        return Err(denied());
                    }
                    return Ok((false, i64::MAX));
                }
                let lock = terms(self, db, &row, receipt, observer, now, now)?;
                db.execute(
                    "INSERT INTO scoped_escrows(job,terms,pinned_ms) VALUES(?1,?2,?3)",
                    params![job, document(&lock)?, now],
                )?;
                Ok((true, receipt.body.deadline.saturating_add(1)))
            },
        )
    }

    pub fn report_scoped_trial(
        &self,
        who: &Account,
        job: &str,
        claim: &Signed<Report>,
    ) -> Result<bool> {
        if !claim.authentic(&who.key) {
            return Err(denied());
        }
        self.timed_pair(
            self,
            || Utc::now().timestamp_millis(),
            |pair, now| {
                let db = pair.home;
                self.provisioned(db, who)?;
                let row = saved(db, job)?.ok_or_else(denied)?;
                if row.file.requester() != who {
                    return Err(denied());
                }
                let (hold, pinned) = existing(self, db, &row, now)?.ok_or_else(denied)?;
                let previous = db
                    .query_row(
                        "SELECT report,reported_ms FROM scoped_reports WHERE job=?1",
                        [job],
                        |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)),
                    )
                    .optional()?;
                let at = previous.as_ref().map_or(now, |v| v.1);
                if at > now
                    || claim.body.issued < pinned
                    || !claim.reported(&hold.receipt, &row.job, at)
                {
                    return Err(denied());
                }
                let data = document(claim)?;
                if let Some((old, _)) = previous {
                    if data != old {
                        return Err(denied());
                    }
                    return Ok((false, i64::MAX));
                }
                db.execute(
                    "INSERT INTO scoped_reports(job,report,reported_ms) VALUES(?1,?2,?3)",
                    params![job, data, now],
                )?;
                Ok((true, hold.receipt.body.deadline.saturating_add(1)))
            },
        )
    }
}
