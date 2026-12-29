use super::*;

#[derive(Clone)]
struct Case {
    job: ApprovedJob,
    task: Task,
    order: Signed<Order>,
    offers: Vec<Signed<Offer>>,
    grant: Signed<Grant>,
    permits: Vec<Signed<Permit>>,
    events: Vec<Signed<Event>>,
    delivery: Signed<Delivery>,
    receipt: Signed<Accepted>,
}

impl Case {
    fn new() -> Self {
        let job = manifest::approved();
        let task = manifest::writer(&job);
        let (mut order, offers, mut grant) = grant::assigned();
        order.body.job = job.id().to_string();
        order.body.manifest = job.digest().to_string();
        order = order.body.sign(&key(2)).unwrap();
        grant.body.order = order.body.reference();
        grant.body.task = task.digest().unwrap();
        grant = grant.body.sign(&key(1)).unwrap();
        let permits = grant::permits(&grant);
        let (events, delivery, receipt) = lifecycle::records(&grant, &permits);
        let mut c = Self {
            job,
            task,
            order,
            offers,
            grant,
            permits,
            events,
            delivery,
            receipt,
        };
        let output = c.output();
        let result = output.commitment();
        for e in &mut c.events[3..] {
            e.body.result = result.digest().to_owned();
        }
        c.delivery.body.result = result.digest().to_owned();
        c.delivery.body.bytes = result.bytes();
        c.resign();
        c
    }
    fn output(&self) -> CheckedResult {
        self.job
            .check_writing(&self.task, &results::output(4), &[])
            .unwrap()
    }
    fn valid(&self) -> bool {
        self.with_stops(&[])
    }
    fn with_stops(&self, stops: &[Event]) -> bool {
        self.with_result(stops, &self.output())
    }
    fn with_result(&self, stops: &[Event], result: &CheckedResult) -> bool {
        Trace {
            applied: &self.permits,
            events: &self.events,
            delivery: &self.delivery,
        }
        .acknowledged(
            &owner(),
            Assignment {
                job: &self.job,
                basis: Basis::Generation(&token(9)),
                order: &self.order,
                offers: &self.offers,
                grant: &self.grant,
                task: &self.task,
            },
            result,
            stops,
            &self.receipt,
        )
    }
    fn resign(&mut self) {
        let mut previous = self.grant.body.reference();
        for (i, signed) in self.events.iter_mut().enumerate() {
            signed.body.previous = previous;
            signed.body.sequence = (i + 1) as u32;
            *signed = signed.body.clone().sign(&key(3)).unwrap();
            previous = signed.body.reference();
        }
        self.delivery.body.event = previous;
        self.delivery = self.delivery.body.clone().sign(&key(3)).unwrap();
        self.receipt.body.delivery = self.delivery.body.reference();
        self.receipt = self.receipt.body.clone().sign(&key(1)).unwrap();
    }
    fn denied(&self, edit: impl FnOnce(&mut Self)) {
        let mut other = self.clone();
        edit(&mut other);
        other.resign();
        assert!(!other.valid())
    }
}

#[test]
fn identical_output_from_another_slot_cannot_be_used_as_the_expected_result() {
    let mut c = Case::new();
    let mut other = c.task.clone();
    other.slot = token(41);
    let checked = c
        .job
        .check_writing(&other, &results::output(4), &[])
        .unwrap();
    let result = checked.commitment();
    assert_eq!(result.bytes(), c.output().commitment().bytes());
    assert!(c.valid());
    for e in &mut c.events[3..] {
        e.body.result = result.digest().to_owned();
    }
    c.delivery.body.result = result.digest().to_owned();
    c.resign();
    assert!(!c.with_result(&[], &checked));
    assert!(!c.valid());
}

#[test]
fn no_claim_without_start_no_completion_without_handback() {
    let c = Case::new();
    assert!(c.valid());
    for i in 0..5 {
        c.denied(|x| {
            x.events.remove(i);
        });
        c.denied(|x| x.events[i].body.local_barrier += 1);
        c.denied(|x| x.events[i].body.stop_revision += 1);
        c.denied(|x| x.events[i].body.grant = hash(31));
        c.denied(|x| x.events[i].body.permit = hash(27));
        let mut altered = c.clone();
        altered.events[i] = altered.events[i].body.clone().sign(&key(2)).unwrap();
        assert!(!altered.valid());
    }
    c.denied(|x| x.events[1].body.kind = Kind::NoStart);
    c.denied(|x| x.events[2].body.kind = Kind::Interrupted);
    c.denied(|x| x.events[2].body.kind = Kind::Started);
    c.denied(|x| x.events[3].body.result = hash(29));
    c.denied(|x| x.events[4].body.kind = Kind::Finished);
    c.denied(|x| x.events[1].body.observed = START + 149);
    c.denied(|x| x.events[2].body.observed = START + 30_099);
}

