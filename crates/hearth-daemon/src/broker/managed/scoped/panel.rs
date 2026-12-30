use super::*;
use super::{provider::document, receive, screen::Live, witness};
use hearth_client::{
    managed::Task,
    scoped::{Finding, Opinion, Question, Received, Trial},
};
use hearth_core::ShardOutput;

pub(super) struct Panel {
    pub votes: Vec<Opinion>,
    pub people: Vec<Account>,
    pub pending: Option<(Task, Signed<Question>)>,
    pub last: i64,
}

impl Panel {
    pub(super) fn open(db: &Connection, a: &Received<'_>, now: i64) -> Result<Self> {
        let mut log = Self {
            votes: vec![],
            people: vec![],
            pending: None,
            last: a.sample().accepted,
        };
        let mut q=db.prepare("SELECT q.position,q.voter,q.slot,q.task,q.question,v.proof,v.received_ms
            FROM scoped_questions q LEFT JOIN scoped_opinions v
             ON q.rehearsal=v.rehearsal AND q.position=v.position AND q.voter=v.voter AND q.slot=v.slot
            WHERE q.rehearsal=?1 ORDER BY q.position")?;
        let mut rows = q.query([a.replay().rehearsal().reference()])?;
        while let Some(row) = rows.next()? {
            let task: Task = decode(&row.get::<_, Vec<u8>>(3)?).map_err(|_| denied())?;
            let signed: Signed<Question> =
                decode(&row.get::<_, Vec<u8>>(4)?).map_err(|_| denied())?;
            let asked = &signed.body;
            let who = &asked.auditor;
            let n = log.votes.len();
            let answer = a.question(who, &task.runtime, &task.slot, asked.issued, asked.expires);
            if row.get::<_, u32>(0)? != n as u32 + 1
                || row.get::<_, String>(1)? != who.member
                || row.get::<_, String>(2)? != task.slot
                || !signed.authentic(&who.guild.key)
                || asked.issued < log.last
                || !log.may_ask(a, who)?
                || answer
                    .as_ref()
                    .is_none_or(|(t, q)| t != &task || q != asked)
            {
                return Err(denied());
            }
            let Some(data) = row.get::<_, Option<Vec<u8>>>(5)? else {
                log.pending = Some((task, signed));
                continue;
            };
            let vote: Opinion = serde_json::from_slice(&data).map_err(|_| denied())?;
            let received = row.get::<_, i64>(6)?;
            if data != document(&vote)?
                || vote.task != task
                || vote.question != signed
                || !(vote.vote.body.issued..asked.expires).contains(&received)
                || received > now
            {
                return Err(denied());
            }
            log.last = received;
            log.people.push(who.clone());
            log.votes.push(vote);
        }
        a.judge(&log.votes, &log.people).ok_or_else(denied)?;
        Ok(log)
    }

    fn may_ask(&self, a: &Received<'_>, who: &Account) -> Result<bool> {
        let decision = a.judge(&self.votes, &self.people).ok_or_else(denied)?;
        Ok(self.pending.is_none()
            && matches!(decision.finding, Finding::Pending | Finding::TieBreak)
            && !self.people.iter().any(|p| {
                p.member == who.member
                    || p.key == who.key
                    || p.member
                        .split_once('@')
                        .zip(who.member.split_once('@'))
                        .is_some_and(|((x, _), (y, _))| x.eq_ignore_ascii_case(y))
            }))
    }
}

pub(super) fn available(h: &Broker, v: &Live<'_>, who: &Account, rt: &str) -> Result<()> {
    let db = v.pair.home;
    h.provisioned(db, who)?;
    let d = v.row.job.draft();
    let now = chrono::DateTime::from_timestamp_millis(v.now).ok_or_else(denied)?;
    let offers = store::offers(db, now - chrono::Duration::days(1), now)?;
    if require_member(db, &who.member)?.open_cases != 0
        || !h.config.approved_runtimes.iter().any(|r| r == rt)
        || !offers
            .get(rt)
            .and_then(|q| q.get(d.workload.primitive.as_str()))
            .is_some_and(|members| {
                members
                    .iter()
                    .any(|(id, mem)| *id == who.member && *mem >= d.min_vram_gb)
            })
    {
        return Err(denied());
    }
    Ok(())
}

impl Broker {
    pub fn ask_scoped_judge(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        t: &Trial,
        who: &Account,
        rt: &str,
    ) -> Result<Signed<Question>> {
        self.with_active(
            home,
            x,
            || Utc::now().timestamp_millis(),
            |v| {
                let r = witness::current(self, home, v, x, t)?;
                available(home, v, who, rt)?;
                let db = v.pair.home;
                let saved = receive::read(db, t)?.ok_or_else(denied)?;
                let a = saved.checked_live(v.pair.provider, t, &r)?;
                let panel = Panel::open(db, &a, v.now)?;
                if let Some((task, q)) = panel.pending {
                    if &q.body.auditor != who || task.runtime != rt {
                        return Err(denied());
                    }
                    let until = q.body.expires;
                    return Ok((q, until));
                }
                if !panel.may_ask(&a, who)? {
                    return Err(denied());
                }
                let until = t.approval.body.expires;
                let (task, body) = a
                    .question(who, rt, &crate::random_id()?, v.now, until)
                    .ok_or_else(denied)?;
                let q = body
                    .sign(home.control_key.as_ref().ok_or_else(denied)?)
                    .map_err(|_| denied())?;
                db.execute(
                    "INSERT INTO scoped_questions(rehearsal,position,voter,slot,task,question)
                VALUES(?1,?2,?3,?4,?5,?6)",
                    params![
                        t.approval.body.reference(),
                        panel.votes.len() as u32 + 1,
                        who.member,
                        task.slot,
                        document(&task)?,
                        document(&q)?
                    ],
                )?;
                Ok((q, until))
            },
        )
    }

    pub fn scoped_judge_input(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        t: &Trial,
        who: &Account,
        consent: &Signed<Question>,
    ) -> Result<(Task, ShardOutput)> {
        if who != &consent.body.auditor || !consent.authentic(&who.key) {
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
                let (task, q) = Panel::open(db, &a, v.now)?.pending.ok_or_else(denied)?;
                available(home, v, who, &task.runtime)?;
                if !a.agreed(&task, &q, consent, who) {
                    return Err(denied());
                }
                Ok(((task, saved.out), q.body.expires))
            },
        )
    }
}
