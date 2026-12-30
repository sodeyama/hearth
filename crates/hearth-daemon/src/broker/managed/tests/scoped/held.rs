use super::*;
use super::{
    assess::terms,
    screen::{Rig, install},
};
use hearth_client::scoped::{Assessment, Charge, Pledge, Preparation};

#[test]
fn even_an_expired_unanswered_preparation_is_counted_and_must_be_authentic() {
    let l = Lab::new();
    let b = &l.broker;
    let one = participant(&l, 41);
    let two = participant(&l, 42);
    let first = install(&l, &one, 41, 1);
    let next = install(&l, &two, 42, 2);
    let file = locks::prepare(&l, &[one, two], 1);
    let x = Rig::new(&l, &l, None, &file, &first, 41, 1);
    let y = Rig::new(&l, &l, None, &file, &next, 42, 2);
    let left = || x.local();
    let right = || y.local();
    let a = x.offer(&left);
    let c = y.offer(&right);
    let pick = |offer: &crate::ScopedOffer<'_>| {
        let bid = b.reserve_scoped(b, offer).unwrap();
        b.choose_scoped(b, offer, &bid).unwrap().unwrap()
    };
    let s = pick(&a);
    let at = s.choice.body.issued;
    let key = b.control_key.as_ref().unwrap();
    let mut limits = terms(&l, &l, &s, 1, 5.0);
    limits.home.body.issued = at;
    limits.home.body.expires = at + 1;
    limits.home = limits.home.body.sign(key).unwrap();
    let job = file.verify(&l.owner, file.stage.body.issued).unwrap();
    let charge = Charge::shard(&job, s.choice.body.shard).unwrap();
    let pledge = Pledge::quote(&s, &limits, charge, at)
        .unwrap()
        .sign(key)
        .unwrap();
    let prep = Preparation { limits, pledge };
    b.transact(|db| {
        db.execute(
            "INSERT INTO scoped_preparations VALUES(?1,?2,?3,?4)",
            params![
                s.bid.body.reference(),
                s.choice.body.reference(),
                serde_json::to_vec(&s).unwrap(),
                serde_json::to_vec(&prep).unwrap()
            ],
        )?;
        Ok(())
    })
    .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2));
    let other = pick(&c);
    assert!(other.choice.body.issued >= prep.pledge.body.expires);
    let caps = terms(&l, &l, &other, 10, 15.0);
    assert_eq!(
        b.assess_scoped(b, &c, &other, &caps).unwrap(),
        Assessment::ConcurrentLimit
    );
    b.transact(|db| {
        db.execute("UPDATE scoped_preparations SET proof=x'7B7D'", [])?;
        Ok(())
    })
    .unwrap();
    assert!(b.assess_scoped(b, &c, &other, &caps).is_err());
}
