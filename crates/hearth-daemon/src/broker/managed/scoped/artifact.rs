use super::*;
use super::{archive::Case, journal::Book, provider::document};
use hearth_client::{
    api::MAX_OUTPUT_BYTES,
    scoped::{Artifact, Fetch, Posting},
};
use std::collections::HashSet;

pub(super) fn assemble(db: &Connection, row: &Saved, now: i64) -> Result<(Vec<u8>, i64)> {
    let d = row.job.draft();
    let mut stmt = db.prepare(
        "SELECT rehearsal,posting,shard FROM scoped_journal
        WHERE side='home' AND home_key=?1 AND job=?2 AND verified=1 ORDER BY shard",
    )?;
    let mut entries = stmt.query(params![d.review.requester.guild.key, row.job.id()])?;
    let mut providers = HashSet::new();
    let mut out = vec![];
    let mut next = 0;
    let mut completed = 0;
    while let Some(entry) = entries.next()? {
        let tag = entry.get::<_, String>(0)?;
        let line: Signed<Posting> = decode(&entry.get::<_, Vec<u8>>(1)?).map_err(|_| denied())?;
        let p = &line.body;
        if next >= d.quote.shards
            || entry.get::<_, u32>(2)? != next
            || p.rehearsal != tag
            || p.home != d.review.requester.guild
            || !p.verified
        {
            return Err(denied());
        }
        let case = Case::load(db, &tag)?;
        if case.row.file != row.file || case.trial.selection.choice.body.shard != next {
            return Err(denied());
        }
        if providers.insert(p.provider.key.clone()) {
            let book = Book {
                db,
                side: "home",
                trial: &case.trial,
                now,
            };
            if book.read()?.found.as_ref() != Some(&line) {
                return Err(denied());
            }
        }
        let previous = if p.number == 1 {
            None
        } else {
            let proof = db
                .query_row(
                    "SELECT posting FROM scoped_journal WHERE side='home'
                AND reference=?1",
                    [&p.previous],
                    |r| r.get::<_, Vec<u8>>(0),
                )
                .optional()?
                .ok_or_else(denied)?;
            Some(decode(&proof).map_err(|_| denied())?)
        };
        case.review(db, now, |a, panel| {
            if p.posted < panel.last
                || !a.verifies_posting(&panel.votes, &panel.people, previous.as_ref(), &line)
            {
                return Err(denied());
            }
            Ok(())
        })?;
        let bytes = &case.answer.out.bytes;
        if out.len() + bytes.len() > MAX_OUTPUT_BYTES {
            return Err(denied());
        }
        out.extend_from_slice(bytes);
        completed = completed.max(p.posted);
        next += 1;
    }
    if next != d.quote.shards || next == 0 {
        return Err(denied());
    }
    Ok((out, completed))
}

impl Broker {
    pub fn fetch_scoped_trial(
        &self,
        caller: &Account,
        job: &str,
        query: &Signed<Fetch>,
    ) -> Result<(Signed<Artifact>, Vec<u8>)> {
        if !is_lower_hex(job, 32)
            || caller != &query.body.requester
            || !query.authentic(&caller.key)
        {
            return Err(denied());
        }
        self.timed_pair(self,||Utc::now().timestamp_millis(),|pair,now|{
            let db=pair.home;
            self.provisioned(db,caller)?;
            if !db.query_row("SELECT EXISTS(SELECT 1 FROM scoped_jobs
                WHERE owner=?1 AND member_key=?2 AND broker_key=?3 AND job=?4)",
                params![caller.member,caller.key,caller.guild.key,job],|r|r.get::<_,bool>(0))?{
                return Err(denied());
            }
            let row=saved(db,job)?.ok_or_else(denied)?;
            if !query.requested(caller,&row.job,now){return Err(denied());}
            let (bytes,completed)=assemble(db,&row,now)?;
            let until=query.body.issued.saturating_add(60_000);
            let id=&query.body.request;
            let prior=db.query_row("SELECT authorization,reference,receipt,retrieved_ms FROM scoped_downloads
                WHERE job=?1 AND request=?2",params![job,id],
                |r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,String>(1)?,r.get::<_,Vec<u8>>(2)?,r.get::<_,i64>(3)?))).optional()?;
            if let Some((auth,tag,proof,at))=prior{
                let old:Signed<Artifact>=decode(&proof).map_err(|_|denied())?;
                if auth!=document(query)? || tag!=old.body.reference() || at!=old.body.retrieved ||
                    old.body.completed!=completed || !query.requested(caller,&row.job,at) ||
                    !old.confirms_download(&row.job,&bytes,now){return Err(denied());}
                return Ok(((old,bytes),until));
            }
            let receipt=Artifact::describe(&row.job,&bytes,completed,now).ok_or_else(denied)?
                .sign(self.control_key.as_ref().ok_or_else(denied)?).map_err(|_|denied())?;
            if !receipt.confirms_download(&row.job,&bytes,now){return Err(denied());}
            db.execute("INSERT INTO scoped_downloads(job,request,authorization,reference,receipt,retrieved_ms)
                VALUES(?1,?2,?3,?4,?5,?6)",params![job,id,document(query)?,receipt.body.reference(),
                    document(&receipt)?,now])?;
            Ok(((receipt,bytes),until))
        })
    }
}
