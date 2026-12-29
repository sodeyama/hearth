use super::*;
use super::{
    dispatch::{pool, request},
    receipt::valid,
    retire::interrupted,
};
use hearth_client::managed::Ending;

#[tokio::test]
async fn a_standalone_start_needs_one_instant_with_both_presence_and_authority() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (plan, p) = pool(&lab, 1, 16);
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let r = request(&p[0], 1, 1);
    let d = b.poll_at(&r, || BASE + 200).unwrap();
    let (proof, out) = valid(&plan, &p[0], &r, &d);
    let mut late = proof.start();
    late.started.body.observed = BASE + 45_000;
    late.started = late.started.body.sign(&key(4)).unwrap();
    let mut times = [44_999, 45_000, 45_001].into_iter();
    assert!(b.start_at(&late, || BASE + times.next().unwrap()).is_err());
    let mut times = [44_990, 44_999, 45_000].into_iter();
    assert!(
        b.start_at(&proof.start(), || BASE + times.next().unwrap())
            .is_err()
    );
    assert!(b.start_at(&proof.start(), || BASE + 45_000).is_err());
    b.accept_at(&proof, &out, || BASE + 50_000).await.unwrap();
    assert!(!b.start_at(&proof.start(), || BASE + 50_001).unwrap());
    let at: i64 = b
        .transact(
            |db| Ok(db.query_row("SELECT recorded_ms FROM managed_starts", [], |r| r.get(0))?),
        )
        .unwrap();
    assert_eq!(at, BASE + 50_000);
}

#[tokio::test]
async fn no_report_can_erase_a_return_or_replace_an_observation() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (plan, p) = pool(&lab, 2, 16);
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let r = request(&p[0], 1, 1);
    let d = b.poll_at(&r, || BASE + 200).unwrap();
    let (proof, out) = valid(&plan, &p[0], &r, &d);
    let start = proof.start();
    assert!(b.start_at(&start, || BASE + 209).is_err());
    assert!(b.start_at(&start, || BASE + 240).unwrap());
    let mut different = start.clone();
    different.started.body.observed += 1;
    different.started = different.started.body.sign(&key(4)).unwrap();
    assert!(b.start_at(&different, || BASE + 241).is_err());
    let (missing, s) = interrupted(&d, 1, Ending::NoStart);
    assert!(b.reconcile_at(&missing, Some(&s), || BASE + 242).is_err());
    let (h, s) = interrupted(&d, 1, Ending::Interrupted);
    assert!(b.reconcile_at(&h, Some(&s), || BASE + 243).unwrap());
    let r = request(&p[1], 2, 1);
    let d = b.poll_at(&r, || BASE + 250).unwrap();
    assert_eq!(d.award.as_ref().unwrap().grant.body.attempt, 2);
    assert!(!b.start_at(&start, || BASE + 260).unwrap());
    assert!(b.accept_at(&proof, &out, || BASE + 301).await.is_err());
    let (new, out) = valid(&plan, &p[1], &r, &d);
    b.accept_at(&new, &out, || BASE + 320).await.unwrap();
    assert!(!b.start_at(&new.start(), || BASE + 333).unwrap());
    let rows = b
        .transact(|db| {
            let mut q = db
                .prepare("SELECT started_ms,recorded_ms FROM managed_starts ORDER BY started_ms")?;
            Ok(
                q.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?,
            )
        })
        .unwrap();
    assert_eq!(rows, [(BASE + 210, BASE + 240), (BASE + 260, BASE + 320)]);
}

#[tokio::test]
async fn contradicting_a_signed_start_or_arriving_after_expiry_is_rejected() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (plan, p) = pool(&lab, 1, 16);
    b.enqueue_at(&plan, || BASE + 160).unwrap();
    let r = request(&p[0], 1, 1);
    let d = b.poll_at(&r, || BASE + 200).unwrap();
    let (proof, out) = valid(&plan, &p[0], &r, &d);
    let mut start = proof.start();
    assert!(b.start_at(&start, || BASE + 100_000).is_err());
    let mut times = [BASE + 240, BASE + 241, BASE + 239].into_iter();
    assert!(b.start_at(&start, || times.next().unwrap()).is_err());
    start.started.body.observed += 1;
    start.started = start.started.body.sign(&key(4)).unwrap();
    assert!(b.start_at(&start, || BASE + 300).unwrap());
    assert!(b.accept_at(&proof, &out, || BASE + 400).await.is_err());
    let (h, s) = interrupted(&d, 1, Ending::Interrupted);
    assert!(b.reconcile_at(&h, Some(&s), || BASE + 401).unwrap());
}
