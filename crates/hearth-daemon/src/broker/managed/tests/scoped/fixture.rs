use super::*;
use super::{
    assess::{advertise, terms},
    screen::{Rig, install},
};
use hearth_client::{
    auth::sha256_hex,
    managed::{Delivery, Ending, Event, Grant, Handback, Kind, Permit, Role, WritingProof},
    scoped::{PrivateDelivery, Rehearsal, Trial, Written},
};
use hearth_core::{Completion, FinishReason, ShardEncoder, ShardOutput};

pub(super) struct ProofCase {
    pub rig: Rig,
    pub trial: Trial,
    pub out: ShardOutput,
    pub capture: PrivateDelivery,
}

pub(super) fn two() -> (Lab, Lab, ProofCase) {
    let a = Lab::new();
    let b = Lab::for_domain("away.example");
    let link = locks::link(&a.broker, &b.broker);
    let writer = participant(&b, 41);
    let pin = install(&b, &writer, 41, 1);
    let file = locks::prepare(&a, &[writer], 7);
    for i in 61..=63 {
        advertise(&a, &participant(&a, i), 2, 1);
    }
    let rig = Rig::new(&a, &b, Some(&link), &file, &pin, 41, 1);
    let case = ProofCase::new(&a, &b, &file, rig, 41, 1);
    (a, b, case)
}

impl ProofCase {
    pub(super) fn new(
        a: &Lab,
        b: &Lab,
        file: &Submission,
        rig: Rig,
        writer: u8,
        device: u8,
    ) -> Self {
        Self::for_author(a, b, file, rig, writer, device, 2)
    }
    pub(super) fn for_author(
        a: &Lab,
        b: &Lab,
        file: &Submission,
        rig: Rig,
        writer: u8,
        device: u8,
        author: u8,
    ) -> Self {
        Self::from_output(a, b, file, rig, (writer, device, author), None)
    }

    pub(super) fn from_output(
        a: &Lab,
        b: &Lab,
        file: &Submission,
        rig: Rig,
        actors: (u8, u8, u8),
        provided: Option<ShardOutput>,
    ) -> Self {
        let (writer, device, author) = actors;
        let h = &a.broker;
        let p = &b.broker;
        let local = || rig.local();
        let x = rig.offer(&local);
        let bid = p.reserve_scoped(h, &x).unwrap();
        let selection = p.choose_scoped(h, &x, &bid).unwrap().unwrap();
        let limits = terms(a, b, &selection, 8, 25.0);
        let prep = p
            .prepare_scoped_budget(h, &x, &selection, &limits)
            .unwrap()
            .unwrap();
        let budget = p
            .commit_scoped_budget(h, &x, &selection, &prep)
            .unwrap()
            .unwrap();
        let issued = Utc::now().timestamp_millis();
        let expires = budget.preparation.pledge.body.expires;
        let approval = Rehearsal {
            commitment: budget.commitment.body.reference(),
            id: id(device),
            issued,
            expires,
        }
        .sign(&key(author))
        .unwrap();
        let job = file.verify(&a.owner, file.stage.body.issued).unwrap();
        let task = job.writing_task(&selection).unwrap();
        let out = provided.unwrap_or_else(|| {
            let answer = Completion {
                text: format!("answer {}", task.shard),
                tokens: None,
                finish_reason: FinishReason::Stop,
            };
            let rollouts_per_prompt = job.draft().rollouts_per_prompt;
            ShardEncoder {
                items: task.start..task.end,
                rollouts_per_prompt,
                verifier: None,
            }
            .encode(&vec![
                answer;
                ((task.end - task.start) * rollouts_per_prompt)
                    as usize
            ])
            .unwrap()
        });
        let checked = job.check_writing(&selection, &out, &[]).unwrap();
        let c = checked.commitment();
        let written = Written {
            rehearsal: approval.body.reference(),
            task: c.task().into(),
            result: c.digest().into(),
            output: sha256_hex(&out.bytes),
            bytes: c.bytes(),
            observed: issued,
        };
        let trial = Trial {
            selection,
            budget,
            approval,
        };
        let capture = Self::sign(p, &rig, &trial, written, writer, device);
        Self {
            rig,
            trial,
            out,
            capture,
        }
    }

    fn sign(b: &Broker, r: &Rig, t: &Trial, w: Written, member: u8, n: u8) -> PrivateDelivery {
        let operator = b.control_key.as_ref().unwrap();
        let exec = key(n + 100);
        let c = &t.selection.choice.body;
        let h = &r.p.request.hold.body;
        let issued = t.approval.body.issued;
        let expires = t.approval.body.expires;
        let grant = Grant {
            order: t.approval.body.reference(),
            offer: h.offer.clone(),
            lease: c.lease.clone(),
            shard: c.shard,
            attempt: c.attempt,
            task: w.task.clone(),
            reservation: h.reservation.clone(),
            issued,
            expires,
        }
        .sign(operator)
        .unwrap();
        let tag = grant.body.reference();
        let permit = Permit {
            grant: tag.clone(),
            sequence: 1,
            predecessor: tag.clone(),
            issued,
            expires,
        }
        .sign(operator)
        .unwrap();
        let mut prev = tag.clone();
        let events = std::array::from_fn(|i| {
            let e = Event {
                grant: tag.clone(),
                sequence: i as u32 + 1,
                previous: prev.clone(),
                permit: permit.body.reference(),
                kind: [Kind::Claim, Kind::Started, Kind::Finished, Kind::Released][i],
                stop: String::new(),
                local_barrier: 0,
                stop_revision: 0,
                observed: issued,
                result: if i >= 2 {
                    w.result.clone()
                } else {
                    String::new()
                },
            };
            prev = e.reference();
            e.sign(&exec).unwrap()
        });
        let handback = Handback {
            grant: tag.clone(),
            reservation: grant.body.reservation.clone(),
            unit: hash(n),
            ending: Ending::Finished,
            result: w.result.clone(),
            exit: hash(19),
            confirmation: hash(27),
            observed: issued,
        }
        .sign(&key(n + 120))
        .unwrap();
        let delivery = Delivery {
            grant: tag,
            event: prev,
            permit: permit.body.reference(),
            role: Role::Generate,
            result: w.result.clone(),
            bytes: w.bytes,
            issued,
        }
        .sign(&exec)
        .unwrap();
        let proof = WritingProof {
            events,
            handback,
            delivery,
        };
        PrivateDelivery {
            writer: w.sign(&key(member)).unwrap(),
            grant,
            permit,
            proof,
        }
    }
}
#[test]
fn a_trial_proof_requires_an_explicit_rehearsal_after_a_real_budget_reservation() {
    let (a, b, c) = two();
    assert!(c.trial.approval.authentic(&a.owner.key));
    assert!(
        c.capture
            .writer
            .authentic(&c.rig.route.willing.body.writer.key)
    );
    assert_eq!(
        c.capture.writer.body.rehearsal,
        c.trial.approval.body.reference()
    );
    assert_eq!(
        c.capture.grant.body.order,
        c.trial.approval.body.reference()
    );
    assert_eq!(c.capture.writer.body.output, sha256_hex(&c.out.bytes));
    assert!(
        c.capture
            .grant
            .permits(&b.owner.guild.key, &[c.capture.permit])
    );
    assert!(
        c.capture
            .proof
            .handback
            .authentic(&c.rig.p.machine.body.host.enforcer)
    );
    assert!(a.broker.jobs().unwrap().is_empty() && b.broker.jobs().unwrap().is_empty());
}
