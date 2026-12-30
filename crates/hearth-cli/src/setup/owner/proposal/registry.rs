use super::*;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

const TABLE: &str = "CREATE TABLE IF NOT EXISTS managed_proposals(
    salt TEXT PRIMARY KEY, draft TEXT NOT NULL UNIQUE, template TEXT NOT NULL UNIQUE,
    prepared INTEGER NOT NULL, expires INTEGER NOT NULL, seal TEXT NOT NULL,
    rejected INTEGER NOT NULL DEFAULT 0 CHECK(rejected IN(0,1))) STRICT";

fn check_route(tx: &Transaction<'_>, route: &Route) -> Result<()> {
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
        if !self.pending_at(chrono::Utc::now().timestamp()) {
            return Err(Fault::Unavailable);
        }
        tx.commit()?;
        Ok(self)
    }
}

impl Proposal {
    pub fn rejected(&self, route: &Route, inbox: &Path) -> Result<bool> {
        self.decision(route, inbox, false)
    }

    pub fn decline(&self, route: &Route, inbox: &Path) -> Result<()> {
        if !self.decision(route, inbox, true)? {
            return Err(Fault::Unavailable);
        }
        Ok(())
    }

    fn decision(&self, route: &Route, inbox: &Path, decline: bool) -> Result<bool> {
        self.inspect(route, inbox, self.id())?;
        let mut db = store::Store::open(&store::home()?, false)?;
        let behavior = if decline {
            TransactionBehavior::Immediate
        } else {
            TransactionBehavior::Deferred
        };
        let tx = db.conn.transaction_with_behavior(behavior)?;
        check_route(&tx, route)?;
        let inv: Inventory = store::decode(&self.body.inventory)?;
        let rejected=tx.query_row(
            "SELECT rejected FROM managed_proposals WHERE salt=?1 AND draft=?2 AND template=?3 AND prepared=?4 AND expires=?5 AND seal=?6",
            params![inv.salt,self.id(),self.template_id(),self.prepared(),self.expires(),self.seal],|r|r.get::<_,i64>(0))?;
        if !matches!(rejected, 0 | 1) {
            return Err(Fault::InvalidResponse);
        }
        if decline
            && rejected == 0
            && (!self.pending_at(chrono::Utc::now().timestamp())
                || tx.execute(
                    "UPDATE managed_proposals SET rejected=1 WHERE draft=?1 AND rejected=0",
                    [self.id()],
                )? != 1)
        {
            return Err(Fault::Unavailable);
        }
        tx.commit()?;
        Ok(decline || rejected == 1)
    }
}
