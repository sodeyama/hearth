use super::*;
use super::{
    assess::advertise,
    fixture::ProofCase,
    journal::entries,
    release::proof,
    screen::{Rig, install},
    witness::reopen,
};
use hearth_client::invitation::Transcript;

pub(super) fn batch(home: &Lab, away: &Lab, link: &Transcript, automatic: bool) -> Vec<ProofCase> {
    let mut writers = vec![participant(away, 41)];
    if automatic {
        writers.push(participant(away, 42));
    }
    let file = locks::prepare(home, &writers, 8);
    for i in 61..=63 {
        advertise(home, &participant(home, i), 2, 1);
    }
    (0..4)
        .map(|i| {
            let k = i % writers.len();
            let member = 41 + k as u8;
            let n = i as u8 + 1;
            let host = install(away, &writers[k], member, n);
            let r = Rig::new(home, away, Some(link), &file, &host, member, n);
            let case = ProofCase::new(home, away, &file, r, member, n);
            assert_eq!(case.trial.selection.choice.body.shard, i as u32);
            case
        })
        .collect()
}

#[test]
fn delay_cross_guild_delivery_until_each_predecessor_arrives_and_keep_exact_acknowledgments() {
    let a = Lab::new();
    let b = Lab::for_domain("away.example");
    let (h, p) = (&a.broker, &b.broker);
    let link = locks::link(h, p);
    let work = batch(&a, &b, &link, true);
    let mut lines = vec![];
    for i in [3, 1, 0, 2] {
        let c = &work[i];
        c.verified(&a, &b);
        let line = h.post_scoped_trial(&c.trial).unwrap();
        assert_eq!(line.body.number, lines.len() as u64 + 1);
        let release = p
            .release_scoped(
                h,
                &c.rig.job,
                &c.rig.route,
                &c.trial.selection.bid,
                &proof(&c.rig, &c.trial.selection.bid, i as u8 + 1),
            )
            .unwrap();
        assert!(h.acknowledge_scoped_return(&c.rig.job, &release).unwrap());
        lines.push((c, line));
    }
    let home = reopen(h);
    let provider = reopen(p);
    for (_, later) in &lines[1..] {
        assert!(provider.import_scoped_trial(&home, later).is_err());
    }
    assert_eq!(entries(p), 0);
    let mut delivered = 0;
    let mut previous = "0".repeat(64);
    for (c, line) in &lines {
        assert_eq!(&home.post_scoped_trial(&c.trial).unwrap(), line);
        assert_eq!(line.body.previous, previous);
        previous = line.body.reference();
        let lost = provider.import_scoped_trial(&home, line).unwrap();
        delivered += 1;
        assert_eq!(entries(p), delivered);
        let same = reopen(p).import_scoped_trial(h, line).unwrap();
        assert_eq!(lost, same);
        assert!(home.acknowledge_scoped_post(&c.trial, &same).unwrap());
        assert!(!h.acknowledge_scoped_post(&c.trial, &same).unwrap());
    }
    assert_eq!((entries(h), entries(p)), (4, 4));
    assert_eq!(lines[3].1.body.total_ncu, 5.0);
    assert!(provider.import_scoped_trial(&home, &lines[0].1).is_ok());
    p.transact(|db| {
        db.execute(
            "UPDATE scoped_journal SET previous=lower(hex(zeroblob(32))) WHERE position=1",
            [],
        )?;
        db.execute(
            "UPDATE scoped_journal SET previous=lower(hex(randomblob(32))) WHERE position=3",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(provider.import_scoped_trial(&home, &lines[3].1).is_err());
}
