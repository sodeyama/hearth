use super::*;
use super::{
    promise::{Hold, existing, time},
    provider::document,
};
use hearth_client::scoped::{Observation, PublicFile, Report};
use hearth_core::{ReportVerdict, judge_report};

struct Decision {
    verdict: ReportVerdict,
    next: Option<i64>,
    final_state: Option<Vec<u8>>,
}

struct Review<'a> {
    broker: &'a Broker,
    hold: &'a Hold,
    claim: Signed<Report>,
    reported: i64,
}

impl Review<'_> {
    fn judge(
        &self,
        signed: &Signed<Observation>,
        file: Option<PublicFile<'_>>,
        now: i64,
    ) -> Result<Decision> {
        let observer = &self.hold.observer;
        let artifact = &self.hold.receipt.body;
        let finding = signed
            .simulated_finding(
                &observer.key,
                artifact,
                &self.claim.body,
                file,
                self.reported,
                now,
            )
            .ok_or_else(denied)?;
        let reported = time(self.reported)?;
        let now = time(now)?;
        let verdict = judge_report(finding, reported, self.hold.escrow.deadline, now);
        let mut final_state = self.hold.clone();
        let ledger = &self.broker.ledger;
        match &verdict {
            ReportVerdict::CheckAgain { at, .. } => {
                let next = Some(at.timestamp_millis());
                return Ok(Decision {
                    verdict,
                    next,
                    final_state: None,
                });
            }
            ReportVerdict::Settle => ledger.settle_escrow(
                &mut final_state.balance,
                &mut final_state.escrow,
                &artifact.digest,
                reported,
                now,
            )?,
            ReportVerdict::Forfeit { .. } => {
                ledger.forfeit_escrow(&mut final_state.balance, &mut final_state.escrow, now)?
            }
        }
        Ok(Decision {
            verdict,
            next: None,
            final_state: Some(document(&final_state)?),
        })
    }

    fn apply(
        &self,
        db: &Connection,
        s: &Signed<Observation>,
        file: Option<PublicFile<'_>>,
        now: i64,
    ) -> Result<ReportVerdict> {
        let job = &self.hold.escrow.job_id;
        let raw = document(s)?;
        let reference = s.body.reference();
        let old = db
            .query_row(
                "SELECT proof,checked_ms,next_ms,settled FROM scoped_observations
            WHERE job=?1 AND reference=?2",
                params![job, reference],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                        r.get::<_, Option<Vec<u8>>>(3)?,
                    ))
                },
            )
            .optional()?;
        if let Some((proof, at, next, final_state)) = old {
            if proof != raw || at > now {
                return Err(denied());
            }
            let original = self.judge(s, file, at)?;
            if original.next != next || original.final_state != final_state {
                return Err(denied());
            }
            return Ok(original.verdict);
        }
        let last = db
            .query_row(
                "SELECT position,next_ms FROM scoped_observations
            WHERE job=?1 ORDER BY position DESC LIMIT 1",
                [job],
                |r| Ok((r.get::<_, u32>(0)?, r.get::<_, Option<i64>>(1)?)),
            )
            .optional()?;
        let position = match last {
            Some((n, Some(next))) if s.body.observed >= next => {
                n.checked_add(1).ok_or_else(denied)?
            }
            None => 1,
            _ => return Err(denied()),
        };
        let result = self.judge(s, file, now)?;
        db.execute("INSERT INTO scoped_observations(job,position,reference,proof,checked_ms,next_ms,settled)
            VALUES(?1,?2,?3,?4,?5,?6,?7)",params![job,position,reference,raw,now,result.next,result.final_state])?;
        Ok(result.verdict)
    }
}

impl Broker {
    pub fn observe_scoped_trial(
        &self,
        job: &str,
        s: &Signed<Observation>,
        file: Option<PublicFile<'_>>,
    ) -> Result<ReportVerdict> {
        self.observe_trial_at(job, s, file, || Utc::now().timestamp_millis())
    }

    pub(in crate::broker::managed) fn observe_trial_at(
        &self,
        job: &str,
        s: &Signed<Observation>,
        file: Option<PublicFile<'_>>,
        clock: impl FnMut() -> i64,
    ) -> Result<ReportVerdict> {
        self.timed_pair(self, clock, |pair, now| {
            let db = pair.home;
            let row = saved(db, job)?.ok_or_else(denied)?;
            self.check_operator(db, &row.file.requester().guild)?;
            let (hold, pinned) = existing(self, db, &row, now)?.ok_or_else(denied)?;
            let (raw, reported) = db
                .query_row(
                    "SELECT report,reported_ms FROM scoped_reports WHERE job=?1",
                    [job],
                    |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)),
                )
                .optional()?
                .ok_or_else(denied)?;
            let claim: Signed<Report> = decode(&raw).map_err(|_| denied())?;
            if claim.body.issued < pinned
                || reported > now
                || !claim.reported(&hold.receipt, &row.job, reported)
            {
                return Err(denied());
            }
            let review = Review {
                broker: self,
                hold: &hold,
                claim,
                reported,
            };
            Ok((review.apply(db, s, file, now)?, i64::MAX))
        })
    }
}
