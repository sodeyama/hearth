use super::screen::Live;
use super::*;
use hearth_client::scoped::{Bid, BidBinding, Provision, Release};

pub(super) struct Reserved {
    pub bid: Signed<Bid>,
    pub binding: Signed<BidBinding>,
    pub provision: Provision,
    pub release: Option<Signed<Release>>,
}

pub(super) fn document<T: serde::Serialize>(v: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(v).map_err(|_| denied())
}

pub(super) fn reservation(db: &Connection, reference: &str, key: &str) -> Result<Reserved> {
    let row=db.query_row("SELECT bid,binding,provision,release,issued_ms,writer,route,execution,pool,offer,reservation,poll
        FROM scoped_bids WHERE reference=?1",[reference],|r|Ok((
        r.get::<_,Vec<u8>>(0)?,r.get::<_,Vec<u8>>(1)?,r.get::<_,Vec<u8>>(2)?,r.get::<_,Option<Vec<u8>>>(3)?,
        r.get::<_,i64>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?,r.get::<_,String>(7)?,r.get::<_,String>(8)?,
        r.get::<_,String>(9)?,r.get::<_,String>(10)?,r.get::<_,String>(11)?))).optional()?.ok_or_else(denied)?;
    let (b, link, data, end, issued, writer, route, execution, pool, offer, hold, poll) = row;
    let bid: Signed<Bid> = decode(&b).map_err(|_| denied())?;
    let binding: Signed<BidBinding> = decode(&link).map_err(|_| denied())?;
    let provision: Provision = decode(&data).map_err(|_| denied())?;
    let pin = &provision.machine.body.host;
    let release = end
        .as_deref()
        .map(decode::<Signed<Release>>)
        .transpose()
        .map_err(|_| denied())?;
    if bid.body.reference() != reference
        || bid.body.issued != issued
        || bid.body.route != route
        || pin.owner.guild.key != key
        || pin.owner.member != writer
        || pin.pool != pool
        || pin.device.execution != execution
        || !binding.binds(pin, &provision, &bid)
        || document(&binding)? != link
        || provision.offer.body.reference() != offer
        || provision.request.hold.body.reservation != hold
        || provision.request.poll.body.id != poll
        || release
            .as_ref()
            .is_some_and(|r| r.body.bid != reference || !r.authentic(key))
    {
        return Err(denied());
    }
    Ok(Reserved {
        bid,
        binding,
        provision,
        release,
    })
}

fn replay(db: &Connection, p: &Provision, key: &str) -> Result<Option<Reserved>> {
    let id = db
        .query_row(
            "SELECT reference FROM scoped_bids WHERE execution=?1 AND poll=?2",
            params![p.machine.body.host.device.execution, p.request.poll.body.id],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    id.map(|s| reservation(db, &s, key)).transpose()
}

impl Reserved {
    pub(super) fn current(&self, v: &Live<'_>, x: &ScopedOffer<'_>) -> Result<bool> {
        Ok(self.provision == *x.provision
            && self.release.is_none()
            && self
                .bid
                .offered(x.route, &x.route.willing.body.writer.guild, v.now)
            && self.binding.body.poll == x.provision.request.poll.body.reference()
            && self.bid.body.expires <= v.expires
            && live::latest_fence(v.pair.provider, &self.provision.request)?)
    }
}

impl Broker {
    pub fn recover_scoped_bid(&self, pin: &Host, original: &Provision) -> Result<Signed<Bid>> {
        self.transact(|db| {
            let guild = &pin.owner.guild;
            if self.config.domain != guild.domain || &original.machine.body.host != pin {
                return Err(denied());
            }
            self.check_operator(db, guild)?;
            let k = self.control_key.as_ref().ok_or_else(denied)?;
            let old = replay(db, original, &k.public_key())?.ok_or_else(denied)?;
            if &old.provision != original || !old.binding.binds(pin, original, &old.bid) {
                return Err(denied());
            }
            Ok(old.bid)
        })
    }

    pub fn reserve_scoped(&self, home: &Broker, x: &ScopedOffer<'_>) -> Result<Signed<Bid>> {
        self.with_active(
            home,
            x,
            || Utc::now().timestamp_millis(),
            |v| {
                let b = self.reserve_bid(v, x)?;
                let end = b.body.expires;
                Ok((b, end))
            },
        )
    }
    fn reserve_bid(&self, v: &Live<'_>, x: &ScopedOffer<'_>) -> Result<Signed<Bid>> {
        let db = v.pair.provider;
        let k = self.control_key.as_ref().ok_or_else(denied)?;
        let p = x.provision;
        if let Some(old) = replay(db, p, &k.public_key())? {
            if old.current(v, x)? {
                return Ok(old.bid);
            }
            return Err(denied());
        }
        if !self.spare(db, p)? || !dispatch::advance(db, &p.request)? {
            return Err(denied());
        }
        let b = Bid {
            route: x.route.reference(),
            id: crate::random_id()?,
            issued: v.now,
            expires: v.expires,
        }
        .sign(k)
        .map_err(|_| denied())?;
        let tag = b.body.reference();
        let link = BidBinding {
            terms: None,
            bid: tag.clone(),
            poll: p.request.poll.body.reference(),
        }
        .sign(k)
        .map_err(|_| denied())?;
        let pin = &p.machine.body.host;
        let h = &p.request.hold.body;
        db.execute("INSERT INTO scoped_bids(reference,writer,route,execution,pool,offer,reservation,poll,binding,provision,bid,issued_ms)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![tag,pin.owner.member,b.body.route,pin.device.execution,pin.pool,h.offer,h.reservation,
                p.request.poll.body.id,document(&link)?,document(p)?,document(&b)?,v.now])?;
        if !reservation(db, &tag, &k.public_key())?.current(v, x)? {
            return Err(denied());
        }
        Ok(b)
    }
}
