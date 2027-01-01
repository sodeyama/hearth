use super::*;
use hearth_client::managed::trial::{Answer, Inquiry, Receipt};
use rusqlite::{OptionalExtension, Transaction, params};

pub struct Tracked<'a> {
    pub draft: &'a str,
    pub route: &'a Route,
}

type Saved = (String, String, String, Vec<u8>, Option<Vec<u8>>);

impl Tracked<'_> {
    pub(in crate::setup::owner::proposal) fn review_state(
        &self,
        tx: &Transaction<'_>,
    ) -> Result<ReviewState> {
        let (_, _, receipt) = self.load(tx)?;
        Ok(Self::state_of(receipt))
    }

    fn state_of(receipt: Option<Signed<Receipt>>) -> ReviewState {
        match receipt {
            Some(value) if value.body.admitted => ReviewState::TrialAdmitted,
            Some(_) => ReviewState::TrialRefused,
            None => ReviewState::TrialRecorded,
        }
    }

    pub fn previous_state(&self, proposal: &Proposal, inbox: &Path) -> Result<ReviewState> {
        let mut db = Store::open(&store::home()?, false)?;
        let tx = db.conn.transaction()?;
        let (doc, _, receipt) = self.load(&tx)?;
        let review = &doc.intent().review;
        if self.draft != proposal.id() || review.revision >= self.route.revision {
            return Err(Fault::Unavailable);
        }
        let original = Route {
            revision: review.revision,
            ..self.route.clone()
        };
        proposal.subject(&original, inbox, &doc.plan)?;
        if proposal.review(&original)?!=*review || !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM managed_proposals WHERE draft=?1 AND seal=?2 AND rejected=0)",
            params![self.draft,proposal.seal],|r|r.get::<_,bool>(0))?{
            return Err(Fault::Unavailable);
        }
        tx.commit()?;
        Ok(Self::state_of(receipt))
    }
    fn load(
        &self,
        tx: &Transaction<'_>,
    ) -> Result<(Admission, Credentials, Option<Signed<Receipt>>)> {
        let route = self.route;
        registry::check_route(tx, route)?;
        let c = Credentials::load(&route.identity).map_err(|_| Fault::Unavailable)?;
        if c.identity != route.owner {
            return Err(Fault::Unavailable);
        }
        let record: Saved = tx
            .query_row(
                "SELECT request,job,digest,bytes,receipt FROM trial_sends
            WHERE draft=?1 AND owner=?2 AND member_key=?3 AND controller=?4",
                params![
                    self.draft,
                    route.owner.canonical_id(),
                    route.owner.public_key,
                    route.pin
                ],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?
            .ok_or(Fault::Unavailable)?;
        let (request, job, digest, bytes, proof) = record;
        let doc = Admission::decode(&bytes).ok_or(Fault::InvalidResponse)?;
        let i = doc.intent();
        if i.request != request
            || i.job != job
            || i.review.proposal != self.draft
            || i.owner.guild.domain != route.owner.guild_domain
            || i.owner.guild.key != route.pin
            || i.owner.key != route.owner.public_key
            || i.owner.member != route.owner.canonical_id()
            || digest != hearth_client::auth::sha256_hex(&bytes)
        {
            return Err(Fault::InvalidResponse);
        }
        let known: Option<Signed<Receipt>> = proof
            .as_deref()
            .map(hearth_client::document::decode)
            .transpose()
            .map_err(|_| Fault::InvalidResponse)?;
        if known.as_ref().is_some_and(|r| !r.matches(&doc)) {
            return Err(Fault::InvalidResponse);
        }
        Ok((doc, c, known))
    }

    pub fn lookup(&self, db: &mut Store) -> Result<Signed<Inquiry>> {
        let tx = db.conn.transaction()?;
        let (doc, creds, known) = self.load(&tx)?;
        if known.is_some() {
            return Err(Fault::Conflict);
        }
        let q = doc
            .inquire(
                &creds.key,
                store::id()?,
                chrono::Utc::now().timestamp_millis(),
            )
            .ok_or(Fault::Unavailable)?;
        tx.commit()?;
        Ok(q)
    }

    pub fn receipt(&self, db: &mut Store) -> Result<Option<Signed<Receipt>>> {
        let tx = db.conn.transaction()?;
        let (_, _, known) = self.load(&tx)?;
        tx.commit()?;
        Ok(known)
    }

    pub fn remember(&self, db: &mut Store, r: &Signed<Receipt>) -> Result<()> {
        let tx = db
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (doc, _, known) = self.load(&tx)?;
        self.install(&tx, &doc, known.as_ref(), r)?;
        tx.commit()?;
        Ok(())
    }

    pub fn resolve(
        &self,
        db: &mut Store,
        q: &Signed<Inquiry>,
        reply: &Signed<Answer>,
    ) -> Result<Option<Signed<Receipt>>> {
        let tx = db
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (doc, _, known) = self.load(&tx)?;
        if !reply.answers(&doc, q, chrono::Utc::now().timestamp_millis()) {
            return Err(Fault::InvalidResponse);
        }
        if let Some(r) = &reply.body.receipt {
            self.install(&tx, &doc, known.as_ref(), r)?;
        }
        tx.commit()?;
        Ok(known.or_else(|| reply.body.receipt.clone()))
    }

    fn install(
        &self,
        tx: &Transaction<'_>,
        doc: &Admission,
        known: Option<&Signed<Receipt>>,
        r: &Signed<Receipt>,
    ) -> Result<()> {
        if !r.matches(doc) {
            return Err(Fault::InvalidResponse);
        }
        if let Some(k) = known {
            return if k == r { Ok(()) } else { Err(Fault::Conflict) };
        }
        let bytes = serde_json::to_vec(r).map_err(|_| Fault::InvalidResponse)?;
        if tx.execute(
            "UPDATE trial_sends SET receipt=?2 WHERE draft=?1 AND receipt IS NULL",
            params![self.draft, bytes],
        )? != 1
        {
            return Err(Fault::Conflict);
        }
        Ok(())
    }
}
