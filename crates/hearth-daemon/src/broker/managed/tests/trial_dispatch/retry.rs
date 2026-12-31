use super::*;
use hearth_client::managed::{
    Ending,
    view::{Inspect, Page, Phase, Readout},
};

fn page(b: &Broker, doc: &Admission, at: i64) -> Result<Page> {
    let i = doc.intent();
    let query = Inspect::Status {
        job: i.job.clone(),
        from: 0,
    };
    let report = b.transact(|db| b.observe_managed(db, &i.owner, &query, at))?;
    let Readout::Status { page } = report.data else {
        panic!()
    };
    Ok(page)
}

fn retire_first(lab: &Lab, n: u8) -> (Admission, Signed<Receipt>, Vec<Policy>) {
    let (doc, receipt, p) = prepared(lab);
    let b = &lab.broker;
    for j in 1..=n {
        let index = usize::from(j - 1) % 2;
        let device = index as u8 + 1;
        let poll = call(&doc, &receipt, &p[index], device, j);
        let t = BASE + 100 * i64::from(j) + 120;
        let answer = b.dispatch_trial_at(&poll, || t).unwrap();
        let grant = &answer.decision.award.as_ref().unwrap().grant.body;
        assert_eq!((grant.shard, grant.attempt), (0, u32::from(j)));
        let (proof, s) = retire::interrupted(&answer.decision, device, Ending::NoStart);
        assert!(b.reconcile_at(&proof, Some(&s), || t + 50).unwrap());
        assert_eq!(b.dispatch_trial_at(&poll, || t + 60).unwrap(), answer);
    }
    (doc, receipt, p)
}

fn restart(lab: &Lab, cutoff: u32) -> Broker {
    let mut cfg = lab.broker.config.clone();
    cfg.policy.max_failed_attempts = cutoff;
    let active = Broker::open(cfg).unwrap().with_device_control().unwrap();
    active.serving_audience().unwrap();
    active
}

#[test]
fn a_lower_failure_ceiling_on_restart_skips_exhausted_work_without_resetting_its_history() {
    for (cap, next, attempt, blocked) in [(5, 0, 3, false), (4, 1, 1, true)] {
        let lab = Lab::new();
        let (doc, r, p) = retire_first(&lab, 2);
        let b = restart(&lab, cap);
        let poll = call(&doc, &r, &p[0], 1, 3);
        let answer = b.dispatch_trial_at(&poll, || BASE + 420).unwrap();
        let assigned = &answer.decision.award.as_ref().unwrap().grant.body;
        assert_eq!((assigned.shard, assigned.attempt), (next, attempt));
        let state = page(&b, &doc, BASE + 430).unwrap();
        let view = distribution(&b, &doc, &r, BASE + 430);
        assert_eq!(state.counts.held, 1);
        assert_eq!(state.counts.exhausted, u32::from(blocked));
        assert_eq!(state.counts.open, 3 - u32::from(blocked));
        assert_eq!(view.open, state.counts.open);
        assert_eq!(view.outstanding, 1);
        drop(b);
        let restored = restart(&lab, 5);
        assert_eq!(page(&restored, &doc, BASE + 430).unwrap(), state);
        assert_eq!(
            restored.dispatch_trial_at(&poll, || BASE + 440).unwrap(),
            answer
        );
    }
}

#[test]
fn a_return_from_the_old_controller_cannot_grant_an_extra_retry() {
    let lab = Lab::new();
    let (doc, r, p) = retire_first(&lab, 1);
    let old = &lab.broker;
    let request = call(&doc, &r, &p[1], 2, 2);
    let held = old.dispatch_trial_at(&request, || BASE + 320).unwrap();
    let b = restart(&lab, 4);
    let waiting = page(&b, &doc, BASE + 340).unwrap();
    assert_eq!(waiting.counts.held, 1);
    assert_eq!(waiting.rows[0].phase, Phase::Assigned);
    let (proof, s) = retire::interrupted(&held.decision, 2, Ending::NoStart);
    assert!(old.reconcile_at(&proof, Some(&s), || BASE + 370).unwrap());
    let state = page(&b, &doc, BASE + 380).unwrap();
    assert_eq!(state.rows[0].phase, Phase::Exhausted);
    assert_eq!((state.counts.open, state.counts.exhausted), (3, 1));
    let view = distribution(&b, &doc, &r, BASE + 380);
    assert_eq!((view.open, view.outstanding), (3, 0));
    let next = call(&doc, &r, &p[0], 1, 3);
    let issued = b.dispatch_trial_at(&next, || BASE + 390).unwrap();
    let g = &issued.decision.award.unwrap().grant.body;
    assert_eq!((g.shard, g.attempt), (1, 1));
    assert_eq!(b.dispatch_trial_at(&request, || BASE + 400).unwrap(), held);
}
