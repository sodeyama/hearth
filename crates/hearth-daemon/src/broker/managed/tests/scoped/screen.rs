use super::*;
use crate::ScopedOffer;
use hearth_client::{
    invitation::Transcript,
    managed::{Offer, Poll, PoolHold, Request},
    scoped::{LocalState, Machine, Provision, Route},
};

pub(super) struct Rig {
    pub job: String,
    pub invite: Option<String>,
    pub route: Route,
    pub p: Provision,
    pub machine: String,
}

pub(super) fn install(l: &Lab, owner: &Account, member: u8, n: u8) -> Host {
    let (host, proof) = l.install_for(
        n,
        owner,
        &key(member),
        &key(n + 80),
        &key(n + 100),
        &key(n + 120),
    );
    l.broker
        .enroll_execution_at(&host, &proof, || BASE + 20)
        .unwrap();
    l.broker
        .transact(|db| {
            db.execute(
                "UPDATE owner_devices SET last_seen_s=?1 WHERE id=?2",
                params![Utc::now().timestamp(), host.device.target.id],
            )?;
            Ok(())
        })
        .unwrap();
    host
}

impl Rig {
    pub(super) fn new(
        home: &Lab,
        provider: &Lab,
        doc: Option<&Transcript>,
        s: &Submission,
        host: &Host,
        member: u8,
        n: u8,
    ) -> Self {
        let now = Utc::now().timestamp_millis();
        let route = locks::route(home, provider, member, doc, s, now);
        let mut r = Self {
            job: s.approval.review.body.job.clone(),
            invite: doc.map(|d| d.invitation.body.id.clone()),
            p: Self::evidence(&route, host, member, n, 1, now),
            route,
            machine: String::new(),
        };
        r.machine = r.p.machine.body.reference();
        r
    }

    pub(super) fn evidence(
        route: &Route,
        host: &Host,
        member: u8,
        n: u8,
        seq: u8,
        now: i64,
    ) -> Provision {
        let machine = Machine {
            route: route.reference(),
            host: host.clone(),
            memory_gib: 4,
            revision: seq.into(),
            local_barrier: 0,
            stop_revision: 0,
            issued: now,
            expires: now + 120_000,
        }
        .sign(&key(member))
        .unwrap();
        let exec = key(n + 100);
        let offer = Offer {
            owner: host.owner.clone(),
            device: host.device.clone(),
            instance: host.instance.clone(),
            local_barrier: 0,
            stop_revision: 0,
            consent_revision: seq.into(),
            policy: machine.body.reference(),
            id: id(seq),
            issued: now,
            expires: now + 110_000,
        }
        .sign(&exec)
        .unwrap();
        let hold = PoolHold {
            host: host.clone(),
            offer: offer.body.reference(),
            reservation: format!("{n:02x}{seq:02x}").repeat(16),
            epoch: seq.into(),
            memory_gib: 4,
            issued: now,
            expires: now + 100_000,
        }
        .sign(&key(n + 120))
        .unwrap();
        let poll = Poll {
            home: host.owner.guild.clone(),
            target: host.device.target.clone(),
            offer: offer.body.reference(),
            hold: hold.body.reference(),
            id: id(seq),
            issued: now,
        }
        .sign(&exec)
        .unwrap();
        Provision {
            machine,
            offer,
            request: Request { hold, poll },
        }
    }

    pub(super) fn local(&self) -> Option<LocalState<'_>> {
        let h = &self.p.request.hold.body;
        Some(LocalState {
            host: &h.host,
            active_machine: Some(&self.machine),
            active_offer: &h.offer,
            revision: self.p.machine.body.revision,
            last_seen_ms: h.issued,
            begins_ms: h.issued,
            ends_ms: h.expires,
            local_barrier: 0,
            stop_revision: 0,
            reservation: &h.reservation,
            epoch: h.epoch,
            memory_gib: 4,
        })
    }

    pub(super) fn offer<'a>(
        &'a self,
        local: &'a dyn Fn() -> Option<LocalState<'a>>,
    ) -> ScopedOffer<'a> {
        ScopedOffer {
            job: &self.job,
            invitation: self.invite.as_deref(),
            route: &self.route,
            provision: &self.p,
            local,
        }
    }
}

#[test]
fn the_last_local_read_and_stale_or_stopped_hardware_can_each_block_a_match() {
    use std::cell::Cell;
    let home = Lab::new();
    let other = Lab::for_domain("join.example");
    let doc = locks::link(&home.broker, &other.broker);
    let writer = participant(&other, 41);
    let pin = install(&other, &writer, 41, 1);
    let s = locks::prepare(&home, &[writer], 7);
    let r = Rig::new(&home, &other, Some(&doc), &s, &pin, 41, 1);
    let a = &home.broker;
    let b = &other.broker;
    let local = || r.local();
    let x = r.offer(&local);
    assert!(b.ready_scoped(a, &x));
    let seen = Cell::new(false);
    assert!(!b.ready_scoped(
        a,
        &r.offer(&|| if seen.replace(true) { None } else { r.local() })
    ));
    assert!(seen.get());
    assert!(!b.ready_scoped(a, &r.offer(&|| None)));
    let update = |age: i64, rev: u32| {
        b.transact(|db| {
            db.execute(
                "UPDATE owner_devices SET last_seen_s=?1,stop_revision=?2,closed_through=?2",
                params![Utc::now().timestamp() - age, rev],
            )?;
            Ok(())
        })
        .unwrap()
    };
    update(45, 0);
    assert!(!b.ready_scoped(a, &x));
    update(0, 0);
    assert!(b.ready_scoped(a, &x));
    update(0, 1);
    assert!(!b.ready_scoped(a, &x));
}

#[test]
fn a_lower_owner_limit_restricts_both_pending_and_previously_chosen_work() {
    let mut l = Lab::new();
    l.broker.config.policy.max_leases_per_worker = 2;
    let w = participant(&l, 41);
    let first = install(&l, &w, 41, 1);
    let second = install(&l, &w, 41, 2);
    let s = locks::prepare(&l, &[w], 9);
    let x = Rig::new(&l, &l, None, &s, &first, 41, 1);
    let y = Rig::new(&l, &l, None, &s, &second, 41, 2);
    let a = || x.local();
    let b = || y.local();
    let home = &l.broker;
    let bid = home.reserve_scoped(home, &x.offer(&a)).unwrap();
    let next = home.reserve_scoped(home, &y.offer(&b)).unwrap();
    let old = home
        .choose_scoped(home, &x.offer(&a), &bid)
        .unwrap()
        .unwrap();
    let mut config = home.config.clone();
    config.policy.max_leases_per_worker = 1;
    let current = Broker::open(config).unwrap().with_device_control().unwrap();
    let c = &current;
    assert!(!c.current_scoped(c, &x.offer(&a), &old));
    assert!(c.choose_scoped(c, &y.offer(&b), &next).is_err());
    assert_eq!(c.recover_scoped_bid(&second, &y.p).unwrap(), next);
    let proof = super::release::proof(&y, &next, 2);
    c.release_scoped(c, &y.job, &y.route, &next, &proof)
        .unwrap();
    assert!(c.current_scoped(c, &x.offer(&a), &old));
}
