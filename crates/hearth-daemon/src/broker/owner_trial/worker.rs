use super::{
    registry::{Lab, Witness, instant},
    wire::{Offer, Record, Signed, id},
};
use crate::SignedRequest;
use hearth_client::{
    auth::{answer_payload, request_payload, sha256_hex},
    device::{Report, ReportReply, Target},
};
use hearth_core::{SecretKey, verify_signature};

pub struct Worker {
    pub witness: Witness,
    control: SecretKey,
    pub execution: SecretKey,
    pub instance: String,
    pub barrier: u32,
    pub consent: u32,
    pub closed: u32,
    sequence: u32,
    challenge: Option<String>,
}

impl Worker {
    pub fn enroll(home: &Lab, device: u32, generation: u32, seed: u8, at: i64) -> Self {
        let control = SecretKey::from_seed([30 + seed; 32]);
        let execution = SecretKey::from_seed([80 + seed; 32]);
        let target = Target {
            id: id(device),
            generation,
        };
        let witness = home.enroll(target, &control, 100 + u32::from(seed), at);
        let card = super::pins::Card::read(&witness, &execution.public_key());
        assert!(home.verify_card(&witness, &execution.public_key(), card, at));
        Self {
            witness,
            control,
            execution,
            instance: id(200 + u32::from(seed)),
            barrier: 0,
            consent: 0,
            closed: 0,
            sequence: 0,
            challenge: None,
        }
    }

    pub fn report(&mut self, home: &Lab, at: i64) -> Option<ReportReply> {
        let pin = &self.witness.pin;
        let target = &self.witness.pairing.target;
        self.sequence = self.sequence.checked_add(1)?;
        let report = Report {
            version: 1,
            target: target.clone(),
            broker_key: pin.controller.clone(),
            sequence: self.sequence,
            closed_through: self.closed,
            recover: false,
            challenge: self.challenge.clone(),
        };
        let raw = serde_json::to_vec(&report).ok()?;
        let payload = request_payload(
            &pin.guild,
            &target.caller(),
            "POST",
            "/v1/devices/report?nonce=0123456789abcdef",
            instant(at).timestamp_millis(),
            &raw,
        );
        let signature = self.control.sign(&payload);
        let key = home.broker.reporting_key(target).ok()?;
        verify_signature(&key, &payload, &signature).ok()?;
        let request = SignedRequest {
            signed_at: instant(at),
            sha256: sha256_hex(payload.as_bytes()),
        };
        let r = home
            .broker
            .report(&request, &report, instant(at), || instant(at))
            .ok()?;
        let answer = answer_payload(&signature, 200, &serde_json::to_vec(&r).ok()?);
        let seal = home.broker.control_key.as_ref()?.sign(&answer);
        verify_signature(&pin.controller, &answer, &seal).ok()?;
        if r.version != 1
            || r.target != *target
            || r.sequence != self.sequence
            || r.fingerprint != self.witness.pairing.fingerprint()
        {
            return None;
        }
        Some(r)
    }

    pub fn observe(&mut self, reply: &ReportReply) {
        assert_eq!(reply.target, self.witness.pairing.target);
        if reply.stop_revision > self.closed {
            self.barrier = self.barrier.checked_add(1).unwrap();
            self.closed = reply.stop_revision;
            self.challenge = Some(reply.challenge.clone().unwrap());
        }
    }

    pub fn propose(&mut self, number: u32, at: i64) -> Signed<Offer> {
        self.consent = self.consent.checked_add(1).unwrap();
        let p = &self.witness.pairing;
        Offer {
            authority: self.witness.pin.clone(),
            target: p.target.clone(),
            fingerprint: p.fingerprint(),
            execution: self.execution.public_key(),
            instance: self.instance.clone(),
            stop: self.closed,
            barrier: self.barrier,
            consent: self.consent,
            id: id(number),
            issued: at,
            expires: at.checked_add(900).unwrap(),
        }
        .sign(&self.execution)
    }

    pub fn matches(&self, proof: &Signed<Offer>) -> bool {
        let o = &proof.body;
        let pair = &self.witness.pairing;
        o.authority == self.witness.pin
            && o.execution == self.execution.public_key()
            && o.target == pair.target
            && o.fingerprint == pair.fingerprint()
            && o.instance == self.instance
            && o.barrier == self.barrier
            && o.consent == self.consent
            && o.stop == self.closed
            && proof.verify(&o.execution)
    }
}

#[test]
fn a_worker_must_see_a_signed_stop_before_acknowledging_it() {
    use super::registry::START;
    use hearth_client::device::{Command, Scope};
    let home = Lab::new();
    let mut worker = Worker::enroll(&home, 1, 1, 1, START);
    let current =
        |worker: &Worker| home.transact(|db| worker.witness.admitted(db, &home.pin).unwrap());
    let old = worker.propose(10, START);
    assert!(worker.matches(&old));
    assert!(!current(&worker).fresh(START));
    assert!(!worker.report(&home, START).unwrap().revoked);
    assert!(current(&worker).fresh(START + 44));
    assert!(!current(&worker).fresh(START + 45));
    home.control(
        Command::Stop {
            request_id: id(91),
            scope: Scope::One {
                target: old.body.target.clone(),
            },
        },
        START + 1,
    );
    worker.closed = 1;
    assert!(worker.report(&home, START + 2).is_none());
    worker.closed = 0;
    let received = worker.report(&home, START + 2).unwrap();
    assert_eq!(current(&worker).closed_through, 0);
    worker.observe(&received);
    assert!(!worker.matches(&old));
    worker.report(&home, START + 2).unwrap();
    assert_eq!(current(&worker).closed_through, 1);
    assert!(worker.barrier > 0);
    let renewed = worker.propose(11, START + 2);
    assert!(worker.matches(&renewed));
}
