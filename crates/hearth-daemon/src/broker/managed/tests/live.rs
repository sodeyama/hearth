use super::dispatch::{pool, request};
use super::*;

#[test]
fn an_authentic_duplicate_is_not_a_live_launch_decision() {
    for revoke in [false, true] {
        let lab = Lab::new();
        let b = &lab.broker;
        let (plan, p) = pool(&lab, 1, 16);
        let policy = &p[0];
        b.enqueue_at(&plan, || BASE + 165).unwrap();
        let r = request(policy, 1, 1);
        let answer = b.poll_at(&r, || BASE + 200).unwrap();
        let live = |now| {
            b.current_at(&plan, policy, &r, &answer, || {
                assert!(b.db.try_lock().is_err());
                now
            })
        };
        assert!(live(BASE + 199).is_err());
        assert!(live(BASE + 200).is_ok());
        assert!(live(BASE + 45_000).is_err());
        b.transact(|db| {
            db.execute(
                "UPDATE owner_devices SET last_seen_s=?1",
                [BASE / 1000 + 60],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(live(BASE + 60_199).is_ok());
        assert!(live(BASE + 60_200).is_err());
        if revoke {
            b.withdraw_permission_at(&policy.host, &r.poll.body.offer, || BASE + 60_100)
                .unwrap();
        } else {
            b.transact(|db| {
                db.execute("UPDATE owner_devices SET stop_revision=1", [])?;
                Ok(())
            })
            .unwrap();
        }
        assert!(live(BASE + 60_150).is_err());
        assert_eq!(b.poll_at(&r, || BASE + 60_160).unwrap(), answer);
    }
}

#[test]
fn another_shard_and_a_closed_job_cannot_launch() {
    let lab = Lab::new();
    let b = &lab.broker;
    let (plan, p) = pool(&lab, 2, 16);
    b.enqueue_at(&plan, || BASE + 165).unwrap();
    let a = request(&p[0], 1, 1);
    let b_req = request(&p[1], 2, 1);
    let left = b.poll_at(&a, || BASE + 200).unwrap();
    let right = b.poll_at(&b_req, || BASE + 210).unwrap();
    assert!(
        b.current_at(&plan, &p[0], &a, &right, || BASE + 215)
            .is_err()
    );
    assert!(b.current_at(&plan, &p[0], &a, &left, || BASE + 215).is_ok());
    b.transact(|db| {
        db.execute("UPDATE managed_jobs SET closed_ms=?1", [BASE + 220])?;
        Ok(())
    })
    .unwrap();
    assert!(
        b.current_at(&plan, &p[0], &a, &left, || BASE + 230)
            .is_err()
    );
}