#[test]
fn expiry_of_the_applied_permit_is_the_exclusive_acceptance_boundary() {
    let mut c = Case::new();
    let expiry = c.permits[1].body.expires;
    c.receipt.body.accepted = expiry - 1;
    c.resign();
    assert!(c.valid());
    c.denied(|x| x.receipt.body.accepted = expiry);
    c.denied(|x| x.receipt.body.accepted = x.delivery.body.issued - 1);
    c.denied(|x| x.delivery.body.issued = x.events.last().unwrap().body.observed - 1);
    c.events[3].body.observed = expiry - 1;
    c.events[4].body.observed = expiry - 1;
    c.delivery.body.issued = expiry - 1;
    let previous = c.permits[0].body.expires;
    c.events[2].body.observed = previous - 1;
    c.resign();
    assert!(c.valid());
    c.denied(|x| x.events[2].body.observed = previous);
}

#[test]
fn lost_successor_does_not_change_the_workers_deadline() {
    let mut c = Case::new();
    let first = c.permits[0].body.reference();
    c.events.remove(2);
    for e in &mut c.events {
        e.body.permit = first.clone();
    }
    c.delivery.body.permit = first.clone();
    c.receipt.body.permit = first;
    c.resign();
    assert!(!c.valid());
    c.permits.pop();
    assert!(c.valid());
    c.denied(|x| x.receipt.body.accepted = x.permits[0].body.expires);
}

#[test]
fn mismatched_acceptance_or_result_is_not_a_receipt() {
    let c = Case::new();
    c.denied(|x| x.delivery.body.bytes += 1);
    c.denied(|x| x.delivery.body.role = Role::Score);
    c.denied(|x| x.delivery.body.grant = hash(31));
    c.denied(|x| x.delivery.body.result = hash(31));
    c.denied(|x| x.delivery.body.permit = x.permits[0].body.reference());
    c.denied(|x| x.receipt.body.grant = hash(32));
    c.denied(|x| x.receipt.body.permit = x.permits[0].body.reference());
    let mut x = c.clone();
    x.grant.body.lease = token(89);
    x.grant = x.grant.body.sign(&key(1)).unwrap();
    assert!(!x.valid());
    let mut x = c.clone();
    x.receipt = x.receipt.body.sign(&key(3)).unwrap();
    assert!(!x.valid());
    let mut x = c;
    x.delivery = x.delivery.body.sign(&key(1)).unwrap();
    assert!(!x.valid());
}

fn frozen(c: &Case, index: usize, kind: Kind, revision: u32) -> Case {
    let mut x = c.clone();
    let mut stop = x.events[index - 1].clone();
    stop.body.stop = token(61);
    stop.body.kind = kind;
    x.events.insert(index, stop);
    for event in &mut x.events[index..] {
        event.body.stop_revision = revision;
    }
    x.resign();
    x
}

#[test]
fn completion_after_stop_requires_the_durable_decision_and_no_renewal() {
    let c = Case::new();
    for kind in [Kind::Intake, Kind::Finish] {
        let x = frozen(&c, 3, kind, 3);
        let proof = x.events[3].body.clone();
        assert!(x.with_stops(std::slice::from_ref(&proof)));
        assert!(!x.valid());
        let mut other = proof.clone();
        other.stop = token(62);
        assert!(!x.with_stops(&[other]));
        for (index, revision) in [(1, 3), (2, 3), (3, 1), (3, 2)] {
            let y = frozen(&c, index, kind, revision);
            assert!(!y.with_stops(std::slice::from_ref(&y.events[index].body)));
        }
        let mut y = frozen(&x, 4, kind, 4);
        assert!(!y.with_stops(&[proof.clone(), y.events[4].body.clone()]));
        y.events[4].body.stop = token(63);
        y.resign();
        assert!(y.with_stops(&[proof.clone(), y.events[4].body.clone()]));
        y.receipt.body.accepted = y.permits[1].body.expires;
        y.resign();
        assert!(!y.with_stops(&[proof, y.events[4].body.clone()]));
    }
    let x = frozen(&c, 3, Kind::Emergency, 3);
    assert!(!x.with_stops(std::slice::from_ref(&x.events[3].body)));
}

#[test]
fn ordered_successor_chain_has_a_fixed_upper_bound() {
    let c = Case::new();
    let mut permits = c.permits;
    for sequence in 3..=33 {
        let last = &permits.last().unwrap().body;
        let next = Permit {
            sequence,
            predecessor: last.reference(),
            issued: last.issued + 1,
            expires: last.expires + 1,
            ..last.clone()
        };
        permits.push(next.sign(&key(1)).unwrap());
        assert_eq!(
            c.grant.permits(&key(1).public_key(), &permits),
            sequence <= 32
        );
    }
}
