use super::*;
use crate::setup::{private, store::Store};
use hearth_client::{
    document::{Record, Signed},
    managed::{
        OwnerPlan,
        trial::{Admission, Intent, Review, Support},
    },
};
use rusqlite::{TransactionBehavior, params};

mod recovery;
#[cfg(test)]
mod tests;
pub use recovery::Tracked;

pub(super) const TABLE: &str = "CREATE TABLE IF NOT EXISTS trial_sends(
    draft TEXT PRIMARY KEY REFERENCES managed_proposals(draft),
    job TEXT NOT NULL UNIQUE,
    request TEXT NOT NULL UNIQUE,
    owner TEXT NOT NULL,
    member_key TEXT NOT NULL,
    controller TEXT NOT NULL,
    digest TEXT NOT NULL UNIQUE,
    bytes BLOB NOT NULL CHECK(length(bytes) BETWEEN 1 AND 524288),
    receipt BLOB CHECK(length(receipt) BETWEEN 1 AND 16384)
) STRICT;";

impl Proposal {
    fn review(&self, route: &Route) -> Result<Review> {
        Ok(Review {
            proposal: self.id().into(),
            revision: route.revision,
            prepared_ms: self
                .prepared()
                .checked_mul(1000)
                .ok_or(Fault::Unavailable)?,
            deadline_ms: self.expires().checked_mul(1000).ok_or(Fault::Unavailable)?,
        })
    }

    fn subject(&self, route: &Route, inbox: &Path, plan: &OwnerPlan) -> Result<()> {
        let preview = self.inspect(route, inbox, self.id())?;
        let inv: Inventory = store::decode(&self.body.inventory)?;
        let original: Proposal = private::read(
            &inbox.join(format!("managed-{}.json", self.id())),
            800 * 1024,
        )?;
        if original != *self
            || inv.salt != plan.salt
            || plan.order.body.requester != preview.owner
            || plan.order.body.job != preview.job
            || plan.order.body.manifest != preview.manifest_sha256
            || plan
                .offers
                .iter()
                .map(|o| &o.body.device)
                .ne(preview.selected.iter())
        {
            return Err(Fault::Unavailable);
        }
        Ok(())
    }

    pub fn preview_trial(&self, route: &Route, inbox: &Path, plan: &OwnerPlan) -> Result<Intent> {
        self.subject(route, inbox, plan)?;
        if self.state(route, inbox)? != ReviewState::Pending {
            return Err(Fault::Unavailable);
        }
        Intent::prepare(
            plan,
            self.review(route)?,
            store::id()?,
            chrono::Utc::now().timestamp_millis(),
        )
        .ok_or(Fault::Unavailable)
    }
}

pub struct Approval<'a> {
    pub proposal: &'a Proposal,
    pub route: &'a Route,
    pub inbox: &'a Path,
    pub plan: OwnerPlan,
    pub intent: Intent,
    pub support: Vec<Signed<Support>>,
    pub confirmation: &'a str,
}
impl Approval<'_> {
    pub fn commit(self) -> Result<Admission> {
        let mut db = Store::open(&store::home()?, false)?;
        self.commit_in(&mut db)
    }

    fn commit_in(self, db: &mut Store) -> Result<Admission> {
        let tx = db
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let p = self.proposal;
        let route = self.route;
        p.subject(route, self.inbox, &self.plan)?;
        if self.intent.review != p.review(route)? || self.intent.reference() != self.confirmation {
            return Err(Fault::Unavailable);
        }
        let creds = Credentials::load(&route.identity).map_err(|_| Fault::Unavailable)?;
        if creds.identity != route.owner {
            return Err(Fault::Unavailable);
        }
        let now = chrono::Utc::now().timestamp_millis();
        if p.retained(&tx, route, now.div_euclid(1000))? != ReviewState::Pending {
            tx.commit()?;
            return Err(Fault::Unavailable);
        }
        let doc = Admission::approve(
            self.intent,
            self.plan,
            self.support,
            self.confirmation,
            &creds.key,
            now,
        )
        .ok_or(Fault::Unavailable)?;
        let bytes = doc.verified_bytes().ok_or(Fault::Unavailable)?;
        let i = doc.intent();
        let digest = hearth_client::auth::sha256_hex(&bytes);
        if tx.execute(
            "INSERT INTO trial_sends(draft,job,request,owner,member_key,controller,digest,bytes)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                p.id(),
                i.job,
                i.request,
                i.owner.member,
                i.owner.key,
                i.owner.guild.key,
                digest,
                bytes
            ],
        )? != 1
        {
            return Err(Fault::Unavailable);
        }
        tx.commit()?;
        let after = chrono::Utc::now().timestamp_millis();
        if !(now..i.expires).contains(&after) {
            return Err(Fault::Unavailable);
        }
        Ok(doc)
    }
}
