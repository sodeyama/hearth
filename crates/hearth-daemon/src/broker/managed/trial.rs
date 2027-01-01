use super::*;
pub(super) mod allocation;
mod distribution;
pub(super) mod history;
use hearth_client::{
    auth::sha256_hex,
    document::{self, Signed},
    managed::trial::{Admission, Answer, Inquiry, Receipt},
};

type Saved = (
    Vec<u8>,
    Vec<u8>,
    Option<String>,
    i64,
    String,
    String,
    String,
    String,
);

fn prior(
    db: &Connection,
    owner: &Account,
    request: &str,
    digest: &str,
) -> Result<Option<Signed<Receipt>>> {
    let saved:Option<Saved>=db.query_row(
        "SELECT submitted,receipt,confirmed_order,decided_ms,digest,job,proposal,order_id FROM trial_admissions
        WHERE member=?1 AND member_key=?2 AND request=?3",
        params![owner.member,owner.key,request],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?))
    ).optional()?;
    let Some((bytes, proof, order, at, original, job, proposal, order_id)) = saved else {
        return Ok(None);
    };
    if original != digest || sha256_hex(&bytes) != original {
        return Err(conflict("different admission for this reference"));
    }
    let doc = Admission::decode(&bytes).ok_or_else(denied)?;
    let r: Signed<Receipt> = document::decode(&proof).map_err(|_| denied())?;
    let i = doc.intent();
    if i.owner != *owner
        || i.request != request
        || i.job != job
        || i.review.proposal != proposal
        || doc.plan.order.body.id != order_id
        || r.body.recorded_ms != at
        || order.as_ref() != r.body.admitted.then_some(&i.order)
        || !r.matches(&doc)
    {
        return Err(denied());
    }
    if let Some(reference) = order
        && archive::archive(db, &reference)?.plan != doc.plan
    {
        return Err(denied());
    }
    Ok(Some(r))
}

pub(super) fn dedicated(db: &Connection, offer: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM managed_candidates c
        JOIN trial_admissions t ON t.confirmed_order=c.approval WHERE c.offer=?1)",
        [offer],
        |row| row.get(0),
    )?)
}

impl Broker {
    pub fn admit_trial(&self, doc: &Admission) -> Result<Signed<Receipt>> {
        self.admit_trial_at(doc, || chrono::Utc::now().timestamp_millis())
    }

    pub(super) fn admit_trial_at(
        &self,
        doc: &Admission,
        mut clock: impl FnMut() -> i64,
    ) -> Result<Signed<Receipt>> {
        let raw = doc.verified_bytes().ok_or_else(denied)?;
        let digest = sha256_hex(&raw);
        let i = doc.intent();
        let owner = &i.owner;
        self.transact(|db|{
            let member = self.enrolled_member(db, owner)?;
            if let Some(original) = prior(db, owner, &i.request, &digest)? {
                return Ok(original);
            }
            eligible_member(&member)?;
            let key=self.control_key.as_ref().ok_or_else(denied)?;
            let at=clock();
            if at<doc.approval.body.approved_ms{return Err(denied());}
            db.execute_batch("SAVEPOINT admission")?;
            let until=match self.first_trial(db,doc,at){
                Ok(deadline)=>Some(deadline),
                Err(BrokerError::Unauthorized(_))=>None,
                Err(e)=>return Err(e),
            };
            let decided=clock();
            if decided<at{return Err(denied());}
            let admitted=until.is_some_and(|deadline|decided<deadline);
            if !admitted{db.execute_batch("ROLLBACK TO admission")?;}
            db.execute_batch("RELEASE admission")?;
            let receipt=Receipt{request:i.request.clone(),admission:digest.clone(),job:i.job.clone(),admitted,recorded_ms:decided}
              .sign(key).map_err(|_|denied())?;
            let bytes=serde_json::to_vec(&receipt).map_err(|_|denied())?;
            stored_one(db.execute("INSERT INTO trial_admissions
                (member,member_key,request,version,proposal,job,digest,submitted,confirmed_order,decided_ms,receipt,order_id)
                 VALUES(?1,?2,?3,1,?4,?5,?6,?7,?8,?9,?10,?11)",
                params![owner.member,owner.key,i.request,i.review.proposal,i.job,digest,raw,admitted.then_some(&i.order),decided,bytes,doc.plan.order.body.id])?)?;
            Ok(receipt)
        })
    }

    fn first_trial(&self, db: &Connection, doc: &Admission, at: i64) -> Result<i64> {
        let i = doc.intent();
        if !(i.issued..i.expires).contains(&at)
            || db.query_row(
                "SELECT EXISTS(SELECT 1 FROM trial_admissions WHERE job=?1 OR
                 (member=?2 AND member_key=?3 AND (proposal=?4 OR order_id=?5))
              UNION ALL SELECT 1 FROM managed_jobs WHERE job=?1
              UNION ALL SELECT 1 FROM managed_orders WHERE request=?5)",
                params![
                    i.job,
                    i.owner.member,
                    i.owner.key,
                    i.review.proposal,
                    doc.plan.order.body.id
                ],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(denied());
        }
        let job = doc.plan.verified().ok_or_else(denied)?;
        self.check_owner_job(db, &job)?;
        let mut until = i.expires;
        for offer in &doc.plan.offers {
            if db.query_row(
                "SELECT EXISTS(SELECT 1 FROM managed_candidates WHERE offer=?1)",
                [offer.body.reference()],
                |row| row.get::<_, bool>(0),
            )? {
                return Err(denied());
            }
            let permission = queue::permission(db, &offer.body.reference())?;
            let (row, installed) =
                self.check_offer_with_bid_error(db, &permission, inconsistent)?;
            if !row.fresh(at.div_euclid(1000)) || installed > i.issued {
                return Err(denied());
            }
            let expires = row
                .last_seen
                .and_then(|t| t.checked_add(hearth_client::device::FRESH))
                .and_then(|t| t.checked_mul(1000))
                .ok_or_else(denied)?;
            until = until.min(expires);
        }
        self.install_job(db, &doc.plan, &job, || at)?
            .then_some(until)
            .ok_or_else(denied)
    }

    pub fn lookup_trial(&self, query: &Signed<Inquiry>) -> Result<Signed<Answer>> {
        self.lookup_trial_at(query, || chrono::Utc::now().timestamp_millis())
    }
    pub(super) fn lookup_trial_at(
        &self,
        query: &Signed<Inquiry>,
        clock: impl FnOnce() -> i64,
    ) -> Result<Signed<Answer>> {
        self.transact(|db| {
            let at = clock();
            if !query.current(at) {
                return Err(denied());
            }
            let q = &query.body;
            let member = self.enrolled_member(db, &q.owner)?;
            let receipt = prior(db, &q.owner, &q.request, &q.admission)?;
            if receipt.is_none() {
                eligible_member(&member)?;
            }
            if receipt.as_ref().is_some_and(|r| r.body.recorded_ms > at) {
                return Err(denied());
            }
            Answer {
                inquiry: q.reference(),
                receipt,
                issued: at,
            }
            .sign(self.control_key.as_ref().ok_or_else(denied)?)
            .map_err(|_| denied())
        })
    }
}
