use super::*;
use super::{archive::Case, provider::document};
use hearth_client::scoped::{Ack, Posting, Trial};
use hearth_core::PeerCredit;

pub(super) struct Cursor {
    pub previous: Option<Signed<Posting>>,
    pub found: Option<Signed<Posting>>,
}

pub(super) struct Book<'a> {
    pub db: &'a Connection,
    pub side: &'static str,
    pub trial: &'a Trial,
    pub now: i64,
}

impl Book<'_> {
    pub(super) fn read(&self) -> Result<Cursor> {
        let mut q=self.db.prepare("SELECT position,reference,previous,rehearsal,job,shard,verified,posting,ack
            FROM scoped_journal WHERE side=?1 AND home_key=?2 AND provider_key=?3 ORDER BY position")?;
        let w = &self.trial.selection.route.willing.body;
        let (home, other) = (&w.requester.guild, &w.writer.guild);
        let tag = self.trial.approval.body.reference();
        let mut rows = q.query(params![self.side, home.key, other.key])?;
        let mut number = 0;
        let mut last = "0".repeat(64);
        let mut at = 0;
        let mut total = PeerCredit::default();
        let mut cursor = Cursor {
            previous: None,
            found: None,
        };
        while let Some(r) = rows.next()? {
            let signed: Signed<Posting> = decode(&r.get::<_, Vec<u8>>(7)?).map_err(|_| denied())?;
            let p = &signed.body;
            number += 1;
            let mark = p.reference();
            if p.number != number
                || p.previous != last
                || p.posted <= 0
                || p.posted < at
                || p.posted > self.now
                || &p.home != home
                || &p.provider != other
                || !signed.authentic(&home.key)
                || u64::try_from(r.get::<_, i64>(0)?).ok() != Some(number)
                || r.get::<_, String>(1)? != mark
                || r.get::<_, String>(2)? != last
                || r.get::<_, String>(3)? != p.rehearsal
                || r.get::<_, bool>(6)? != p.verified
                || p.cost().is_none()
            {
                return Err(denied());
            }
            if p.verified {
                total.count_delivery(p.writer_ncu)?;
            } else if p.writer_ncu.to_bits() != 0 {
                return Err(denied());
            }
            if total.delivered_ncu.to_bits() != p.total_ncu.to_bits() {
                return Err(denied());
            }
            if let Some(raw) = r.get::<_, Option<Vec<u8>>>(8)? {
                let ack: Signed<Ack> = decode(&raw).map_err(|_| denied())?;
                if !ack.acknowledges(&signed, home, other, self.now) {
                    return Err(denied());
                }
            } else if self.side != "home" {
                return Err(denied());
            }
            last = mark;
            at = p.posted;
            if p.rehearsal == tag {
                let c = &self.trial.selection.choice.body;
                if r.get::<_, String>(4)? != c.job || r.get::<_, u32>(5)? != c.shard {
                    return Err(denied());
                }
                cursor.found = Some(signed);
            } else if cursor.found.is_none() {
                cursor.previous = Some(signed);
            }
        }
        Ok(cursor)
    }

    pub(super) fn append(&self, line: &Signed<Posting>, ack: Option<&Signed<Ack>>) -> Result<()> {
        let c = &self.trial.selection.choice.body;
        let p = &line.body;
        self.db.execute("INSERT INTO scoped_journal
            (side,home_key,provider_key,position,reference,previous,rehearsal,job,shard,verified,posting,ack)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![self.side,p.home.key,p.provider.key,i64::try_from(p.number).map_err(|_|denied())?,p.reference(),p.previous,p.rehearsal,c.job,
                c.shard,p.verified,document(line)?,ack.map(document).transpose()?])?;
        if self.read()?.found.as_ref() != Some(line) {
            return Err(denied());
        }
        Ok(())
    }
}

impl Broker {
    pub fn post_scoped_trial(&self, t: &Trial) -> Result<Signed<Posting>> {
        self.timed_pair(
            self,
            || Utc::now().timestamp_millis(),
            |pair, now| {
                let db = pair.home;
                let case = Case::load(db, &t.approval.body.reference())?;
                self.check_operator(db, &case.row.file.requester().guild)?;
                if document(&case.trial)? != document(t)? {
                    return Err(denied());
                }
                let book = Book {
                    db,
                    trial: t,
                    side: "home",
                    now,
                };
                let cursor = book.read()?;
                let line = case.review(db, now, |answer, panel| {
                    let prev = cursor.previous.as_ref();
                    if let Some(old) = cursor.found {
                        if old.body.posted < panel.last
                            || !answer.verifies_posting(&panel.votes, &panel.people, prev, &old)
                        {
                            return Err(denied());
                        }
                        return Ok(old);
                    }
                    let post = answer
                        .posting(&panel.votes, &panel.people, prev, now)
                        .ok_or_else(denied)?;
                    let signed = post
                        .sign(self.control_key.as_ref().ok_or_else(denied)?)
                        .map_err(|_| denied())?;
                    book.append(&signed, None)?;
                    Ok(signed)
                })?;
                Ok((line, i64::MAX))
            },
        )
    }
}
