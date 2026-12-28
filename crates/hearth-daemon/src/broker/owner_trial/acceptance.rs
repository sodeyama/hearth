use super::{
    journal::{Journal, Time},
    registry::Lab,
    wire::{Accepted, Answer, Authority, Grant, LIMIT, Record, Signed, output},
};
use hearth_client::auth::request_payload;
use hearth_core::{SigningPayload, verify_signature};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Outcome {
    pub proof: Signed<Answer>,
    pub acceptance: Signed<Accepted>,
    pub serial: u64,
}

impl Outcome {
    pub fn verified(&self, j: &Journal, pin: &Authority, grant: &Signed<Grant>) -> bool {
        let g = &grant.body;
        let Some(job) = j.history(grant, pin) else {
            return false;
        };
        let Some(claim) = j.claims.get(&g.lease) else {
            return false;
        };
        let entry = &j.offers[&g.offer];
        let hold = &j.reservations[&g.reservation];
        let who = &entry.proof.body;
        let receipt = &self.acceptance.body;
        j.witnessed(entry, claim.serial, claim.at)
            && j.witnessed(entry, self.serial, receipt.at)
            && self.acceptance.verify(&pin.controller)
            && self.proof.verify(&who.execution)
            && receipt.result == self.proof.body.reference()
            && self.proof.body.grant == g.reference()
            && receipt.grant == g.reference()
            && self.proof.body.output == output(job, g.shard)
            && j.issues[&g.lease].serial < claim.serial
            && claim.serial < self.serial
            && claim.matches(g, &who.instance)
            && (claim.at..g.expires).contains(&receipt.at)
            && entry.retired.is_none_or(|n| n > self.serial)
            && hold.released == Some(self.serial)
            && hold.lost.is_none_or(|n| n > self.serial)
    }
}

impl Lab {
    pub fn receive(
        &self,
        grant: &Signed<Grant>,
        body: &[u8],
        at: Time,
        authenticate: impl FnOnce(&SigningPayload) -> String,
    ) -> Option<Signed<Accepted>> {
        if body
            .len()
            .checked_add(serde_json::to_vec(grant).ok()?.len())?
            > LIMIT
            || !grant.verify(&self.pin.controller)
        {
            return None;
        }
        let g = &grant.body;
        let offered = self.snapshot().offers.get(&g.offer)?.proof.clone();
        let worker = &offered.body.execution;
        let result = Signed::<Answer>::parse(body, worker)?;
        if result.body.grant != g.reference() {
            return None;
        }
        self.step(at, "arrival", |j, db| {
            let job = j.history(grant, &self.pin)?;
            let challenge = request_payload(
                &self.pin.guild,
                worker,
                "POST",
                &format!("owner-trial/1/{}?nonce={}", g.lease, j.serial),
                at.wall.checked_mul(1000)?,
                body,
            );
            verify_signature(worker, &challenge, &authenticate(&challenge)).ok()?;
            if let Some(prior) = j.results.get(&g.lease) {
                return (prior.proof == result && prior.verified(j, &self.pin, grant))
                    .then(|| prior.acceptance.clone());
            }
            if result.body.output != output(job, g.shard) || j.deliverable(db, self, grant)? != job
            {
                return None;
            }
            let claim = j.claims.get(&g.lease)?;
            if !claim.matches(g, &offered.body.instance)
                || claim.serial <= j.issues.get(&g.lease)?.serial
                || claim.serial >= j.serial
                || claim.at > at.wall
            {
                return None;
            }
            if j.results.keys().any(|lease| {
                let r = &j.issues[lease].request;
                r.job == job && r.shard == g.shard
            }) {
                return None;
            }
            let acceptance = Accepted {
                grant: g.reference(),
                result: result.body.reference(),
                at: at.wall,
            }
            .sign(self.broker.control_key.as_ref()?);
            let accepted = Outcome {
                proof: result,
                acceptance: acceptance.clone(),
                serial: j.serial,
            };
            j.reservations.get_mut(&g.reservation)?.released = Some(j.serial);
            j.results.insert(g.lease.clone(), accepted);
            Some(acceptance)
        })
    }
}

#[test]
fn exact_delivery_retry_requires_the_original_worker_and_never_reopens_the_shard() {
    use super::{
        allocation::Request, journal::time, registry::START, reservation::Token, wire::id,
        worker::Worker,
    };
    use hearth_client::device::Command;
    let home = Lab::new();
    let mut worker = Worker::enroll(&home, 1, 1, 1, START);
    let now = time(0);
    let selected = home.consent(&mut worker, 1, 1, now);
    let plan = home.order(3, &[&selected], now);
    home.submit(&plan, now).unwrap();
    let token = Token::new(1, &selected, 1, now, time(40));
    assert!(home.reserve(&token, now));
    let granted = home.allocate(&Request::new(&token, &plan, 2), now).unwrap();
    let answer = |index| {
        serde_json::to_vec(
            &Answer {
                grant: granted.body.reference(),
                output: output(&plan.body.job, index),
            }
            .sign(&worker.execution),
        )
        .unwrap()
    };
    let exact = answer(2);
    let deliver = |bytes: &[u8], at| {
        home.receive(&granted, bytes, at, |message| {
            worker.execution.sign(message)
        })
    };
    assert!(deliver(&exact, now).is_none());
    assert_eq!(worker.claim(&home, &granted, now), Some(id(3)));
    assert!(
        home.receive(&granted, &exact, now, |m| home.member.sign(m))
            .is_none()
    );
    assert!(deliver(&answer(3), now).is_none());
    let receipt = deliver(&exact, now).unwrap();
    let again = Token::new(2, &selected, 1, now, time(30));
    assert!(home.reserve(&again, now));
    assert!(home.allocate(&Request::new(&again, &plan, 2), now).is_err());
    home.control(
        Command::Revoke {
            target: selected.body.target.clone(),
        },
        START + 1,
    );
    assert_eq!(deliver(&exact, time(100)), Some(receipt));
    assert!(deliver(&answer(0), time(100)).is_none());
    assert!(
        home.receive(&granted, &exact, time(100), |m| home.member.sign(m))
            .is_none()
    );
    assert_eq!(home.snapshot().results.len(), 1);
}
