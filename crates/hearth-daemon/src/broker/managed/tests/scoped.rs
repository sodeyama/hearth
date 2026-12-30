mod artifact;
mod assess;
mod batch;
mod blocked;
mod cap_race;
mod cases;
mod count;
mod crew;
mod cross;
mod fixture;
mod fund;
mod handoff;
mod held;
mod import;
mod journal;
mod load;
mod local_mlx;
mod locks;
mod margin;
mod observe;
mod order;
mod panel;
mod pick;
mod promise;
mod provider;
mod query;
mod race;
mod rank;
mod receive;
mod recordings;
mod refuse;
mod release;
mod screen;
mod staging;
mod witness;
use super::*;
use hearth_client::{
    Credentials,
    document::Signed,
    managed::{ScopeApproval, ScopeDraft},
    scoped::{Close, Stage, Submission},
};
use std::fmt::Write;

fn fixture_runtime(lab: &Lab) -> &str {
    let fixed = [
        crate::MlxRuntime::reference(),
        crate::VllmRuntime::reference(),
    ];
    let mut pins = lab
        .broker
        .config
        .approved_runtimes
        .iter()
        .filter(|r| fixed.contains(r));
    let pin = pins.next().unwrap();
    assert!(pins.next().is_none());
    pin
}

fn participant(lab: &Lab, n: u8) -> Account {
    let handle = format!("github:member{n}");
    let id = Identity::new(&handle, &lab.owner.guild.domain, key(n).public_key());
    lab.broker
        .add_member(id.clone(), instant(BASE - 1000))
        .unwrap();
    Account {
        member: id.canonical_id(),
        key: id.public_key,
        guild: lab.owner.guild.clone(),
    }
}

fn plan(lab: &Lab, writers: &[Account], nonce: u8) -> Submission {
    let sample = include_str!("../../../../../hearth-client/src/managed/tests/owner.toml");
    let (prefix, _) = sample.split_once("[scheduling.assignment]").unwrap();
    let mode = if writers.len() == 1 {
        "named"
    } else {
        "automatic"
    };
    let runtime = fixture_runtime(lab);
    let mut manifest = prefix
        .replace("home.example", &lab.owner.guild.domain)
        .replace("Owner rehearsal", &format!("Trial {nonce}"))
        .replace(
            &format!("hearth/mlx-lm@sha256:{}", "0c".repeat(32)),
            runtime,
        );
    writeln!(manifest, "[scheduling.assignment]\nmode='{mode}'").unwrap();
    for a in writers {
        writeln!(manifest,"[[scheduling.assignment.writers]]\nguild={{domain='{}',key='{}'}}\nmember='{}'\nkey='{}'",
            a.guild.domain,a.guild.key,a.member,a.key).unwrap();
    }
    let review = ScopeDraft::preview(&manifest, &lab.owner)
        .unwrap()
        .review
        .reference();
    let alice = Credentials::new("github:alice", &lab.owner.guild.domain, key(2));
    let approval =
        ScopeApproval::approve(&manifest, &alice, &lab.owner.guild.key, &review).unwrap();
    let stage = Stage {
        review,
        request: id(nonce),
        issued: BASE + 100,
    }
    .sign(&key(2))
    .unwrap();
    Submission {
        manifest,
        approval,
        stage,
    }
}

fn close(s: &Submission, at: i64) -> Signed<Close> {
    Close {
        job: s.approval.review.body.job.clone(),
        stage: s.stage.body.reference(),
        request: id(251),
        issued: BASE + at,
    }
    .sign(&key(2))
    .unwrap()
}

#[test]
fn staging_and_closure_are_private_requester_decisions_across_restart() {
    let l = Lab::new();
    let w = participant(&l, 31);
    let s = plan(&l, std::slice::from_ref(&w), 4);
    let b = &l.broker;
    let me = &l.owner;
    assert!(b.stage_at(&w, &s, || BASE + 101).is_err());
    assert!(b.stage_at(me, &s, || BASE + 102).unwrap());
    assert!(!b.stage_at(me, &s, || BASE + 103).unwrap());
    assert!(b.jobs().unwrap().is_empty());
    assert!(b.job_status(&s.approval.review.body.job).is_err());
    let mut changed = s.clone();
    changed.stage.body.request = id(7);
    changed.stage = changed.stage.body.sign(&key(2)).unwrap();
    assert!(b.stage_at(me, &changed, || BASE + 105).is_err());
    let next = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    let stop = close(&s, 120);
    assert!(next.close_scoped_at(&w, &stop, || BASE + 121).is_err());
    assert!(next.close_scoped_at(me, &stop, || BASE + 122).unwrap());
    assert!(!next.close_scoped_at(me, &stop, || BASE + 123).unwrap());
    assert!(next.stage_at(me, &s, || BASE + 124).is_err());
    assert!(next.jobs().unwrap().is_empty());
}
