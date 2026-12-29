use super::*;
use super::{
    archive::Case,
    fund,
    journal::Book,
    provider::{document, reservation},
    window::Preserved,
};
use hearth_client::scoped::{Ack, Posting, PrivateDelivery, Replay, Trial};

fn original(db: &Connection, case: &Case, r: &Replay<'_>) -> Result<()> {
    let t = &case.trial;
    let s = &t.selection;
    let tag = s.bid.body.reference();
    let key = &s.route.willing.body.writer.guild.key;
    let held = reservation(db, &tag, key)?;
    if held.bid != s.bid || fund::existing(db, s)?.as_ref() != Some(&t.budget.preparation) {
        return Err(denied());
    }
    let item = db
        .query_row(
            "SELECT approval,testimony,private_proof,prior_window,recorded_ms
        FROM scoped_witnesses WHERE bid=?1 AND rehearsal=?2",
            params![tag, t.approval.body.reference()],
            |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(denied)?;
    let claim: PrivateDelivery = serde_json::from_slice(&item.2).map_err(|_| denied())?;
    let archive: Preserved = decode(&item.3).map_err(|_| denied())?;
    let w = &archive.window.body;
    let proof = &case.answer.testimony;
    if item.0 != document(&t.approval)?
        || item.1 != document(proof)?
        || claim.writer != proof.writer
        || w.recorded != item.4
        || document(&claim)? != item.2
        || w.binding != held.binding.body.reference()
        || !(proof.writer.body.observed..=case.answer.sample.body.accepted).contains(&w.recorded)
    {
        return Err(denied());
    }
    archive.verify(r, &held, &claim, &case.answer.out, item.4)
}

fn acknowledged(db: &Connection, line: &Signed<Posting>) -> Result<Signed<Ack>> {
    let data = db
        .query_row(
            "SELECT ack FROM scoped_journal WHERE side='provider' AND reference=?1",
            [line.body.reference()],
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()?
        .ok_or_else(denied)?;
    decode(&data).map_err(|_| denied())
}

impl Broker {
    pub fn import_scoped_trial(
        &self,
        home: &Broker,
        line: &Signed<Posting>,
    ) -> Result<Signed<Ack>> {
        self.timed_pair(
            home,
            || Utc::now().timestamp_millis(),
            |pair, now| {
                let p = &line.body;
                home.check_operator(pair.home, &p.home)?;
                self.check_operator(pair.provider, &p.provider)?;
                if !line.authentic(&p.home.key) {
                    return Err(denied());
                }
                let case = Case::load(pair.home, &p.rehearsal)?;
                let source = Book {
                    db: pair.home,
                    side: "home",
                    trial: &case.trial,
                    now,
                }
                .read()?;
                if source.found.as_ref() != Some(line) {
                    return Err(denied());
                }
                let book = Book {
                    db: pair.provider,
                    side: "provider",
                    trial: &case.trial,
                    now,
                };
                let cursor = book.read()?;
                if source.previous != cursor.previous {
                    return Err(denied());
                }
                case.review(pair.home, now, |a, panel| {
                    if p.posted < panel.last
                        || !a.verifies_posting(
                            &panel.votes,
                            &panel.people,
                            cursor.previous.as_ref(),
                            line,
                        )
                    {
                        return Err(denied());
                    }
                    original(pair.provider, &case, a.replay())
                })?;
                if let Some(old) = cursor.found {
                    if &old != line {
                        return Err(denied());
                    }
                    return Ok((acknowledged(pair.provider, line)?, i64::MAX));
                }
                let ack = Ack {
                    posting: p.reference(),
                    acknowledged: now,
                }
                .sign(self.control_key.as_ref().ok_or_else(denied)?)
                .map_err(|_| denied())?;
                book.append(line, Some(&ack))?;
                Ok((ack, i64::MAX))
            },
        )
    }

    pub fn acknowledge_scoped_post(&self, t: &Trial, ack: &Signed<Ack>) -> Result<bool> {
        self.timed_pair(
            self,
            || Utc::now().timestamp_millis(),
            |pair, now| {
                let db = pair.home;
                let w = &t.selection.route.willing.body;
                self.check_operator(db, &w.requester.guild)?;
                let book = Book {
                    db,
                    trial: t,
                    side: "home",
                    now,
                };
                let cursor = book.read()?;
                let line = cursor.found.ok_or_else(denied)?;
                let case = Case::load(db, &line.body.rehearsal)?;
                if document(&case.trial)? != document(t)?
                    || !ack.acknowledges(&line, &w.requester.guild, &w.writer.guild, now)
                {
                    return Err(denied());
                }
                let data = document(ack)?;
                let changed = db.execute(
                    "UPDATE scoped_journal SET ack=?1
                WHERE side='home' AND reference=?2 AND ack IS NULL",
                    params![data, ack.body.posting],
                )?;
                let stored = db.query_row(
                    "SELECT ack FROM scoped_journal WHERE side='home' AND reference=?1",
                    [&ack.body.posting],
                    |r| r.get::<_, Vec<u8>>(0),
                )?;
                if stored != data {
                    return Err(denied());
                }
                Ok((changed == 1, i64::MAX))
            },
        )
    }
}
