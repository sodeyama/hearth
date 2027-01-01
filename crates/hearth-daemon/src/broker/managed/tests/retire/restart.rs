use super::*;
use hearth_client::managed::{
    Accepted, OrderRuntime, OwnerPlan, Policy, Request, WritingProof,
    view::{Inspect, Page, Phase, Readout},
};
use hearth_core::ShardOutput;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AfterStop {
    Continue,
    LimitReached,
    OrderExpired,
}

fn page(b: &Broker, plan: &OwnerPlan, condition: AfterStop, step: &str, at: i64) -> Page {
    let o = &plan.order.body;
    let q = Inspect::Status {
        job: o.job.clone(),
        from: 0,
    };
    let obs = b
        .transact(|db| b.observe_managed(db, &o.provider, &q, at))
        .unwrap();
    let Readout::Status { page } = obs.data else {
        panic!()
    };
    assert!(page.valid(at));
    assert_eq!(page.order_expires_ms, o.expires);
    let written = page
        .rows
        .iter()
        .map(|row| {
            let run = row.last.as_ref().unwrap();
            let index = page
                .targets
                .iter()
                .position(|item| *item == run.device)
                .unwrap();
            (row.shard, index, run.attempt, row.phase)
        })
        .collect::<Vec<_>>();
    let result = serde_json::json!({
        "case": format!("{condition:?}"),
        "step": step,
        "counts": &page.counts,
        "shards": written,
        "order_expired": at >= page.order_expires_ms
    });
    eprintln!("Recovery {result}");
    page
}

async fn receive(
    b: &Broker,
    plan: &OwnerPlan,
    policy: &Policy,
    r: &Request,
    d: &Disposition,
    at: i64,
) -> (WritingProof, ShardOutput, Signed<Accepted>) {
    let (proof, output) = valid(plan, policy, r, d);
    let ack = b.accept_at(&proof, &output, || at).await.unwrap();
    assert_eq!(b.accept_at(&proof, &output, || at + 1).await.unwrap(), ack);
    (proof, output, ack)
}

#[tokio::test]
async fn only_the_returned_shard_can_move_to_the_other_writer_after_restart() {
    for condition in [
        AfterStop::Continue,
        AfterStop::LimitReached,
        AfterStop::OrderExpired,
    ] {
        recover(condition).await;
    }
}

