use super::*;
mod claim;
mod dispatch;
mod settle;
pub use claim::Claimed;
pub use dispatch::TrialAuthority;
pub(super) use dispatch::verify_target;
mod decision;
pub use decision::State;
mod proposal;
pub use proposal::{Intent, Proposal, TrialBudget};

pub(super) const PREFIX: &str = "scheduled-v3:";
pub(super) const TABLE: &str = "
CREATE TABLE trial_intents(
 id TEXT PRIMARY KEY CHECK(length(id)=32),
 ticket BLOB NOT NULL UNIQUE CHECK(length(ticket)=16),
 epoch INTEGER NOT NULL UNIQUE CHECK(epoch>0),
 terms TEXT NOT NULL UNIQUE,
 proposal TEXT NOT NULL CHECK(length(proposal) BETWEEN 1 AND 655360),
 state TEXT NOT NULL CHECK(state IN ('pending','denied','booked')),
 closed INTEGER NOT NULL CHECK(closed IN (0,1)),
 poll TEXT UNIQUE, decision TEXT,settlement TEXT,
 CHECK(state<>'denied' OR closed=1),
 CHECK(state<>'pending' OR closed=0),
 CHECK(poll IS NULL OR state='booked'),
 CHECK(decision IS NULL OR poll IS NOT NULL),
 CHECK(settlement IS NULL OR decision IS NOT NULL)
) STRICT;
CREATE UNIQUE INDEX one_trial_intent ON trial_intents((1)) WHERE closed=0;";

pub(super) fn mode(db: &Connection) -> Result<bool> {
    let pin: String = db.query_row("SELECT pin FROM pool WHERE singleton=1", [], |r| r.get(0))?;
    Ok(pin.starts_with(PREFIX))
}

pub(super) fn history(db: &Connection) -> Result<()> {
    db.prepare("SELECT id,ticket,epoch,terms,proposal,state,closed,poll,decision,settlement FROM trial_intents")?;
    db.query_row(
        "SELECT observed,day,cap,roster FROM accounting WHERE singleton=1",
        [],
        |r| r.get::<_, i64>(0),
    )?;
    let mismatch = db.query_row(
        "SELECT EXISTS(
        SELECT 1 FROM bookings b LEFT JOIN trial_intents i ON i.ticket=b.ticket
        WHERE i.id IS NULL OR i.state<>'booked' OR b.epoch<>i.epoch OR b.terms<>i.terms OR
        (i.closed=1 AND b.retired<>1)
        UNION ALL SELECT 1 FROM trial_intents i LEFT JOIN bookings b ON i.ticket=b.ticket
        WHERE i.state='booked' AND b.ticket IS NULL
        UNION ALL SELECT 1 FROM holds h LEFT JOIN bookings b ON b.ticket=h.ticket
        WHERE b.ticket IS NULL OR b.epoch<>h.epoch OR b.terms<>h.terms)",
        [],
        |r| r.get::<_, bool>(0),
    )?;
    if mismatch {
        return Err(Fault::Unavailable);
    }
    Ok(())
}
