mod persistence;

use super::dispatch::{pool, request};
use super::*;
use hearth_client::managed::{
    Delivery, Disposition, Ending, Event, Handback, Kind, OrderRuntime, OwnerPlan, OwnerRun,
    Policy, Request, Role, WritingProof,
};
use hearth_core::{Completion, FinishReason, ShardEncoder, ShardOutput};

pub(super) fn valid(
    plan: &OwnerPlan,
    policy: &Policy,
    r: &Request,
    d: &Disposition,
) -> (WritingProof, ShardOutput) {
    let run = OwnerRun {
        plan,
        policy,
        request: r,
        reply: d,
    };
    let public = &policy.host.device.execution;
    let n = (1..=3)
        .find(|n| &key(*n + 3).public_key() == public)
        .unwrap();
    let a = run.reply.award.as_ref().unwrap();
    let g = &a.grant.body;
    let o = &run.plan.offers[(n - 1) as usize].body;
    let answer = Completion {
        text: "yes".into(),
        tokens: None,
        finish_reason: FinishReason::Stop,
    };
    let t = &a.task;
    let output = ShardEncoder {
        items: t.start..t.end,
        rollouts_per_prompt: 1,
        verifier: None,
    }
    .encode(&vec![answer; (t.end - t.start) as usize])
    .unwrap();
    let job = plan.verified().unwrap();
    let result = job.check_writing(t, &output, &[]).unwrap();
    let c = result.commitment();
    let mut prev = g.reference();
    let kinds = [Kind::Claim, Kind::Started, Kind::Finished, Kind::Released];
    let events = std::array::from_fn(|i| {
        let e = Event {
            grant: g.reference(),
            sequence: i as u32 + 1,
            previous: prev.clone(),
            permit: a.permit.body.reference(),
            kind: kinds[i],
            stop: String::new(),
            local_barrier: o.local_barrier,
            stop_revision: o.stop_revision,
            result: if i < 2 {
                String::new()
            } else {
                c.digest().into()
            },
            observed: g.issued + 10 * i as i64,
        };
        prev = e.reference();
        e.sign(&key(n + 3)).unwrap()
    });
    let handback = Handback {
        grant: g.reference(),
        reservation: g.reservation.clone(),
        unit: hash(111),
        ending: Ending::Finished,
        result: c.digest().into(),
        exit: hash(112),
        confirmation: hash(113),
        observed: g.issued + 25,
    }
    .sign(&key(n + 50))
    .unwrap();
    let delivery = Delivery {
        grant: g.reference(),
        event: prev,
        permit: a.permit.body.reference(),
        role: Role::Generate,
        result: c.digest().into(),
        bytes: c.bytes(),
        issued: g.issued + 40,
    }
    .sign(&key(n + 3))
    .unwrap();
    (
        WritingProof {
            events,
            delivery,
            handback,
        },
        output,
    )
}