async fn recover(condition: AfterStop) {
    let mut lab = Lab::new();
    let pins = vec![
        crate::MlxRuntime::reference(),
        crate::VllmRuntime::reference(),
    ];
    lab.broker.config.approved_runtimes = pins.clone();
    let (mut plan, devices) = queue::writers(&lab, 2, 16, OrderRuntime::ByOffer(pins.clone()));
    if condition == AfterStop::OrderExpired {
        plan.order.body.expires = BASE + 400;
        plan.order = plan.order.body.sign(&key(2)).unwrap();
    }
    let b = &lab.broker;
    b.transact(|db| {
        db.execute("UPDATE owner_devices SET last_seen_s=?1", [BASE / 1000])?;
        Ok(())
    })
    .unwrap();
    assert!(b.enqueue_at(&plan, || BASE + 160).unwrap());
    let poll = |i: usize, seq| request(&devices[i], (i + 1) as u8, seq);
    let first = [poll(0, 1), poll(1, 1)];
    let grants = first
        .each_ref()
        .map(|r| b.poll_at(r, || BASE + 200).unwrap());
    let mut saved = Vec::new();
    for i in 0..2 {
        assert_eq!(grants[i].award.as_ref().unwrap().task.shard, i as u32);
        let at = BASE + 260 + 2 * i as i64;
        saved.push(receive(b, &plan, &devices[i], &first[i], &grants[i], at).await);
    }
    let stopped_poll = poll(0, 2);
    let other_poll = poll(1, 2);
    let halted = b.poll_at(&stopped_poll, || BASE + 300).unwrap();
    let live = b.poll_at(&other_poll, || BASE + 300).unwrap();
    let old = halted.award.as_ref().unwrap();
    assert_eq!(old.task.shard, 2);
    assert_eq!(old.task.runtime, pins[0]);
    assert_eq!(live.award.as_ref().unwrap().task.shard, 3);
    let (late, raw) = valid(&plan, &devices[0], &stopped_poll, &halted);
    b.start_at(&late.start(), || BASE + 320).unwrap();
    b.withdraw_permission_at(&devices[0].host, &stopped_poll.poll.body.offer, || {
        BASE + 323
    })
    .unwrap();
    let (handback, surrender) = interrupted(&halted, 1, Ending::Interrupted);
    saved.push(receive(b, &plan, &devices[1], &other_poll, &live, BASE + 360).await);
    let mut config = b.config.clone();
    if condition == AfterStop::LimitReached {
        config.policy.max_failed_attempts = 2;
    }
    drop(lab.broker);
    let b = Broker::open(config).unwrap().with_device_control().unwrap();
    b.serving_audience().unwrap();
    assert_eq!(b.poll_at(&stopped_poll, || BASE + 370).unwrap(), halted);
    assert!(
        b.current_at(&plan, &devices[0], &stopped_poll, &halted, || BASE + 370)
            .is_err()
    );
    assert!(b.reconcile_at(&handback, None, || BASE + 370).is_err());
    let inspect = |step: &str, t: i64| page(&b, &plan, condition, step, BASE + t);
    let pending = inspect("pending", 370);
    assert_eq!(pending.rows[2].phase, Phase::AwaitingReturn);
    assert_eq!((pending.counts.held, pending.counts.pending_audit), (1, 3));
    let waiting = poll(1, 3);
    let previous = b.poll_at(&waiting, || BASE + 375).unwrap();
    assert_eq!(previous.answer.body.outcome, Outcome::Waiting);
    assert!(
        b.reconcile_at(&handback, Some(&surrender), || BASE + 380)
            .unwrap()
    );
    assert!(
        !b.reconcile_at(&handback, Some(&surrender), || BASE + 381)
            .unwrap()
    );
    assert_eq!(b.poll_at(&waiting, || BASE + 385).unwrap(), previous);
    assert!(b.accept_at(&late, &raw, || BASE + 390).await.is_err());
    let ready = inspect("returned", 395);
    assert_eq!(ready.counts.held, 0);
    assert_eq!(
        ready.rows[2].phase,
        if condition == AfterStop::LimitReached {
            Phase::Exhausted
        } else {
            Phase::Retry
        }
    );
    let next = poll(1, 4);
    let reply = b.poll_at(&next, || BASE + 400).unwrap();
    let selection = inspect("decision", 401);
    let (receipts, attempts) = if condition == AfterStop::Continue {
        assert_eq!(selection.rows[2].phase, Phase::Assigned);
        let a = reply.award.as_ref().unwrap();
        assert_eq!(a.task.shard, 2);
        assert_eq!(a.task.slot, old.task.slot);
        assert_eq!(a.task.runtime, pins[1]);
        assert_eq!(a.task.quote, old.task.quote);
        assert_eq!((a.task.start, a.task.end), (old.task.start, old.task.end));
        assert_ne!(a.grant.body.lease, old.grant.body.lease);
        assert_eq!(a.grant.body.attempt, 2);
        assert_ne!(a.grant.body.reservation, old.grant.body.reservation);
        assert_eq!(b.poll_at(&next, || BASE + 401).unwrap(), reply);
        receive(&b, &plan, &devices[1], &next, &reply, BASE + 460).await;
        (4, 5)
    } else {
        assert_eq!(reply.answer.body.outcome, Outcome::Waiting);
        assert_eq!(selection.rows, ready.rows);
        (3, 4)
    };
    for (proof, output, ack) in saved {
        assert_eq!(
            b.accept_at(&proof, &output, || BASE + 462).await.unwrap(),
            ack
        );
    }
    assert!(
        !b.reconcile_at(&handback, Some(&surrender), || BASE + 463)
            .unwrap()
    );
    assert!(b.accept_at(&late, &raw, || BASE + 464).await.is_err());
    let end = inspect("final", 465);
    for index in [0, 1, 3] {
        assert_eq!(end.rows[index], pending.rows[index]);
    }
    assert_eq!((end.counts.held, end.counts.pending_audit), (0, receipts));
    assert_eq!(
        end.counts.exhausted,
        u32::from(condition == AfterStop::LimitReached)
    );
    assert_eq!(
        end.counts.open,
        u32::from(condition == AfterStop::OrderExpired)
    );
    for row in end.rows {
        let run = row.last.unwrap();
        let moved = row.shard == 2 && condition == AfterStop::Continue;
        assert_eq!(run.attempt, 1 + u32::from(moved));
        if row.shard != 2 || moved {
            assert_eq!(row.phase, Phase::PendingAudit);
        }
        assert_eq!(
            run.device,
            devices[usize::from(moved || row.shard % 2 == 1)]
                .host
                .device
                .target
        );
    }
    b.transact(|db| {
        let recorded: (u32, u32, u32, f64) = db.query_row(
            "SELECT (SELECT count(*) FROM managed_attempts),
                    (SELECT count(*) FROM managed_attempts WHERE returned_ms IS NULL),
                    (SELECT count(*) FROM managed_receipts WHERE audit='waiting'),
                    (SELECT sum(ncu) FROM members)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        assert_eq!(recorded, (attempts, 0, receipts, 0.0));
        Ok(())
    })
    .unwrap();
}
