use super::*;
use hearth_client::scoped::{Refusal, Willing};

#[test]
fn a_refusal_can_arrive_first_and_outlasts_the_original_willingness() {
    let l = Lab::new();
    let writer = participant(&l, 31);
    let file = plan(&l, std::slice::from_ref(&writer), 7);
    let w = Willing {
        review: file.stage.body.review.clone(),
        requester: l.owner.clone(),
        writer,
        runtime: crate::MlxRuntime::reference(),
        relationship: String::new(),
        id: id(11),
        issued: BASE + 120,
        expires: BASE + 300,
    }
    .sign(&key(31))
    .unwrap();
    let reject = |k: &SecretKey, t| {
        Refusal {
            willingness: w.body.reference(),
            signer: k.public_key(),
            issued: BASE + t,
        }
        .sign(k)
        .unwrap()
    };
    let no = reject(&key(31), 125);
    let b = &l.broker;
    assert!(b.refuse_scoped_at(&w, &no, || BASE + 124).is_err());
    assert!(
        b.refuse_scoped_at(&w, &reject(&key(2), 128), || BASE + 130)
            .is_err()
    );
    assert!(b.refuse_scoped_at(&w, &no, || BASE + 131).unwrap());
    let again = Broker::open(b.config.clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    assert!(!again.refuse_scoped_at(&w, &no, || BASE + 500).unwrap());
    assert!(
        again
            .refuse_scoped_at(&w, &reject(&key(31), 140), || BASE + 501)
            .is_err()
    );
    let veto = reject(again.control_key.as_ref().unwrap(), 180);
    assert!(again.refuse_scoped_at(&w, &veto, || BASE + 502).unwrap());
    again
        .transact(|db| {
            assert_eq!(
                db.query_row(
                    "SELECT COUNT(*) FROM scoped_refusals WHERE willingness=?1",
                    [w.body.reference()],
                    |r| r.get::<_, u32>(0)
                )?,
                2
            );
            Ok(())
        })
        .unwrap();
}
