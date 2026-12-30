use super::*;
use crate::setup::reservations::tests::pilot::evidence::custodian;
use hearth_client::{
    document::Signed,
    managed::{Ending as End, Event, Handback, Kind, StartReport},
};
use hearth_daemon::watchdog::Outcome;
use sha2::{Digest, Sha256};
use std::{io::Write, os::unix::fs::OpenOptionsExt};

pub(super) struct Journal<'a> {
    pub(super) node: &'a Node,
    pub(super) grant: String,
    pub(super) permit: String,
    pub(super) entries: Vec<Signed<Event>>,
}

impl<'a> Journal<'a> {
    pub(super) fn new(node: &'a Node, award: &Award) -> Self {
        let mut log = Self {
            node,
            grant: award.grant.body.reference(),
            permit: award.permit.body.reference(),
            entries: vec![],
        };
        log.record(Kind::Claim, "");
        log
    }

    pub(super) fn record(&mut self, kind: Kind, result: &str) {
        let sequence = self.entries.len() as u32 + 1;
        let previous = self
            .entries
            .last()
            .map_or_else(|| self.grant.clone(), |e| e.body.reference());
        let event = Event {
            grant: self.grant.clone(),
            sequence,
            previous,
            permit: self.permit.clone(),
            kind,
            stop: String::new(),
            local_barrier: self.node.consent.local_barrier,
            stop_revision: self.node.consent.stop_revision,
            result: result.into(),
            observed: now(),
        }
        .sign(&key(self.node.n + 10))
        .unwrap();
        let dir = self.node.local.host_directory();
        let path = dir.join(format!("{}-{sequence}.json", self.grant));
        let mut file = fs::File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        file.write_all(&serde_json::to_vec(&event).unwrap())
            .unwrap();
        file.sync_all().unwrap();
        fs::File::open(dir).unwrap().sync_all().unwrap();
        let stored: Signed<Event> = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(stored, event);
        self.entries.push(stored);
    }

    pub(super) fn start(&mut self, home: &Broker) {
        let pair = self.begin();
        assert!(home.note_start(&pair).unwrap());
        assert!(!home.note_start(&pair).unwrap());
    }
    pub(super) fn begin(&mut self) -> StartReport {
        self.record(Kind::Started, "");
        self.announcement()
    }
    pub(super) fn announcement(&self) -> StartReport {
        StartReport {
            claim: self.entries[0].clone(),
            started: self.entries[1].clone(),
        }
    }

    pub(super) fn release(
        &self,
        book: &mut Book,
        unit: Fingerprint,
        outcome: Outcome,
        digest: &str,
    ) -> Signed<Handback> {
        let ending = match outcome {
            Outcome::Completed if !digest.is_empty() => End::Finished,
            Outcome::Interrupted if digest.is_empty() => End::Interrupted,
            _ => panic!("no matched child exit"),
        };
        let reservation = book.outstanding().unwrap().unwrap();
        let target = book.target(&reservation).unwrap();
        assert_eq!(target.unit, Some(unit));
        assert_eq!(target.attempt.map(hex::encode), Some(self.grant.clone()));
        let observed = now();
        let payload = hearth_core::SigningPayload::new("hearth/test/mlx-exit/v1")
            .field(&self.grant)
            .field(unit)
            .field(digest)
            .field(observed.to_be_bytes());
        let exit = Exit {
            target,
            ending: Ending::Reaped,
            proof: Sha256::digest(payload.as_bytes()).into(),
        };
        self.release_bound(book, exit, ending, digest, observed)
    }

    pub(super) fn release_bound(
        &self,
        book: &mut Book,
        exit: Exit,
        ending: End,
        digest: &str,
        observed: i64,
    ) -> Signed<Handback> {
        let reservation = book.outstanding().unwrap().unwrap();
        assert_eq!(book.target(&reservation).unwrap(), exit.target);
        assert_eq!(
            exit.target.attempt.map(hex::encode),
            Some(self.grant.clone())
        );
        let unit = exit.target.unit.unwrap();
        let mut host = custodian(self.node, exit);
        assert_eq!(book.record_exit(&reservation, &host).unwrap(), exit);
        assert_eq!(book.outstanding().unwrap(), Some(reservation));
        let receipt = book.hand_back(&reservation, &mut host).unwrap();
        assert!(book.outstanding().unwrap().is_none());
        Handback {
            grant: self.grant.clone(),
            reservation: reservation.commitment(),
            unit: hex::encode(unit),
            ending,
            result: digest.into(),
            exit: hex::encode(exit.proof),
            confirmation: hex::encode(receipt.confirmation),
            observed,
        }
        .sign(&key(self.node.n + 20))
        .unwrap()
    }
}

#[tokio::test]
async fn owner_events_and_the_return_refer_to_the_same_persisted_unit() {
    let mut lab = Pilot::open(1).await;
    let node = &mut lab.nodes[0];
    let (mut book, held, request, reply) = node.poll(&lab.home, &lab.plan, 1);
    let source = Assignment {
        home: &lab.home,
        plan: &lab.plan,
        request: &request,
        reply: &reply,
    };
    let mut guard = Backend {
        node,
        state: &Cell::new(State::Ready),
        starts: 0,
    };
    let mut log = Journal::new(node, reply.award.as_ref().unwrap());
    let unit = [92; 32];
    source
        .before_inputs(&mut book, held, &mut guard)
        .unwrap()
        .prepare(&mut book, unit)
        .unwrap()
        .launch(&mut book)
        .unwrap();
    log.start(&lab.home);
    let handback = log.release(&mut book, unit, Outcome::Interrupted, "");
    book.verified_return(&request, &reply, &handback, now())
        .unwrap();
    assert_eq!(handback.body.unit, hex::encode(unit));
    assert_eq!(log.announcement().started.body.grant, handback.body.grant);
    assert_eq!(log.entries.len(), 2);
}
