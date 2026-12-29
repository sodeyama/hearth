use super::*;
use super::{
    panel::{Panel, available},
    provider::document,
    receive, witness,
};
use hearth_client::scoped::{Opinion, Trial};

impl Broker {
    pub fn count_scoped_vote(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        t: &Trial,
        who: &Account,
        o: &Opinion,
    ) -> Result<bool> {
        if who != &o.question.body.auditor || !o.vote.authentic(&who.key) {
            return Err(denied());
        }
        self.with_active(
            home,
            x,
            || Utc::now().timestamp_millis(),
            |v| {
                let r = witness::current(self, home, v, x, t)?;
                let db = v.pair.home;
                let saved = receive::read(db, t)?.ok_or_else(denied)?;
                let a = saved.checked_live(v.pair.provider, t, &r)?;
                let mut panel = Panel::open(db, &a, v.now)?;
                available(home, v, who, &o.task.runtime)?;
                let until = o.question.body.expires;
                if let Some(i) = panel.people.iter().position(|person| person == who) {
                    if document(&panel.votes[i])? != document(o)? {
                        return Err(denied());
                    }
                    return Ok((false, until));
                }
                let (task, q) = panel.pending.ok_or_else(denied)?;
                if task != o.task || q != o.question || !a.checked_vote(o, who) {
                    return Err(denied());
                }
                panel.people.push(who.clone());
                panel.votes.push(o.clone());
                a.judge(&panel.votes, &panel.people).ok_or_else(denied)?;
                db.execute(
                    "INSERT INTO scoped_opinions(rehearsal,position,voter,slot,proof,received_ms)
                VALUES(?1,?2,?3,?4,?5,?6)",
                    params![
                        t.approval.body.reference(),
                        panel.votes.len() as u32,
                        who.member,
                        task.slot,
                        document(o)?,
                        v.now
                    ],
                )?;
                let checked = Panel::open(db, &a, v.now)?;
                if checked.votes != panel.votes || checked.pending.is_some() {
                    return Err(denied());
                }
                Ok((true, until))
            },
        )
    }
}
