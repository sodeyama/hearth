use super::*;
use super::{batch::batch, fixture::ProofCase, witness::reopen};
use hearth_client::{auth::sha256_hex, scoped::Fetch};

pub(super) fn request(a: &Lab, c: &ProofCase, n: u8) -> Signed<Fetch> {
    Fetch {
        requester: a.owner.clone(),
        review: c.rig.route.willing.body.review.clone(),
        request: id(n),
        issued: Utc::now().timestamp_millis(),
    }
    .sign(&key(2))
    .unwrap()
}

pub(super) fn finish(a: &Lab, b: &Lab, c: &ProofCase) {
    let (h, p) = (&a.broker, &b.broker);
    c.verified(a, b);
    let post = h.post_scoped_trial(&c.trial).unwrap();
    let ack = p.import_scoped_trial(h, &post).unwrap();
    h.acknowledge_scoped_post(&c.trial, &ack).unwrap();
}

#[test]
fn a_signed_owner_fetch_rechecks_all_four_shards_in_index_order_even_after_restart() {
    let a = Lab::new();
    let b = Lab::for_domain("away.example");
    let h = &a.broker;
    let doc = locks::link(h, &b.broker);
    let work = batch(&a, &b, &doc, false);
    let c = &work[0];
    let job = &c.rig.job;
    let count = || {
        h.transact(|db| {
            Ok(
                db.query_row("SELECT COUNT(*) FROM scoped_downloads", [], |r| {
                    r.get::<_, u32>(0)
                })?,
            )
        })
        .unwrap()
    };
    for i in [2, 0, 3] {
        finish(&a, &b, &work[i]);
        assert!(
            h.fetch_scoped_trial(&a.owner, job, &request(&a, c, 1))
                .is_err()
        );
    }
    finish(&a, &b, &work[1]);
    let req = request(&a, c, 1);
    let outsider = participant(&a, 66);
    let mut wrong = req.body.clone();
    wrong.requester = outsider.clone();
    let fake = wrong.sign(&key(66)).unwrap();
    assert!(h.fetch_scoped_trial(&outsider, job, &fake).is_err());
    assert!(h.fetch_scoped_trial(&outsider, job, &req).is_err());
    assert!(h.fetch_scoped_trial(&a.owner, job, &fake).is_err());
    assert_eq!(count(), 0);
    let download = reopen(h).fetch_scoped_trial(&a.owner, job, &req).unwrap();
    assert_eq!(download, h.fetch_scoped_trial(&a.owner, job, &req).unwrap());
    let (receipt, bytes) = download;
    let expected: Vec<_> = work
        .iter()
        .flat_map(|c| c.out.bytes.iter().copied())
        .collect();
    assert_eq!(bytes, expected);
    assert_eq!(receipt.body.digest, sha256_hex(&bytes));
    assert_eq!(receipt.body.shards, 4);
    assert_eq!(count(), 1);
    let next = h
        .fetch_scoped_trial(&a.owner, job, &request(&a, c, 2))
        .unwrap();
    assert_eq!(next.0.body.deadline, receipt.body.deadline);
    assert_eq!(count(), 2);
    h.transact(|db| {
        db.execute(
            "UPDATE scoped_samples SET output=?1 WHERE rehearsal=?2",
            params![work[1].out.bytes, c.trial.approval.body.reference()],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(h.fetch_scoped_trial(&a.owner, job, &req).is_err());
    assert!(
        h.fetch_scoped_trial(&a.owner, job, &request(&a, c, 3))
            .is_err()
    );
    assert_eq!(count(), 2);
}
