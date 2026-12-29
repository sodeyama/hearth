use super::provider::{document, reservation};
use super::screen::Live;
use super::*;
use hearth_client::{
    invitation::Transcript,
    scoped::{Bid, Release, Route, Selection},
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    route: Route,
    introduction: Option<Transcript>,
}

pub(super) struct Chosen {
    pub link: Option<Transcript>,
    pub selection: Selection,
    pub returned: Option<Signed<Release>>,
}

pub(super) fn prior(db: &Connection, s: &Saved, bid: &str) -> Result<Option<Chosen>> {
    let item=db.query_row("SELECT reference,shard,attempt,lease,writer,route,bid,choice,issued_ms,returned_ms,release
        FROM scoped_choices WHERE job=?1 AND bid_reference=?2",params![s.job.id(),bid],
        |r|Ok((r.get::<_,String>(0)?,r.get::<_,u32>(1)?,r.get::<_,u32>(2)?,r.get::<_,String>(3)?,
           r.get::<_,String>(4)?,r.get::<_,Vec<u8>>(5)?,r.get::<_,Vec<u8>>(6)?,r.get::<_,Vec<u8>>(7)?,
           r.get::<_,i64>(8)?,r.get::<_,Option<i64>>(9)?,r.get::<_,Option<Vec<u8>>>(10)?))).optional()?;
    let Some((tag, shard, n, lease, member, details, b, c, issued, at, end)) = item else {
        return Ok(None);
    };
    let history: History = decode(&details).map_err(|_| denied())?;
    let selection = Selection {
        route: history.route,
        bid: decode(&b).map_err(|_| denied())?,
        choice: decode(&c).map_err(|_| denied())?,
    };
    let writer = &selection.route.willing.body.writer;
    let x = &selection.choice.body;
    if tag != x.reference()
        || bid != x.bid
        || shard != x.shard
        || n != x.attempt
        || lease != x.lease
        || member != writer.member
        || issued != x.issued
        || !selection.authentic(
            &s.file,
            s.at,
            s.file.requester(),
            writer,
            history.introduction.as_ref(),
            issued,
        )
    {
        return Err(denied());
    }
    let returned = match (end, at) {
        (None, None) => None,
        (Some(bytes), Some(t)) => {
            let release: Signed<Release> = decode(&bytes).map_err(|_| denied())?;
            if !release.ends_bid(&writer.guild, &selection.bid, Some(&selection.choice), t) {
                return Err(denied());
            }
            Some(release)
        }
        _ => return Err(denied()),
    };
    Ok(Some(Chosen {
        link: history.introduction,
        selection,
        returned,
    }))
}

pub(super) fn retain(v: &Live<'_>, s: &Selection) -> Result<()> {
    let h = History {
        route: s.route.clone(),
        introduction: v.doc.clone(),
    };
    let c = &s.choice.body;
    let db = v.pair.home;
    db.execute("INSERT INTO scoped_choices(reference,job,shard,attempt,lease,writer,route,bid_reference,bid,choice,issued_ms)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
         params![c.reference(),c.job,c.shard,c.attempt,c.lease,h.route.willing.body.writer.member,
             document(&h)?,c.bid,document(&s.bid)?,document(&s.choice)?,c.issued])?;
    if prior(db, &v.row, &c.bid)?.is_none_or(|old| old.selection != *s) {
        return Err(denied());
    }
    Ok(())
}

pub(super) fn validate(
    v: &Live<'_>,
    x: &ScopedOffer<'_>,
    bid: &Signed<Bid>,
) -> Result<Option<Selection>> {
    let writer = &x.route.willing.body.writer;
    let tag = bid.body.reference();
    let held = reservation(v.pair.provider, &tag, &writer.guild.key)?;
    if held.bid != *bid || !held.current(v, x)? {
        return Err(denied());
    }
    let Some(old) = prior(v.pair.home, &v.row, &tag)? else {
        return Ok(None);
    };
    let s = old.selection;
    if old.returned.is_some()
        || &s.route != x.route
        || &s.bid != bid
        || !s.authentic(
            &v.row.file,
            v.row.at,
            v.row.file.requester(),
            writer,
            v.doc.as_ref(),
            v.now,
        )
    {
        return Err(denied());
    }
    Ok(Some(s))
}
