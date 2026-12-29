use super::*;
use crate::{
    device::Target,
    managed::{Device, Host, Offer, Poll, PoolHold, Request},
};

pub(super) fn pairing(route: &Route) -> crate::device::Pairing {
    let writer = &route.willing.body.writer;
    crate::device::Pairing::issue(
        &writer.member,
        &writer.guild.key,
        Target {
            id: "33".repeat(16),
            generation: 2,
        },
        &"87".repeat(16),
        &key(17),
        98,
    )
    .unwrap()
}

pub(super) fn host(route: &Route) -> Host {
    Host {
        owner: route.willing.body.writer.clone(),
        device: Device {
            target: Target {
                id: "33".repeat(16),
                generation: 2,
            },
            pairing: pairing(route).fingerprint(),
            execution: key(7).public_key(),
        },
        enforcer: key(8).public_key(),
        instance: "55".repeat(16),
        pool: "66".repeat(32),
    }
}

pub(super) fn provision(route: &Route, job: &ScopedJob) -> Provision {
    let host = host(route);
    let machine = Machine {
        route: route.reference(),
        host: host.clone(),
        memory_gib: job.draft().min_vram_gb + 1,
        revision: 9,
        local_barrier: 4,
        stop_revision: 3,
        issued: 112000,
        expires: 160000,
    }
    .sign(&key(3))
    .unwrap();
    let offer = Offer {
        owner: host.owner.clone(),
        device: host.device.clone(),
        instance: host.instance.clone(),
        local_barrier: 4,
        stop_revision: 3,
        consent_revision: 9,
        policy: machine.body.reference(),
        id: "77".repeat(16),
        issued: 113000,
        expires: 159000,
    }
    .sign(&key(7))
    .unwrap();
    let hold = PoolHold {
        host: host.clone(),
        offer: offer.body.reference(),
        reservation: "88".repeat(32),
        epoch: 5,
        memory_gib: job.draft().min_vram_gb,
        issued: 114000,
        expires: 155000,
    }
    .sign(&key(8))
    .unwrap();
    let poll = Poll {
        home: host.owner.guild,
        target: host.device.target,
        offer: offer.body.reference(),
        hold: hold.body.reference(),
        id: "99".repeat(16),
        issued: 115000,
    }
    .sign(&key(7))
    .unwrap();
    Provision {
        machine,
        offer,
        request: Request { hold, poll },
    }
}

#[test]
fn losing_local_approval_or_the_exact_reservation_stops_the_selected_writer() {
    for peer in [false, true] {
        let (job, r, doc) = route::ticket(peer);
        let p = provision(&r, &job);
        let m = &p.machine.body;
        let reference = m.reference();
        let mut s = LocalState {
            host: &m.host,
            active_machine: Some(&reference),
            active_offer: &p.request.hold.body.offer,
            last_seen_ms: 110000,
            begins_ms: 114000,
            ends_ms: 155000,
            revision: 9,
            local_barrier: 4,
            stop_revision: 3,
            reservation: &p.request.hold.body.reservation,
            epoch: 5,
            memory_gib: job.draft().min_vram_gb,
        };
        let accepts = |s: &LocalState<'_>, now| p.current(&job, &r, s, doc.as_ref(), now);
        assert!(accepts(&s, 120000));
        assert_eq!(
            p.authorized_until(&job, &r, &s, doc.as_ref(), 120000),
            Some(155000)
        );
        s.last_seen_ms = 75000;
        assert!(!accepts(&s, 120000));
        s.last_seen_ms = 75001;
        assert_eq!(
            p.authorized_until(&job, &r, &s, doc.as_ref(), 120000),
            Some(120001)
        );
        s.last_seen_ms = 120001;
        assert!(!accepts(&s, 120000));
        s.last_seen_ms = 110000;
        s.begins_ms += 1;
        assert!(!accepts(&s, 120000));
        s.begins_ms -= 1;
        s.ends_ms -= 1;
        assert!(!accepts(&s, 120000));
        s.ends_ms += 1;
        let mut changed = p.clone();
        changed.offer.body.id = "90".repeat(16);
        changed.offer = changed.offer.body.sign(&key(7)).unwrap();
        let req = &mut changed.request;
        req.hold.body.offer = changed.offer.body.reference();
        req.hold = req.hold.body.clone().sign(&key(8)).unwrap();
        req.poll.body.offer = req.hold.body.offer.clone();
        req.poll.body.hold = req.hold.body.reference();
        req.poll = req.poll.body.clone().sign(&key(7)).unwrap();
        assert!(changed.eligible(&job, &r, s.host, doc.as_ref(), 120000));
        assert!(!changed.current(&job, &r, &s, doc.as_ref(), 120000));
        assert!(!accepts(&s, 114999));
        assert!(!accepts(&s, 155000));
        s.active_machine = None;
        assert!(!accepts(&s, 120000));
        s.active_machine = Some(&reference);
        s.epoch += 1;
        assert!(!accepts(&s, 120000));
        s.epoch -= 1;
        s.local_barrier += 1;
        assert!(!accepts(&s, 120000));
        s.local_barrier -= 1;
        s.stop_revision += 1;
        assert!(!accepts(&s, 120000));
        s.stop_revision -= 1;
        s.revision += 1;
        assert!(!accepts(&s, 120000));
        s.revision -= 1;
        let replaced = "01".repeat(32);
        s.reservation = &replaced;
        assert!(!accepts(&s, 120000));
    }
}

#[test]
fn even_a_real_hold_cannot_exceed_memory_or_outlive_the_offer() {
    let (job, r, doc) = route::ticket(true);
    let p = provision(&r, &job);
    let accepts = |v: &Provision| v.eligible(&job, &r, &p.machine.body.host, doc.as_ref(), 120000);
    for (memory, expiry) in [(1, 155000), (4, 155000), (2, 159001)] {
        let mut bad = p.clone();
        let req = &mut bad.request;
        req.hold.body.memory_gib = memory;
        req.hold.body.expires = expiry;
        req.hold = req.hold.body.clone().sign(&key(8)).unwrap();
        req.poll.body.hold = req.hold.body.reference();
        req.poll = req.poll.body.clone().sign(&key(7)).unwrap();
        assert!(req.current(&p.machine.body.host, 120000));
        assert!(!accepts(&bad));
    }
    let mut bad = p.clone();
    bad.machine = bad.machine.body.sign(&key(20)).unwrap();
    assert!(!accepts(&bad));
    let mut wrong = r.clone();
    wrong.partner.as_mut().unwrap().body.ceiling_ncu = 2.0;
    let revised = wrong.partner.take().unwrap().body;
    wrong.partner = Some(revised.sign(&key(20)).unwrap());
    assert!(wrong.permits(&job, &p.machine.body.host.owner, doc.as_ref(), 120000));
    assert!(!p.eligible(&job, &wrong, &p.machine.body.host, doc.as_ref(), 120000));
}
