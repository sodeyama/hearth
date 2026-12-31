use super::*;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

pub(super) const TABLE: &str = "CREATE TABLE IF NOT EXISTS managed_proposals(
    salt TEXT PRIMARY KEY, draft TEXT NOT NULL UNIQUE, template TEXT NOT NULL UNIQUE,
    prepared INTEGER NOT NULL, expires INTEGER NOT NULL, seal TEXT NOT NULL,
    rejected INTEGER NOT NULL DEFAULT 0 CHECK(rejected IN(0,1))) STRICT";

pub(super) fn check_route(tx: &Transaction<'_>, route: &Route) -> Result<()> {
    let matches: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM installation WHERE slot=1 AND id=?1)
        AND (SELECT MAX(revision) FROM revisions WHERE name=?2)=?3",
        params![route.installation, route.name, route.revision],
        |r| r.get(0),
    )?;
    if !matches {
        return Err(Fault::Unavailable);
    }
    Ok(())
}

impl Proposal {
    pub fn retain(mut self, route: &Route, inbox: &Path) -> Result<Self> {
        let mut db = store::Store::open(&store::home()?, false)?;
        let tx = db
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_route(&tx, route)?;
        tx.execute_batch(TABLE)?;
        let inventory: Inventory = store::decode(&self.body.inventory)?;
        let salt = inventory.salt;
        let existing=tx.query_row("SELECT draft,template,prepared,expires,seal,rejected FROM managed_proposals WHERE salt=?1",
            [&salt],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,String>(4)?,r.get::<_,i64>(5)?))).optional()?;
        match existing {
            Some((draft, template, prepared, expires, seal, 0)) => {
                self.body.draft_id = draft;
                self.body.template_id = template;
                self.body.prepared = prepared;
                self.body.expires = expires;
                self.seal = seal;
            }
            Some(_) => return Err(Fault::Unavailable),
            None => {
                tx.execute("INSERT INTO managed_proposals(salt,draft,template,prepared,expires,seal) VALUES(?1,?2,?3,?4,?5,?6)",
                    params![salt,self.id(),self.template_id(),self.prepared(),self.expires(),self.seal])?;
            }
        }
        self.inspect(route, inbox, self.id())?;
        let status = state(
            &tx,
            self.id(),
            0,
            self.prepared(),
            self.expires(),
            chrono::Utc::now().timestamp(),
        )?;
        tx.commit()?;
        if status != ReviewState::Pending {
            return Err(Fault::Unavailable);
        }
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReviewState {
    Pending,
    Rejected,
    Expired,
    TrialRecorded,
    TrialAdmitted,
    TrialRefused,
}

fn state(
    tx: &Transaction<'_>,
    draft: &str,
    rejected: i64,
    prepared: i64,
    expires: i64,
    now: i64,
) -> Result<ReviewState> {
    if rejected == 1 {
        return Ok(ReviewState::Rejected);
    }
    if rejected != 0 {
        return Err(Fault::InvalidResponse);
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS managed_proposal_expiry(
        draft TEXT PRIMARY KEY REFERENCES managed_proposals(draft)) STRICT",
    )?;
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM managed_proposal_expiry WHERE draft=?1)",
        [draft],
        |r| r.get(0),
    )? {
        return Ok(ReviewState::Expired);
    }
    tx.execute_batch(super::trial::TABLE)?;
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM trial_sends WHERE draft=?1)",
        [draft],
        |r| r.get(0),
    )? {
        return Ok(ReviewState::TrialRecorded);
    }
    if now < prepared {
        return Err(Fault::Unavailable);
    }
    if now >= expires {
        tx.execute(
            "INSERT INTO managed_proposal_expiry(draft) VALUES(?1)",
            [draft],
        )?;
        return Ok(ReviewState::Expired);
    }
    Ok(ReviewState::Pending)
}

impl Proposal {
    pub fn state(&self, route: &Route, inbox: &Path) -> Result<ReviewState> {
        self.decision(route, inbox, false)
    }

    pub fn decline(&self, route: &Route, inbox: &Path) -> Result<()> {
        if self.decision(route, inbox, true)? != ReviewState::Rejected {
            return Err(Fault::Unavailable);
        }
        Ok(())
    }

    pub(super) fn retained(
        &self,
        tx: &Transaction<'_>,
        route: &Route,
        now: i64,
    ) -> Result<ReviewState> {
        check_route(tx, route)?;
        let inv: Inventory = store::decode(&self.body.inventory)?;
        let rejected=tx.query_row(
            "SELECT rejected FROM managed_proposals WHERE salt=?1 AND draft=?2 AND template=?3 AND prepared=?4 AND expires=?5 AND seal=?6",
            params![inv.salt,self.id(),self.template_id(),self.prepared(),self.expires(),self.seal],|r|r.get::<_,i64>(0))?;

        let current = state(
            tx,
            self.id(),
            rejected,
            self.prepared(),
            self.expires(),
            now,
        )?;
        if current == ReviewState::TrialRecorded {
            super::trial::Tracked {
                draft: self.id(),
                route,
            }
            .review_state(tx)
        } else {
            Ok(current)
        }
    }

    fn decision(&self, route: &Route, inbox: &Path, decline: bool) -> Result<ReviewState> {
        self.inspect(route, inbox, self.id())?;
        let mut db = store::Store::open(&store::home()?, false)?;
        let behavior = if decline {
            TransactionBehavior::Immediate
        } else {
            TransactionBehavior::Deferred
        };
        let tx = db.conn.transaction_with_behavior(behavior)?;
        let mut decision = self.retained(&tx, route, chrono::Utc::now().timestamp())?;
        if decline && decision == ReviewState::Pending {
            if tx.execute(
                "UPDATE managed_proposals SET rejected=1 WHERE draft=?1 AND rejected=0",
                [self.id()],
            )? != 1
            {
                return Err(Fault::Unavailable);
            }
            decision = ReviewState::Rejected;
        }
        tx.commit()?;
        Ok(decision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observing_expiry_keeps_the_proposal_closed_after_clock_rollback_and_reopen() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("proposals.db");
        let read = |at| {
            let mut db = rusqlite::Connection::open(&path).unwrap();
            let tx = db.transaction().unwrap();
            tx.execute_batch(TABLE).unwrap();
            tx.execute_batch("INSERT OR IGNORE INTO managed_proposals(salt,draft,template,prepared,expires,seal) VALUES('s','d','t',100,1000,'sig')").unwrap();
            let value = state(&tx, "d", 0, 100, 1000, at);
            tx.commit().unwrap();
            value
        };
        assert!(read(99).is_err());
        assert_eq!(read(100).unwrap(), ReviewState::Pending);
        assert_eq!(read(999).unwrap(), ReviewState::Pending);
        assert_eq!(read(1000).unwrap(), ReviewState::Expired);
        assert_eq!(read(999).unwrap(), ReviewState::Expired);
        assert_eq!(read(99).unwrap(), ReviewState::Expired);
    }
}
