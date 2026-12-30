use super::*;
use super::{
    history::prior,
    provider::{document, reservation},
};
use hearth_client::scoped::{Bid, NoStart, Release, Route};

impl Broker {
    pub fn release_scoped(
        &self,
        home: &Broker,
        job: &str,
        route: &Route,
        bid: &Signed<Bid>,
        proof: &NoStart,
    ) -> Result<Signed<Release>> {
        self.paired(home,|pair|{
            let (h,p)=(pair.home,pair.provider);
            let w=&route.willing.body;
            if self.config.domain!=w.writer.guild.domain || home.config.domain!=w.requester.guild.domain{
                return Err(denied());
            }
            self.check_operator(p,&w.writer.guild)?;
            home.check_operator(h,&w.requester.guild)?;
            let k=self.control_key.as_ref().ok_or_else(denied)?;
            let tag=bid.body.reference();
            let old=reservation(p,&tag,&k.public_key())?;
            let pin=&old.provision.machine.body.host;
            let stage=saved(h,job)?.ok_or_else(denied)?;
            if old.bid!=*bid || !bid.offered(route,&w.writer.guild,bid.body.issued)
                || pin.owner!=w.writer || stage.file.requester()!=&w.requester
                || stage.file.stage.body.review!=w.review || !stage.job.draft().assignment.writers.contains(&w.writer)
                || !route.willing.authentic(&w.writer.key){return Err(denied());}
            let last=prior(h,&stage,&tag)?;
            if last.as_ref().is_some_and(|v|&v.selection.route!=route || &v.selection.bid!=bid){return Err(denied());}
            let choice=last.as_ref().map(|s|&s.selection.choice);
            let at=Utc::now().timestamp_millis();
            super::locks::forward(p,at)?;
            let bytes=document(proof)?;
            if !proof.confirms(pin,&old.provision,bid,&old.binding,choice,at){return Err(denied());}
            if let Some(done)=old.release{
                if !done.ends_bid(&w.writer.guild,bid,choice,at) || !p.query_row(
                    "SELECT EXISTS(SELECT 1 FROM scoped_bids WHERE reference=?1 AND proofs=?2 AND returned_ms=?3)",
                    params![tag,bytes,done.body.issued],|r|r.get::<_,bool>(0))?{return Err(denied());}
                return Ok(done);
            }
            let end=Release{bid:tag.clone(),choice:choice.map(|c|c.body.reference()).unwrap_or_default(),
                issued:at}.sign(k).map_err(|_|denied())?;
            if !end.ends_bid(&w.writer.guild,bid,choice,at) || p.execute(
                "UPDATE scoped_bids SET release=?1,proofs=?2,returned_ms=?3 WHERE reference=?4 AND returned_ms IS NULL",
                params![document(&end)?,bytes,at,tag])?!=1{return Err(denied());}
            Ok(end)
        })
    }

    pub fn acknowledge_scoped_return(&self, job: &str, release: &Signed<Release>) -> Result<bool> {
        self.acknowledge_return_at(job, release, || Utc::now().timestamp_millis())
    }

    pub(in crate::broker::managed) fn acknowledge_return_at(
        &self,
        job: &str,
        release: &Signed<Release>,
        clock: impl FnOnce() -> i64,
    ) -> Result<bool> {
        self.transact(|db| {
            let stage = saved(db, job)?.ok_or_else(denied)?;
            let local = &stage.file.requester().guild;
            if self.config.domain != local.domain {
                return Err(denied());
            }
            self.check_operator(db, local)?;
            let entry = prior(db, &stage, &release.body.bid)?.ok_or_else(denied)?;
            let selected = &entry.selection;
            let issuer = &selected.route.willing.body.writer.guild;
            if issuer == local {
                let saved = reservation(db, &release.body.bid, &issuer.key)?;
                if saved.release.as_ref() != Some(release) {
                    return Err(denied());
                }
            }
            let now = clock();
            super::locks::forward(db, now)?;
            if !release.ends_bid(issuer, &selected.bid, Some(&selected.choice), now) {
                return Err(denied());
            }
            if let Some(old) = entry.returned {
                if &old == release {
                    return Ok(false);
                }
                return Err(denied());
            }
            if db.execute(
                "UPDATE scoped_choices SET release=?1,returned_ms=?2
                WHERE reference=?3 AND returned_ms IS NULL",
                params![document(release)?, now, selected.choice.body.reference()],
            )? != 1
            {
                return Err(denied());
            }
            Ok(true)
        })
    }
}