#[tokio::test]
async fn accept_once_and_recover_the_same_receipt_after_withdrawal_and_expiry() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (plan, p) = pool(&lab, 1, 16);
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let r = request(&p[0], 1, 1);
    let d = b.poll_at(&r, || BASE + 200).unwrap();
    let (proof, out) = valid(&plan, &p[0], &r, &d);
    let other = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    let barrier = std::sync::Barrier::new(2);
    let get = |home: &Broker| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        barrier.wait();
        runtime
            .block_on(home.accept_at(&proof, &out, || BASE + 50_000))
            .unwrap()
    };
    let ack = std::thread::scope(|s| {
        let left = s.spawn(|| get(b));
        let right = s.spawn(|| get(&other));
        let ack = left.join().unwrap();
        assert_eq!(right.join().unwrap(), ack);
        ack
    });
    drop(other);
    let run = OwnerRun {
        plan: &plan,
        policy: &p[0],
        request: &r,
        reply: &d,
    };
    let job = plan.verified().unwrap();
    let checked = job
        .check_writing(&d.award.as_ref().unwrap().task, &out, &[])
        .unwrap();
    assert!(run.acknowledged(&proof, &checked, &ack));
    b.withdraw_permission_at(&p[0].host, &r.poll.body.offer, || BASE + 51_000)
        .unwrap();
    let cfg = b.config.clone();
    drop(lab.broker);
    let b = Broker::open(cfg).unwrap().with_device_control().unwrap();
    assert_eq!(b.accept_writing(&proof, &out).await.unwrap(), ack);
    let mut forged = proof.clone();
    forged.handback = forged.handback.body.sign(&key(4)).unwrap();
    assert!(b.accept_writing(&forged, &out).await.is_err());
    let mut edited = out.clone();
    edited.bytes[1] ^= 1;
    assert!(b.accept_writing(&proof, &edited).await.is_err());
    let mut edited = out.clone();
    edited.metrics.insert("pass_rate".into(), 1.0);
    assert!(b.accept_writing(&proof, &edited).await.is_err());
    b.transact(|db|{
        let saved:Vec<u8>=db.query_row("SELECT draw FROM managed_receipts WHERE audit='waiting'",[],|r|r.get(0))?;
        let places:Vec<u32>=serde_json::from_slice(&saved).unwrap();
        assert!(checked.restore_draw(&places).is_some());
        assert_eq!(store::active_leases_of(db,&lab.owner.member)?,0);
        let row:(u32,u32,f64)=db.query_row(
            "SELECT (SELECT COUNT(*) FROM managed_receipts),(SELECT COUNT(*) FROM jobs),ncu FROM members",
            [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        assert_eq!(row,(1,0,0.0));
        Ok(())
    }).unwrap();
}

#[tokio::test]
async fn receipt_recovery_requires_the_original_authority_for_unselected_offers_too() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (plan, p) = pool(&lab, 2, 16);
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let request = request(&p[0], 1, 1);
    let decision = b.poll_at(&request, || BASE + 200).unwrap();
    let (proof, output) = valid(&plan, &p[0], &request, &decision);
    let ack = b
        .accept_at(&proof, &output, || BASE + 50_000)
        .await
        .unwrap();
    b.withdraw_permission_at(&p[1].host, &plan.offers[1].body.reference(), || {
        BASE + 51_000
    })
    .unwrap();
    assert_eq!(b.accept_writing(&proof, &output).await.unwrap(), ack);
    for (before, after) in [(1, 3), (3, 1)] {
        b.transact(|db| {
            assert_eq!(
                db.execute(
                    "UPDATE managed_candidates SET ordinal=?1 WHERE ordinal=?2",
                    params![after, before]
                )?,
                1
            );
            Ok(())
        })
        .unwrap();
        if after == 3 {
            assert!(b.accept_writing(&proof, &output).await.is_err());
        }
    }
    assert_eq!(b.accept_writing(&proof, &output).await.unwrap(), ack);
}

#[tokio::test]
async fn bad_output_time_or_uncertain_exit_cannot_close_a_slot() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (plan, p) = pool(&lab, 1, 16);
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let r = request(&p[0], 1, 1);
    let d = b.poll_at(&r, || BASE + 200).unwrap();
    let (proof, out) = valid(&plan, &p[0], &r, &d);
    let mut edited = out.clone();
    edited.bytes.pop();
    assert!(b.accept_at(&proof, &edited, || BASE + 300).await.is_err());
    let mut fake = proof.clone();
    fake.events.swap(1, 2);
    assert!(b.accept_at(&fake, &out, || BASE + 300).await.is_err());
    let mut no_exit = proof.clone();
    no_exit.handback.body.ending = Ending::Interrupted;
    no_exit.handback.body.result.clear();
    no_exit.handback = no_exit.handback.body.sign(&key(51)).unwrap();
    assert!(b.accept_at(&no_exit, &out, || BASE + 300).await.is_err());
    let mut times = [300, 301, 60_200].into_iter();
    assert!(
        b.accept_at(&proof, &out, || BASE + times.next().unwrap())
            .await
            .is_err()
    );
    assert!(b.accept_at(&proof, &out, || BASE + 60_200).await.is_err());
    b.withdraw_permission_at(&p[0].host, &r.poll.body.offer, || BASE + 59_000)
        .unwrap();
    assert!(b.accept_at(&proof, &out, || BASE + 59_100).await.is_err());
    b.transact(|db| {
        assert_eq!(store::active_leases_of(db, &lab.owner.member)?, 1);
        let n: u32 = db.query_row("SELECT COUNT(*) FROM managed_receipts", [], |r| r.get(0))?;
        assert_eq!(n, 0);
        Ok(())
    })
    .unwrap();
}

