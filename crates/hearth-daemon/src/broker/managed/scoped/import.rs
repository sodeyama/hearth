use super::*;
use super::{archive::Case, journal::Book, provider::document, witness};
use hearth_client::scoped::{Ack, Posting, Trial};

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
                    witness::original(
                        pair.provider,
                        &case.trial,
                        a.replay(),
                        &case.answer.testimony,
                        &case.answer.out,
                        case.answer.sample.body.accepted,
                    )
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
