use super::*;
use super::{history::validate, provider::document, screen::Live};
use hearth_client::scoped::{
    Assessment, Charge, Commitment, Committed, Limits, Pledge, Preparation, Selection,
};

pub(super) fn ready(
    p: &Broker,
    h: &Broker,
    v: &Live<'_>,
    x: &ScopedOffer<'_>,
    s: &Selection,
    limits: &Limits,
) -> Result<Option<Charge>> {
    if validate(v, x, &s.bid)?.as_ref() != Some(s) || !limits.covers(s, v.now) {
        return Err(denied());
    }
    Ok(match p.assess_locked(h, v, s, limits)? {
        Assessment::Eligible { charge } => Some(charge),
        _ => None,
    })
}

pub(super) fn existing(db: &Connection, s: &Selection) -> Result<Option<Preparation>> {
    let data = db
        .query_row(
            "SELECT proof FROM scoped_preparations WHERE bid=?1 AND choice=?2",
            params![s.bid.body.reference(), s.choice.body.reference()],
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()?;
    data.map(|b| decode(&b).map_err(|_| denied())).transpose()
}

impl Broker {
    pub fn prepare_scoped_budget(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        s: &Selection,
        limits: &Limits,
    ) -> Result<Option<Preparation>> {
        self.with_active(home,x,||Utc::now().timestamp_millis(),|v|{
            let until=s.choice.body.expires.min(limits.expires());
            let Some(price)=ready(self,home,v,x,s,limits)? else{return Ok((None,until));};
            let db=v.pair.provider;
            if let Some(old)=existing(db,s)?{
                if &old.limits!=limits || !old.matches_choice(s,price,v.now){return Err(denied());}
                return Ok((Some(old),until));
            }
            let pledge=Pledge::quote(s,limits,price,v.now).ok_or_else(denied)?
                .sign(self.control_key.as_ref().ok_or_else(denied)?).map_err(|_|denied())?;
            let prepared=Preparation{limits:limits.clone(),pledge};
            if !prepared.matches_choice(s,price,v.now){return Err(denied());}
            db.execute("INSERT INTO scoped_preparations (bid,choice,selection,proof) VALUES(?1,?2,?3,?4)",
                params![s.bid.body.reference(),s.choice.body.reference(),document(s)?,document(&prepared)?])?;
            Ok((Some(prepared),until))
        })
    }

    pub fn commit_scoped_budget(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        s: &Selection,
        prep: &Preparation,
    ) -> Result<Option<Committed>> {
        self.with_active(
            home,
            x,
            || Utc::now().timestamp_millis(),
            |v| {
                let until = s.choice.body.expires.min(prep.limits.expires());
                let Some(price) = ready(self, home, v, x, s, &prep.limits)? else {
                    return Ok((None, until));
                };
                if existing(v.pair.provider, s)?.as_ref() != Some(prep)
                    || !prep.matches_choice(s, price, v.now)
                {
                    return Err(denied());
                }
                let db = v.pair.home;
                let tag = s.choice.body.reference();
                if let Some(data) = db
                    .query_row(
                        "SELECT proof FROM scoped_commitments WHERE choice=?1",
                        [&tag],
                        |r| r.get::<_, Vec<u8>>(0),
                    )
                    .optional()?
                {
                    let old: Committed = decode(&data).map_err(|_| denied())?;
                    if &old.preparation != prep || !old.matches_choice(s, price, v.now) {
                        return Err(denied());
                    }
                    return Ok((Some(old), until));
                }
                let commitment = Commitment {
                    pledge: prep.pledge.body.reference(),
                    issued: v.now,
                }
                .sign(home.control_key.as_ref().ok_or_else(denied)?)
                .map_err(|_| denied())?;
                let stamp = Committed {
                    preparation: prep.clone(),
                    commitment,
                };
                if !stamp.matches_choice(s, price, v.now) {
                    return Err(denied());
                }
                db.execute(
                    "INSERT INTO scoped_commitments (choice,proof) VALUES(?1,?2)",
                    params![tag, document(&stamp)?],
                )?;
                Ok((Some(stamp), until))
            },
        )
    }
}