#[tokio::test]
async fn reverse_polls_and_new_consent_preserve_both_original_writer_receipts() {
    let mut lab = Lab::new();
    let pins = [
        crate::MlxRuntime::reference(),
        crate::VllmRuntime::reference(),
    ];
    lab.broker.config.approved_runtimes.push(pins[1].clone());
    let b = &lab.broker;
    let (plan, policies) = queue::writers(&lab, 2, 8, OrderRuntime::ByOffer(pins.to_vec()));
    b.transact(|db| {
        db.execute("UPDATE owner_devices SET last_seen_s=?1", [BASE / 1000])?;
        Ok(())
    })
    .unwrap();
    assert!(b.enqueue_at(&plan, || BASE + 160).unwrap());
    let mut runs = Vec::new();
    for (shard, i) in [1, 0].into_iter().enumerate() {
        let policy = &policies[i];
        let poll = request(policy, i as u8 + 1, 7);
        let d = b.poll_at(&poll, || BASE + 200 + shard as i64).unwrap();
        assert!(d.verify_own(&plan, policy, &poll).is_some());
        let a = d.award.as_ref().unwrap();
        assert_eq!(a.task.shard, shard as u32);
        assert_eq!(a.task.runtime, pins[i]);
        let mut switched = d.clone();
        switched.award.as_mut().unwrap().task.runtime = pins[1 - i].clone();
        assert!(switched.verify_own(&plan, policy, &poll).is_none());
        let (proof, output) = valid(&plan, policy, &poll, &d);
        runs.push((poll, d, proof, output));
    }
    let mut accepted = Vec::new();
    for (_, _, proof, output) in &runs {
        accepted.push(b.accept_at(proof, output, || BASE + 300).await.unwrap());
    }
    assert_ne!(accepted[0], accepted[1]);
    let (mut changed, offer) = consent::permission(&policies[0].host, 1, 2);
    changed.model = policies[0].model.clone();
    changed.runtime = pins[1].clone();
    let mut body = offer.body;
    body.policy = changed.digest().unwrap();
    let new_offer = body.sign(&key(4)).unwrap();
    assert!(
        b.record_permission_at(&changed, &new_offer, || BASE + 310)
            .unwrap()
    );
    let config = b.config.clone();
    drop(lab.broker);
    let reopened = Broker::open(config).unwrap().with_device_control().unwrap();
    for ((poll, reply, proof, output), ack) in runs.iter().zip(accepted) {
        assert_eq!(reopened.poll_at(poll, || BASE + 320).unwrap(), *reply);
        assert_eq!(reopened.accept_writing(proof, output).await.unwrap(), ack);
    }
    reopened
        .transact(|db| {
            let row: (u32, u32, f64) = db.query_row(
                "SELECT (SELECT COUNT(*) FROM managed_receipts WHERE audit='waiting'),
                    (SELECT COUNT(*) FROM managed_receipts), ncu FROM members",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            assert_eq!(row, (2, 2, 0.0));
            assert_eq!(store::active_leases_of(db, &lab.owner.member)?, 0);
            Ok(())
        })
        .unwrap();
}
