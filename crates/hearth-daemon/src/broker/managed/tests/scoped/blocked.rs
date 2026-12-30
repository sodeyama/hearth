use super::*;
use super::{
    batch::batch,
    panel::voter,
    release::proof,
    screen::{Rig, install},
    witness::reopen,
};
use hearth_client::scoped::{Inspect, Lookup};

#[test]
fn a_return_cannot_reassign_an_accepted_shard_even_before_its_verdict() {
    let a = Lab::new();
    let b = Lab::for_domain("away.example");
    let (h, p) = (&a.broker, &b.broker);
    let link = locks::link(h, p);
    let cases = batch(&a, &b, &link, true);
    let job = &cases[0].rig.job;
    let ask = Inspect {
        requester: a.owner.clone(),
        target: Lookup::Show { job: job.clone() },
        request: id(111),
        issued: Utc::now().timestamp_millis(),
    }
    .sign(&key(2))
    .unwrap();
    let file = h.scoped_read(&a.owner, &ask).unwrap().file.unwrap();
    let return_slot = |index: usize| {
        let c = &cases[index];
        let bid = &c.trial.selection.bid;
        let receipt = p
            .release_scoped(
                h,
                job,
                &c.rig.route,
                bid,
                &proof(&c.rig, bid, index as u8 + 1),
            )
            .unwrap();
        assert!(h.acknowledge_scoped_return(job, &receipt).unwrap());
    };
    cases[0].verified(&a, &b);
    h.post_scoped_trial(&cases[0].trial).unwrap();
    return_slot(0);
    let w = cases[1].observe(h, p).unwrap();
    cases[1].accept(h, p, &w).unwrap();
    return_slot(1);
    let who = voter(&b, 42);
    let host = install(&b, &who, 42, 5);
    let next = Rig::new(&a, &b, Some(&link), &file, &host, 42, 5);
    let local = || next.local();
    let x = next.offer(&local);
    assert!(p.ready_scoped(h, &x));
    assert_eq!(p.preferred_scoped(&[(h, &x)]).unwrap(), None);
    let bid = p.reserve_scoped(h, &x).unwrap();
    assert_eq!(p.choose_scoped(&reopen(h), &x, &bid).unwrap(), None);
    return_slot(2);
    let choice = reopen(p)
        .choose_scoped(&reopen(h), &x, &bid)
        .unwrap()
        .unwrap();
    assert_eq!(
        (choice.choice.body.shard, choice.choice.body.attempt),
        (2, 2)
    );
    assert_eq!(p.choose_scoped(h, &x, &bid).unwrap(), Some(choice));
}
