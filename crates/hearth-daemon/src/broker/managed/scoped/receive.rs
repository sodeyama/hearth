use super::*;
use super::{provider::document, witness};
use hearth_client::scoped::{Received, Replay, Sample, Testimony, Trial};
use hearth_core::ShardOutput;

pub(super) struct Answer {
    pub testimony: Testimony,
    pub out: ShardOutput,
    pub sample: Signed<Sample>,
}

impl Answer {
    pub(super) fn checked_live<'a>(
        &'a self,
        db: &Connection,
        t: &Trial,
        r: &'a Replay<'a>,
    ) -> Result<Received<'a>> {
        witness::original(
            db,
            t,
            r,
            &self.testimony,
            &self.out,
            self.sample.body.accepted,
        )?;
        self.checked(r)
    }

    pub(super) fn checked<'a>(&'a self, r: &'a Replay<'a>) -> Result<Received<'a>> {
        if r.job().draft().workload.verifier.is_some() {
            return Err(denied());
        }
        r.received(&self.testimony, &self.out, &[], &self.sample)
            .ok_or_else(denied)
    }
}

pub(super) fn read(db: &Connection, t: &Trial) -> Result<Option<Answer>> {
    let row = db
        .query_row(
            "SELECT rehearsal,approval,testimony,output,metrics,sample,received_ms
        FROM scoped_samples WHERE choice=?1",
            [t.selection.choice.body.reference()],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                    r.get::<_, Vec<u8>>(4)?,
                    r.get::<_, Vec<u8>>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            },
        )
        .optional()?;
    let Some((tag, approval, data, bytes, metrics, sample, at)) = row else {
        return Ok(None);
    };
    let sample: Signed<Sample> = decode(&sample).map_err(|_| denied())?;
    if tag != t.approval.body.reference()
        || approval != document(&t.approval)?
        || at != sample.body.accepted
    {
        return Err(denied());
    }
    Ok(Some(Answer {
        testimony: decode(&data).map_err(|_| denied())?,
        out: ShardOutput {
            bytes,
            metrics: decode(&metrics).map_err(|_| denied())?,
        },
        sample,
    }))
}

impl Broker {
    pub fn accept_scoped_trial(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        t: &Trial,
        proof: &Testimony,
        out: &ShardOutput,
    ) -> Result<Signed<Sample>> {
        self.with_active(
            home,
            x,
            || Utc::now().timestamp_millis(),
            |v| {
                let r = witness::current(self, home, v, x, t)?;
                let until = t.approval.body.expires;
                let db = v.pair.home;
                let saved = read(db, t)?;
                let accepted = saved.as_ref().map_or(v.now, |old| old.sample.body.accepted);
                witness::original(v.pair.provider, t, &r, proof, out, accepted)?;
                if let Some(old) = saved {
                    if &old.testimony != proof
                        || old.out.bytes != out.bytes
                        || document(&old.out.metrics)? != document(&out.metrics)?
                    {
                        return Err(denied());
                    }
                    old.checked(&r)?;
                    return Ok((old.sample, until));
                }
                let decision = r
                    .draw_sample(proof, out, &[], v.now, || (home.dice)().ok())
                    .ok_or_else(denied)?;
                let sample = decision
                    .sign(home.control_key.as_ref().ok_or_else(denied)?)
                    .map_err(|_| denied())?;
                r.received(proof, out, &[], &sample).ok_or_else(denied)?;
                db.execute(
                    "INSERT INTO scoped_samples
                (rehearsal,choice,approval,testimony,output,metrics,sample,received_ms)
                VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                    params![
                        t.approval.body.reference(),
                        t.selection.choice.body.reference(),
                        document(&t.approval)?,
                        document(proof)?,
                        out.bytes,
                        document(&out.metrics)?,
                        document(&sample)?,
                        v.now
                    ],
                )?;
                Ok((sample, until))
            },
        )
    }
}
